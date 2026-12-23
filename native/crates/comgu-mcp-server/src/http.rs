//! Bounded HTTP/1.1 request parsing and response writing for the loopback
//! Core MCP listener.
//!
//! One request per connection: the listener answers with `Connection: close`
//! and never keeps a socket alive past its response. Header size, body size
//! and chunked framing are bounded before any JSON is parsed.

use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Maximum request head (request line, headers and the blank line).
pub const HEADER_LIMIT: usize = 8 * 1024;
/// Default body bound, matching the v4.1.7 listener's 8 MiB cap.
pub const DEFAULT_BODY_LIMIT: usize = 8 * 1024 * 1024;
const CHUNK_LINE_LIMIT: usize = 1024;
const TRAILER_LIMIT: usize = 8 * 1024;

#[derive(Clone, Debug, Default)]
pub struct Headers {
    entries: Vec<(String, String)>,
}

impl Headers {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    #[must_use]
    pub fn all(&self, name: &str) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }

    #[must_use]
    pub fn count(&self, name: &str) -> usize {
        self.entries.iter().filter(|(key, _)| key == name).count()
    }
}

#[derive(Clone, Debug)]
pub struct RequestHead {
    pub method: String,
    pub target: String,
    pub headers: Headers,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeadError {
    Malformed,
    TooLarge,
    Closed,
    Io,
}

/// Parses one complete request head. Header names are lowercased and values
/// are trimmed of optional whitespace; non-UTF-8 values are refused.
pub fn parse_head(bytes: &[u8]) -> Result<RequestHead, HeadError> {
    let mut storage = [httparse::EMPTY_HEADER; 96];
    let mut request = httparse::Request::new(&mut storage);
    match request.parse(bytes) {
        Ok(httparse::Status::Complete(consumed)) if consumed == bytes.len() => {}
        _ => return Err(HeadError::Malformed),
    }
    if request.version != Some(1) {
        return Err(HeadError::Malformed);
    }
    let method = request.method.ok_or(HeadError::Malformed)?.to_owned();
    let target = request.path.ok_or(HeadError::Malformed)?.to_owned();
    if !target.starts_with('/')
        || target
            .bytes()
            .any(|byte| byte == b'#' || byte <= 0x20 || byte >= 0x7f)
    {
        return Err(HeadError::Malformed);
    }
    let mut headers = Headers::default();
    for header in request.headers.iter() {
        let name = header.name.to_ascii_lowercase();
        let value = String::from_utf8_lossy(header.value);
        headers
            .entries
            .push((name, value.trim_matches([' ', '\t']).to_owned()));
    }
    Ok(RequestHead {
        method,
        target,
        headers,
    })
}

/// Reads until the end of the request head, returning the head bytes and any
/// bytes already read past it.
pub async fn read_head<R: AsyncRead + Unpin>(
    stream: &mut R,
    limit: usize,
) -> Result<(Vec<u8>, Vec<u8>), HeadError> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(position) = find_head_end(&buffer) {
            if position > limit {
                return Err(HeadError::TooLarge);
            }
            let leftover = buffer.split_off(position);
            return Ok((buffer, leftover));
        }
        if buffer.len() > limit {
            return Err(HeadError::TooLarge);
        }
        let read = stream.read(&mut chunk).await.map_err(|_| HeadError::Io)?;
        if read == 0 {
            return Err(HeadError::Closed);
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyError {
    TooLarge,
    Malformed,
    Io,
}

/// Reads one bounded request body. `Content-Length` and `Transfer-Encoding:
/// chunked` are mutually exclusive; a request with neither has an empty body.
pub async fn read_body<R: AsyncRead + Unpin>(
    stream: &mut R,
    leftover: Vec<u8>,
    headers: &Headers,
    limit: usize,
) -> Result<Vec<u8>, BodyError> {
    let content_length = headers.get("content-length");
    let transfer_encoding = headers.get("transfer-encoding");
    if content_length.is_some() && transfer_encoding.is_some() {
        return Err(BodyError::Malformed);
    }
    if let Some(raw) = content_length {
        if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(BodyError::Malformed);
        }
        let length = raw.parse::<usize>().map_err(|_| BodyError::TooLarge)?;
        if length > limit {
            return Err(BodyError::TooLarge);
        }
        let mut body = Vec::with_capacity(length.min(64 * 1024));
        let take = leftover.len().min(length);
        body.extend_from_slice(&leftover[..take]);
        let mut remaining = length - take;
        let mut chunk = [0u8; 8192];
        while remaining > 0 {
            let want = remaining.min(chunk.len());
            let read = stream
                .read(&mut chunk[..want])
                .await
                .map_err(|_| BodyError::Io)?;
            if read == 0 {
                return Err(BodyError::Malformed);
            }
            body.extend_from_slice(&chunk[..read]);
            remaining -= read;
        }
        return Ok(body);
    }
    if let Some(encoding) = transfer_encoding {
        if !encoding.eq_ignore_ascii_case("chunked") {
            return Err(BodyError::Malformed);
        }
        return read_chunked(stream, leftover, limit).await;
    }
    Ok(Vec::new())
}

struct Buffered<'a, R> {
    stream: &'a mut R,
    buffer: Vec<u8>,
    position: usize,
}

impl<'a, R: AsyncRead + Unpin> Buffered<'a, R> {
    fn new(stream: &'a mut R, initial: Vec<u8>) -> Self {
        Self {
            stream,
            buffer: initial,
            position: 0,
        }
    }

