//! Fail-closed refusal vocabulary shared by the provider adapters.

/// Caller-supplied observation of the existing MCP route credential pair.
/// The tunnel adapters never read, mint, adopt or rotate these values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteCredentialState {
    ExistingPair,
    Missing,
    Unavailable,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    RouteCredentialsNotReady(RouteCredentialState),
    MissingApiKey,
    InvalidCoreTunnelId,
    InvalidDesktopTunnelId,
    SharedTunnelId,
    MissingTunnelClient,
    MissingCloudflared,
    InvalidDiscoveryHeader,
    InvalidHealthFile,
}
