#![forbid(unsafe_code)]
//! Fixture-only one-shot status composition; callers own OS peer admission.
//! The transport has no mutation methods, profile selector, or data access.

use comgu_local_control::{Challenge, FRAME_LIMIT, Method, read_once};
#[cfg(target_os = "linux")]
use comgu_runtime_owner::{Health, LeaseState, StatusHost, StorageState};
#[cfg(not(target_os = "linux"))]
use comgu_status_host_candidate::{Health, HostError, LeaseState, StatusHost, StorageState};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};

pub const TOTAL_BUDGET: Duration = Duration::from_secs(2);
const WORKER_WAIT: Duration = Duration::from_millis(100);
const HELD: &[u8] = b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
const DENIED: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExchangeFailure {
    ReadDeadline,
    StatusDeadline,
    StatusUnavailable,
    WriteDeadline,
    TransportUnavailable,
}

/// Caller has admitted exactly one local OS peer (the duplex test is a synthetic
/// stand-in) and supplies only a fixture challenge. The stream is consumed.
/// Neither a valid challenge nor any input frame can shut down the owner.
pub async fn serve_once<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    challenge: &Challenge,
    owner: &StatusHost,
) -> Result<(), ExchangeFailure> {
    let deadline = Instant::now() + TOTAL_BUDGET;
    let method = timeout_at(deadline, receive(&mut stream, challenge))
        .await
        .map_err(|_| ExchangeFailure::ReadDeadline)?
        .map_err(|_| ExchangeFailure::TransportUnavailable)?;
    let reply = if method == Some(Method::Status) {
        let now = Instant::now();
        let remaining = deadline
            .checked_duration_since(now)
            .filter(|remaining| !remaining.is_zero())
            .ok_or(ExchangeFailure::StatusDeadline)?;
        #[cfg(target_os = "linux")]
        let status = wait_notified_health(owner, now + remaining.min(WORKER_WAIT)).await?;
        #[cfg(not(target_os = "linux"))]
        let status = owner
            .try_health()
            .map_err(|_| ExchangeFailure::StatusUnavailable)?
            .wait(remaining.min(WORKER_WAIT))
            .map_err(|e| match e {
                HostError::TimedOut => ExchangeFailure::StatusDeadline,
                _ => ExchangeFailure::StatusUnavailable,
            })?;
        if Instant::now() >= deadline {
            return Err(ExchangeFailure::StatusDeadline);
        }
        match status {
            Health {
                lease: LeaseState::Held,
                storage: StorageState::NotOpened,
            } => HELD,
        }
    } else {
        DENIED
    };
    if Instant::now() >= deadline {
        return Err(ExchangeFailure::WriteDeadline);
    }
    timeout_at(deadline, async {
        stream.write_all(reply).await?;
        stream.shutdown().await
    })
    .await
    .map_err(|_| ExchangeFailure::WriteDeadline)?
    .map_err(|_| ExchangeFailure::TransportUnavailable)
}

#[cfg(target_os = "linux")]
async fn wait_notified_health(
    owner: &StatusHost,
    deadline: Instant,
) -> Result<Health, ExchangeFailure> {
    let health = timeout_at(deadline, async {
        if Instant::now() >= deadline {
            return Err(ExchangeFailure::StatusDeadline);
        }
        owner
            .notified_health_tokio()
            .await
            .map_err(|_| ExchangeFailure::StatusUnavailable)
    })
    .await
    .map_err(|_| ExchangeFailure::StatusDeadline)??;
    if Instant::now() >= deadline {
        return Err(ExchangeFailure::StatusDeadline);
    }
    Ok(health)
}

async fn receive(
    reader: &mut (impl AsyncRead + Unpin),
    challenge: &Challenge,
) -> io::Result<Option<Method>> {
    let mut frame = Vec::with_capacity(256);
    let mut block = [0; 512];
    while frame.len() < FRAME_LIMIT {
        let room = block.len().min(FRAME_LIMIT - frame.len());
        let n = reader.read(&mut block[..room]).await?;
        if n == 0 {
            return Ok(None);
        }
        if let Some(index) = block[..n].iter().position(|b| *b == b'\n') {
            frame.extend_from_slice(&block[..=index]);
            return Ok(read_once(&mut io::Cursor::new(frame), challenge).ok());
        }
        frame.extend_from_slice(&block[..n]);
    }
    Ok(None)
}
