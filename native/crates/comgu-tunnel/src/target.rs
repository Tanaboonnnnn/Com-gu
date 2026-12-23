//! Loopback targets, public URLs and located binaries.
//!
//! The tunnel adapters only ever point a provider at the existing loopback
//! MCP listener. They never bind a new listener. The loopback path carries the
//! per-surface route credential, so Debug output redacts it everywhere.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetError {
    NotLoopbackHttp,
    InvalidHost,
    InvalidPort,
    InvalidPath,
}

/// A validated `http://<loopback>:<port>/<secret-path>` target.
#[derive(Clone, Eq, PartialEq)]
pub struct LoopbackTarget {
    host: String,
    port: u16,
    path: String,
}

impl LoopbackTarget {
    /// Accepts only an explicit loopback HTTP origin with a non-empty path.
    /// No userinfo, query, fragment, whitespace, control byte or dot segment.
    pub fn parse(value: &str) -> Result<Self, TargetError> {
        let Some(rest) = value.strip_prefix("http://") else {
            return Err(TargetError::NotLoopbackHttp);
        };
        if rest.is_empty()
            || rest.contains(['@', '?', '#', '\\'])
            || rest.bytes().any(|b| b.is_ascii_control() || b == b' ')
        {
            return Err(TargetError::InvalidPath);
        }
        let Some(slash) = rest.find('/') else {
            return Err(TargetError::InvalidPath);
        };
        let (authority, path) = rest.split_at(slash);
        let (host, port_text) = if let Some(port) = authority.strip_prefix("[::1]:") {
            ("[::1]", port)
        } else if let Some(port) = authority.strip_prefix("127.0.0.1:") {
            ("127.0.0.1", port)
        } else if let Some(port) = authority.strip_prefix("localhost:") {
            ("localhost", port)
        } else {
            return Err(TargetError::InvalidHost);
        };
        if port_text.is_empty()
            || port_text.len() > 5
            || port_text.starts_with('0')
            || !port_text.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(TargetError::InvalidPort);
        }
        let port: u16 = port_text.parse().map_err(|_| TargetError::InvalidPort)?;
        if port == 0 {
            return Err(TargetError::InvalidPort);
        }
        if path.len() < 2
            || path.contains("//")
            || path.split('/').any(|part| part == "." || part == "..")
        {
            return Err(TargetError::InvalidPath);
        }
        Ok(Self {
            host: host.to_owned(),
            port,
            path: path.to_owned(),
        })
    }

    #[must_use]
    pub fn origin(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    #[must_use]
    pub fn host_header(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Secret route path; only the provider launch plan or the local display
    /// should consume this value.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Full loopback URL including the secret route path.
    #[must_use]
    pub fn url(&self) -> String {
        format!("{}{}", self.origin(), self.path)
    }
}

impl fmt::Debug for LoopbackTarget {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("LoopbackTarget")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("path", &"[redacted]")
            .finish()
    }
}

/// A public URL produced by a whole-origin transport. The path is the secret
/// route credential, so Debug output keeps only the origin.
#[derive(Clone, Eq, PartialEq)]
pub struct PublicUrl {
    origin: String,
    path: String,
}

impl PublicUrl {
    pub(crate) fn new(origin: String, path: String) -> Self {
        Self { origin, path }
    }

    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Secret route path appended to the public origin.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Full URL to paste into the connector UI.
    #[must_use]
    pub fn as_str(&self) -> String {
        format!("{}{}", self.origin, self.path)
    }
}

impl fmt::Debug for PublicUrl {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PublicUrl")
            .field("origin", &self.origin)
            .field("path", &"[redacted]")
            .finish()
    }
}

/// Derives a second surface's public URL on a whole-origin transport
/// (cloudflared or manual). Never used for the OpenAI tunnel, where each
/// surface needs its own tunnel ID.
#[must_use]
pub fn sibling_public_url(
    public_url: Option<&PublicUrl>,
    local: &LoopbackTarget,
) -> Option<PublicUrl> {
    public_url.map(|public| PublicUrl::new(public.origin.clone(), local.path.clone()))
}

/// A located provider executable. The path is never printed by Debug.
#[derive(Clone, Eq, PartialEq)]
pub struct LocatedBinary(String);

impl LocatedBinary {
    #[must_use]
    pub fn new(path: impl Into<String>) -> Option<Self> {
        let path = path.into();
        if path.is_empty() {
            None
        } else {
            Some(Self(path))
        }
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for LocatedBinary {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("LocatedBinary([redacted])")
    }
}
