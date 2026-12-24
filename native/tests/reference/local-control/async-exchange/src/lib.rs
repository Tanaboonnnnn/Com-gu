#![forbid(unsafe_code)]

//! One status-only exchange on an already authorized local stream.
//! This library does not bind a socket or discover profile credentials.

use comgu_local_control::{Challenge, FRAME_LIMIT, Method, read_once};
use std::{io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

const DEADLINE: Duration = Duration::from_secs(2);
const READY: &[u8] = b"{\"ok\":true,\"data\":{\"runtime\":\"running\",\"mode\":\"cli\"}}\n";
const STARTING: &[u8] = b"{\"ok\":true,\"data\":{\"runtime\":\"starting\",\"mode\":\"cli\"}}\n";
const DENIED: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Starting,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExchangeFailure {
    ReadDeadline,
    WriteDeadline,
    Unavailable,
}

/// Caller owns authenticated OS-peer admission, the current private profile
/// challenge and the readiness source. It must bound accepted peers separately.
pub async fn serve_status_once<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    challenge: &Challenge,
    readiness: Readiness,
) -> Result<(), ExchangeFailure> {
    let method = timeout(DEADLINE, receive(&mut stream, challenge))
        .await
        .map_err(|_| ExchangeFailure::ReadDeadline)?
        .map_err(|_| ExchangeFailure::Unavailable)?;

    let reply = match (method, readiness) {
        (Some(Method::Status), Readiness::Ready) => READY,
        (Some(Method::Status), Readiness::Starting) => STARTING,
        _ => DENIED,
    };
    timeout(DEADLINE, async {
        stream.write_all(reply).await?;
        stream.shutdown().await
    })
    .await
    .map_err(|_| ExchangeFailure::WriteDeadline)?
    .map_err(|_| ExchangeFailure::Unavailable)
}

async fn receive(
    stream: &mut (impl AsyncRead + Unpin),
    challenge: &Challenge,
) -> io::Result<Option<Method>> {
    let mut frame = Vec::with_capacity(512);
    let mut scratch = [0; 512];
    while frame.len() < FRAME_LIMIT {
        let remaining = scratch.len().min(FRAME_LIMIT - frame.len());
        let received = stream.read(&mut scratch[..remaining]).await?;
        if received == 0 {
            return Ok(None);
        }
        if let Some(index) = scratch[..received].iter().position(|byte| *byte == b'\n') {
            frame.extend_from_slice(&scratch[..=index]);
            return Ok(read_once(&mut io::Cursor::new(frame), challenge).ok());
        }
        frame.extend_from_slice(&scratch[..received]);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    use tokio::time::advance;

    const KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn frame(method: &str) -> String {
        format!("{{\"token\":\"{KEY}\",\"method\":\"{method}\"}}\n")
    }

    #[tokio::test]
    async fn successful_fixture_emits_one_reply_and_closes_even_with_a_second_frame() {
        let (mut client, server) = duplex(1024);
        let input = format!("{}{}", frame("status"), frame("status"));
        client.write_all(input.as_bytes()).await.unwrap();
        let key = Challenge::from_verified_profile(KEY).unwrap();
        serve_status_once(server, &key, Readiness::Ready)
            .await
            .unwrap();
        let mut output = Vec::new();
        client.read_to_end(&mut output).await.unwrap();
        assert_eq!(output, READY);
    }

    #[tokio::test]
    async fn accepted_secret_does_not_make_other_methods_available() {
        let (mut client, server) = duplex(1024);
        client
            .write_all(frame("shutdown").as_bytes())
            .await
            .unwrap();
        let key = Challenge::from_verified_profile(KEY).unwrap();
        serve_status_once(server, &key, Readiness::Starting)
            .await
            .unwrap();
        let mut output = Vec::new();
        client.read_to_end(&mut output).await.unwrap();
        assert_eq!(output, DENIED);
    }

    #[tokio::test(start_paused = true)]
    async fn partial_request_is_bounded_by_an_absolute_read_deadline() {
        let (mut client, server) = duplex(1024);
        client.write_all(b"{").await.unwrap();
        let task = tokio::spawn(async move {
            let key = Challenge::from_verified_profile(KEY).unwrap();
            serve_status_once(server, &key, Readiness::Starting).await
        });
        tokio::task::yield_now().await;
        advance(Duration::from_millis(1_500)).await;
        client.write_all(b" ").await.unwrap();
        advance(Duration::from_millis(600)).await;
        assert_eq!(task.await.unwrap(), Err(ExchangeFailure::ReadDeadline));
    }
    #[tokio::test(start_paused = true)]
    async fn unresponsive_reader_cannot_hold_a_reply_open() {
        let (mut client, server) = duplex(32);
        let task = tokio::spawn(async move {
            let key = Challenge::from_verified_profile(KEY).unwrap();
            serve_status_once(server, &key, Readiness::Ready).await
        });
        client.write_all(frame("status").as_bytes()).await.unwrap();
        tokio::task::yield_now().await;
        advance(DEADLINE + Duration::from_millis(1)).await;
        assert_eq!(task.await.unwrap(), Err(ExchangeFailure::WriteDeadline));
    }

    #[tokio::test]
    async fn oversized_or_invalid_request_is_denied_even_if_buffer_has_a_later_valid_frame() {
        for input in [
            format!("{}{}", " ".repeat(FRAME_LIMIT), frame("status")),
            format!("{{}}\n{}", frame("status")),
        ] {
            let (mut client, server) = duplex(FRAME_LIMIT + 1024);
            client.write_all(input.as_bytes()).await.unwrap();
            let key = Challenge::from_verified_profile(KEY).unwrap();
            serve_status_once(server, &key, Readiness::Ready)
                .await
                .unwrap();
            let mut output = Vec::new();
            client.read_to_end(&mut output).await.unwrap();
            assert_eq!(output, DENIED);
        }
    }
}
