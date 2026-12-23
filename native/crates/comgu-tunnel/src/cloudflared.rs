//! Cloudflared quick-tunnel adapter model.
//!
//! Cloudflared publishes a whole origin, so Core and Desktop share the same
//! public URL with their own paths. The adapter only builds the fixed
//! argument list and recognizes the public trycloudflare origin in provider
//! output; it never launches the binary, opens a listener or contacts
//! Cloudflare.

use std::fmt;

use crate::target::{LocatedBinary, LoopbackTarget, PublicUrl};

pub const CLOUDFLARED: &str = "cloudflared";
pub const CLOUDFLARED_STARTUP_TIMEOUT_MS: u64 = 45_000;

/// Launch plan for one `cloudflared` quick tunnel. The secret loopback path
/// is kept only to build the public URL; Debug output redacts it.
pub struct CloudflaredLaunchPlan {
    binary: LocatedBinary,
    origin: String,
    host_header: String,
    local_path: String,
}

impl CloudflaredLaunchPlan {
    #[must_use]
    pub fn program(&self) -> &str {
        self.binary.path()
    }

    #[must_use]
    pub fn args(&self) -> Vec<String> {
        vec![
            "tunnel".to_owned(),
            "--no-autoupdate".to_owned(),
            "--url".to_owned(),
            self.origin.clone(),
            "--http-host-header".to_owned(),
            self.host_header.clone(),
        ]
    }

    /// Recognizes the first `https://<label>.trycloudflare.com` origin in a
    /// provider line and appends this surface's secret loopback path.
    #[must_use]
    pub fn public_url_from_line(&self, line: &str) -> Option<PublicUrl> {
        extract_trycloudflare_origin(line)
            .map(|origin| PublicUrl::new(origin, self.local_path.clone()))
    }
}

impl fmt::Debug for CloudflaredLaunchPlan {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("CloudflaredLaunchPlan")
            .field("binary", &self.binary)
            .field("origin", &self.origin)
            .field("host_header", &self.host_header)
            .field("local_path", &"[redacted]")
            .finish()
    }
}

#[must_use]
pub fn plan_cloudflared_tunnel(
    binary: LocatedBinary,
    local_url: &LoopbackTarget,
) -> CloudflaredLaunchPlan {
    CloudflaredLaunchPlan {
        binary,
        origin: local_url.origin(),
        host_header: local_url.host_header(),
        local_path: local_url.path().to_owned(),
    }
}

fn extract_trycloudflare_origin(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let lower_bytes = lower.as_bytes();
    let mut start = 0;
    while let Some(position) = lower[start..].find("https://") {
        let begin = start + position;
        let mut index = begin + "https://".len();
        let label_start = index;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'-')
        {
            index += 1;
        }
        if index > label_start && lower_bytes[index..].starts_with(b".trycloudflare.com") {
            let end = index + ".trycloudflare.com".len();
            return Some(line[begin..end].to_owned());
        }
        start = begin + 1;
    }
    None
}