    fn available(&self) -> &[u8] {
        &self.buffer[self.position..]
    }

    fn consume(&mut self, count: usize) {
        self.position += count;
        if self.position == self.buffer.len() {
            self.buffer.clear();
            self.position = 0;
        }
    }

    async fn fill(&mut self) -> Result<(), BodyError> {
        if self.position == self.buffer.len() {
            self.buffer.clear();
            self.position = 0;
        }
        let mut chunk = [0u8; 8192];
        let read = self
            .stream
            .read(&mut chunk)
            .await
            .map_err(|_| BodyError::Io)?;
        if read == 0 {
            return Err(BodyError::Malformed);
        }
        self.buffer.extend_from_slice(&chunk[..read]);
        Ok(())
    }

    async fn read_line(&mut self, max: usize) -> Result<Vec<u8>, BodyError> {
        loop {
            if let Some(index) = self
                .available()
                .windows(2)
                .position(|window| window == b"\r\n")
            {
                if index > max {
                    return Err(BodyError::Malformed);
                }
                let line = self.available()[..index].to_vec();
                self.consume(index + 2);
                return Ok(line);
            }
            if self.available().len() > max {
                return Err(BodyError::Malformed);
            }
            self.fill().await?;
        }
    }

    async fn read_exact_into(
        &mut self,
        out: &mut Vec<u8>,
        mut count: usize,
    ) -> Result<(), BodyError> {
        while count > 0 {
            if self.available().is_empty() {
                self.fill().await?;
            }
            let take = self.available().len().min(count);
            out.extend_from_slice(&self.available()[..take]);
            self.consume(take);
            count -= take;
        }
        Ok(())
    }

    async fn read_exact_bytes(&mut self, mut count: usize) -> Result<Vec<u8>, BodyError> {
        let mut out = Vec::with_capacity(count);
        while count > 0 {
            if self.available().is_empty() {
                self.fill().await?;
            }
            let take = self.available().len().min(count);
            out.extend_from_slice(&self.available()[..take]);
            self.consume(take);
            count -= take;
        }
        Ok(out)
    }
}

async fn read_chunked<R: AsyncRead + Unpin>(
    stream: &mut R,
    leftover: Vec<u8>,
    limit: usize,
) -> Result<Vec<u8>, BodyError> {
    let mut reader = Buffered::new(stream, leftover);
    let mut body = Vec::new();
    loop {
        let line = reader.read_line(CHUNK_LINE_LIMIT).await?;
        let size_part = line.split(|&byte| byte == b';').next().unwrap_or(&[]);
        let size_text = std::str::from_utf8(size_part)
            .map_err(|_| BodyError::Malformed)?
            .trim_matches([' ', '\t']);
        if size_text.is_empty() || !size_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(BodyError::Malformed);
        }
        let size = u64::from_str_radix(size_text, 16).map_err(|_| BodyError::Malformed)?;
        if size == 0 {
            let mut trailer_bytes = 0usize;
            loop {
                let trailer = reader.read_line(CHUNK_LINE_LIMIT).await?;
                if trailer.is_empty() {
                    return Ok(body);
                }
                trailer_bytes += trailer.len() + 2;
                if trailer_bytes > TRAILER_LIMIT {
                    return Err(BodyError::Malformed);
                }
            }
        }
        let size = usize::try_from(size).map_err(|_| BodyError::TooLarge)?;
        if body.len().saturating_add(size) > limit {
            return Err(BodyError::TooLarge);
        }
        reader.read_exact_into(&mut body, size).await?;
        if reader.read_exact_bytes(2).await? != b"\r\n" {
            return Err(BodyError::Malformed);
        }
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: Option<&'static str>,
    pub extra_headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    pub drain: bool,
}

impl Response {
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status,
            content_type: Some("application/json"),
            extra_headers: Vec::new(),
            body,
            drain: false,
        }
    }

    pub fn json_error(status: u16, label: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": label }))
    }

    pub fn sse(status: u16, value: &serde_json::Value) -> Self {
        let json = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
        let body = format!("event: message\ndata: {json}\n\n").into_bytes();
        Self {
            status,
            content_type: Some("text/event-stream"),
            extra_headers: Vec::new(),
            body,
            drain: false,
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: None,
            extra_headers: Vec::new(),
            body: Vec::new(),
            drain: false,
        }
    }

    pub fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.extra_headers.push((name, value.into()));
        self
    }

    pub fn draining(mut self) -> Self {
        self.drain = true;
        self
    }
}

pub async fn write_response<W: AsyncWrite + Unpin>(
    stream: &mut W,
    response: &Response,
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        response.status,
        reason_phrase(response.status)
    );
    if let Some(content_type) = response.content_type {
        head.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    head.push_str("Connection: close\r\n");
    for (name, value) in &response.extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !response.body.is_empty() {
        stream.write_all(&response.body).await?;
    }
    stream.flush().await
}

/// Discards remaining inbound bytes after an early response so closing the
/// socket does not reset a client that is still writing.
pub async fn drain<R: AsyncRead + Unpin>(stream: &mut R, limit: usize) {
    let mut chunk = [0u8; 8192];
    let mut total = 0usize;
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                total += read;
                if total >= limit {
                    break;
                }
            }
        }
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        417 => "Expectation Failed",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "Response",
    }
}
