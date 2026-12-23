//! Minimal loopback HTTP/1.1 client with optional connection reuse.
//!
//! The client records first-body-byte and total time so the bench can report
//! both full round-trip latency and start-to-first-output.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub struct HttpOutcome {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub first_body: Duration,
    pub total: Duration,
}

pub struct HttpClient {
    port: u16,
    host: String,
    stream: Option<TcpStream>,
    pending: Vec<u8>,
    force_fresh: bool,
    allow_reuse: bool,
    pub reconnects: usize,
}

impl HttpClient {
    pub fn new(port: u16, force_fresh: bool, allow_reuse: bool) -> Self {
        Self {
            port,
            host: format!("127.0.0.1:{port}"),
            stream: None,
            pending: Vec::new(),
            force_fresh,
            allow_reuse,
            reconnects: 0,
        }
    }

    pub fn send(
        &mut self,
        target: &str,
        body: &[u8],
        extra_headers: &[(&str, &str)],
    ) -> io::Result<HttpOutcome> {
        let mut request = Vec::with_capacity(256 + body.len());
        request.extend_from_slice(format!("POST {target} HTTP/1.1\r\n").as_bytes());
        request.extend_from_slice(format!("Host: {}\r\n", self.host).as_bytes());
        request.extend_from_slice(b"Content-Type: application/json\r\n");
        request.extend_from_slice(b"Accept: application/json, text/event-stream\r\n");
        request.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
        if self.force_fresh || !self.allow_reuse {
            request.extend_from_slice(b"Connection: close\r\n");
        } else {
            request.extend_from_slice(b"Connection: keep-alive\r\n");
        }
        for (name, value) in extra_headers {
            request.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
        }
        request.extend_from_slice(b"\r\n");
        request.extend_from_slice(body);

        let reused = self.stream.is_some();
        let mut attempt = 0usize;
        loop {
            attempt += 1;
            let start = Instant::now();
            if self.stream.is_none() {
                let stream = TcpStream::connect(("127.0.0.1", self.port))?;
                stream.set_nodelay(true)?;
                stream.set_read_timeout(Some(IO_TIMEOUT))?;
                stream.set_write_timeout(Some(IO_TIMEOUT))?;
                self.stream = Some(stream);
                self.pending.clear();
            }
            let result = (|| -> io::Result<HttpOutcome> {
                let stream = self
                    .stream
                    .as_mut()
                    .ok_or_else(|| io::Error::other("missing stream"))?;
                stream.write_all(&request)?;
                stream.flush()?;
                read_response(stream, &mut self.pending, start)
            })();
            match result {
                Ok(outcome) => {
                    let keep = !self.force_fresh
                        && self.allow_reuse
                        && !outcome
                            .headers
                            .iter()
                            .any(|(name, value)| {
                                name == "connection" && value.eq_ignore_ascii_case("close")
                            });
                    if !keep {
                        self.stream = None;
                        self.pending.clear();
                    }
                    return Ok(outcome);
                }
                Err(error) => {
                    self.stream = None;
                    self.pending.clear();
                    if reused && attempt == 1 {
                        self.reconnects += 1;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
    }
}

fn read_response(
    stream: &mut TcpStream,
    pending: &mut Vec<u8>,
    start: Instant,
) -> io::Result<HttpOutcome> {
    let mut buffer = std::mem::take(pending);
    let mut first_byte: Option<Duration> = None;
    let head_end = loop {
        if let Some(position) = find_subslice(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > 64 * 1024 {
            return Err(io::Error::other("response head too large"));
        }
        let mut chunk = [0u8; 8192];
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed before response head",
            ));
        }
        if first_byte.is_none() {
            first_byte = Some(start.elapsed());
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head_text = String::from_utf8_lossy(&buffer[..head_end - 4]);
    let mut lines = head_text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((
                name.trim().to_ascii_lowercase(),
                value.trim().to_owned(),
            ));
        }
    }
    let content_length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok());
    let mut body: Vec<u8> = buffer[head_end..].to_vec();
    let mut first_body: Option<Duration> = if body.is_empty() {
        None
    } else {
        Some(first_byte.unwrap_or_else(|| start.elapsed()))
    };
    if let Some(length) = content_length {
        while body.len() < length {
            let mut chunk = [0u8; 8192];
            let read = stream.read(&mut chunk)?;
            if read == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed before response body",
                ));
            }
            if first_byte.is_none() {
                first_byte = Some(start.elapsed());
            }
            if first_body.is_none() {
                first_body = Some(start.elapsed());
            }
            body.extend_from_slice(&chunk[..read]);
        }
        if body.len() > length {
            *pending = body.split_off(length);
        }
    } else {
        loop {
            let mut chunk = [0u8; 8192];
            let read = stream.read(&mut chunk)?;
            if read == 0 {
                break;
            }
            if first_byte.is_none() {
                first_byte = Some(start.elapsed());
            }
            if first_body.is_none() {
                first_body = Some(start.elapsed());
            }
            body.extend_from_slice(&chunk[..read]);
        }
    }
    let total = start.elapsed();
    let first_body = first_body.unwrap_or(total);
    Ok(HttpOutcome {
        status,
        headers,
        body,
        first_body,
        total,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
