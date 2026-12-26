//! Strict shared-443 owner preflight; no serve-config write or public route
//! is exposed. This native boundary holds the actual loopback socket while
//! preparing an exact conditional edit. A verified snapshot is not user
//! consent or an OAuth gateway. No classifier outcome can adopt a mapping.
use crate::crypto::digest_hex;
use comgu_tunnel::{
    IssuerKind, LocalListener, Node, SHARED_MOUNTS, TailscaleRoute, TailscaleStatus, observe_serve,
};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, TcpListener};

const TARGET_PATHS: [&str; 3] = [
    "",
    "/.well-known/oauth-protected-resource/mcp",
    "/.well-known/oauth-authorization-server",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreflightError {
    StockUnavailable,
    UnverifiedSnapshot,
    InvalidSelection,
    Conflict,
    Unsupported,
}

/// Native only. Keep the listener alive until activation or cancellation.
/// No Debug/Serialize implementation: this contains other apps' routes.
pub struct SharedReservationPreview<'a> {
    _held: &'a TcpListener,
    if_match: String,
    proposed: Vec<u8>,
}

impl SharedReservationPreview<'_> {
    /// The contents are host-private. A future owner must not send them to
    /// any destination other than the fixed protected service, after consent.
    #[must_use]
    pub fn if_match(&self) -> &str {
        &self.if_match
    }
    #[must_use]
    pub fn proposed_body(&self) -> &[u8] {
        &self.proposed
    }
}

/// Full preflight with stock daemon node and revision reads; there is no
/// configurable endpoint and no externally supplied port. Binding, OAuth
/// admission, owner consent and verified public reachability remain separate.
#[cfg(any(unix, windows))]
pub fn preview_shared_reservation<'a>(
    selected_root: &str,
    issuer: &str,
    held: &'a TcpListener,
) -> Result<SharedReservationPreview<'a>, PreflightError> {
    use comgu_tunnel::{LocalApiClient, LocalApiEndpoint, transport::read_stock_serve_for_owner};
    let route = select_route(selected_root, issuer, held)?;
    let node = LocalApiClient::new(LocalApiEndpoint::production_default())
        .status()
        .map_err(|_| PreflightError::StockUnavailable)?;
    let snapshot = read_stock_serve_for_owner().map_err(|_| PreflightError::StockUnavailable)?;
    prepare(
        &route,
        held,
        node.node_for_owner_preflight(),
        snapshot.body(),
        snapshot.etag(),
    )
}

fn select_route(
    root: &str,
    issuer: &str,
    held: &TcpListener,
) -> Result<TailscaleRoute, PreflightError> {
    let addr = held
        .local_addr()
        .map_err(|_| PreflightError::InvalidSelection)?;
    if addr.ip() != Ipv4Addr::LOCALHOST || addr.port() < 1024 {
        return Err(PreflightError::InvalidSelection);
    }
    let route = TailscaleRoute::parse(root, issuer, addr.port())
        .map_err(|_| PreflightError::InvalidSelection)?;
    if route.issuer_kind() != IssuerKind::TailscaleShared443 {
        return Err(PreflightError::InvalidSelection);
    }
    Ok(route)
}

fn prepare<'a>(
    route: &TailscaleRoute,
    held: &'a TcpListener,
    node: Node<'_>,
    raw: &[u8],
    etag: &str,
) -> Result<SharedReservationPreview<'a>, PreflightError> {
    if raw.len() > comgu_tunnel::MAX_SERVE_INPUT_BYTES || digest_hex(raw) != etag {
        return Err(PreflightError::UnverifiedSnapshot);
    }
    let classify = |bytes: &[u8]| {
        observe_serve(bytes, route.canonical_issuer(), route.port())
            .map(|obs| obs.classify(node, LocalListener::OwnedCurrent))
            .map_err(|_| PreflightError::Unsupported)
    };
    if classify(raw)?
        != (TailscaleStatus::NeedsVerification {
            mapped: false,
            foreground: false,
        })
    {
        // Includes existing exact maps (not ownership), private servers,
        // ambiguous/generic-root paths and conflicting foreground handlers.
        return Err(PreflightError::Conflict);
    }
    let mut config: Value = serde_json::from_slice(raw).map_err(|_| PreflightError::Unsupported)?;
    if config.is_null() {
        config = json!({});
    }
    let host = route
        .canonical_issuer()
        .strip_prefix("https://")
        .and_then(|s| s.strip_suffix("/comgu"))
        .ok_or(PreflightError::InvalidSelection)?;
    let hostport = format!("{host}:443");
    if config.get("Web").and_then(|w| w.get(&hostport)).is_none() {
        config["Web"][&hostport] = json!({"Handlers": {}});
        config["TCP"]["443"] = json!({"HTTPS": true});
        config["AllowFunnel"][&hostport] = Value::Bool(true);
    }
    let handlers = config["Web"][&hostport]["Handlers"]
        .as_object_mut()
        .ok_or(PreflightError::Unsupported)?;
    for (mount, path) in SHARED_MOUNTS.iter().zip(TARGET_PATHS) {
        if handlers
            .insert(
                (*mount).into(),
                json!({"Proxy": format!("http://127.0.0.1:{}{}", route.port(), path)}),
            )
            .is_some()
        {
            return Err(PreflightError::Conflict);
        }
    }
    let proposed = serde_json::to_vec(&config).map_err(|_| PreflightError::Unsupported)?;
    if classify(&proposed)?
        != (TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false,
        })
    {
        return Err(PreflightError::Unsupported);
    }
    Ok(SharedReservationPreview {
        _held: held,
        if_match: etag.into(),
        proposed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_tunnel::SharedPolicy;
    const ISSUER: &str = "https://node.example.ts.net/comgu";
    fn node() -> Node<'static> {
        Node::Running {
            dns_name: "node.example.ts.net",
            shared_policy: SharedPolicy::Allows443,
        }
    }

    #[test]
    fn shared_preflight_binds_real_loopback_and_raw_validator_preserving_siblings() {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let route = select_route("docs", ISSUER, &held).unwrap();
        let other = if route.port() == 2000 { 2001 } else { 2000 };
        let input = json!({"TCP": {"443": {"HTTPS":true}},
            "AllowFunnel": {"node.example.ts.net:443":true},
            "Web": {"node.example.ts.net:443":{"Handlers":{"/other":{"Proxy":format!("http://127.0.0.1:{other}")}}}}});
        let raw = serde_json::to_vec_pretty(&input).unwrap();
        let tag = digest_hex(&raw);
        let plan = prepare(&route, &held, node(), &raw, &tag).unwrap();
        let config: Value = serde_json::from_slice(plan.proposed_body()).unwrap();
        let handlers = &config["Web"]["node.example.ts.net:443"]["Handlers"];
        assert_eq!(
            handlers["/other"],
            input["Web"]["node.example.ts.net:443"]["Handlers"]["/other"]
        );
        assert_eq!(handlers.as_object().unwrap().len(), 4);
        assert_eq!(plan.if_match(), tag);
        assert!(matches!(
            prepare(
                &route,
                &held,
                node(),
                &raw,
                &digest_hex(&serde_json::to_vec(&input).unwrap())
            ),
            Err(PreflightError::UnverifiedSnapshot)
        ));
        // A matching pre-existing map is never adopted.
        assert!(matches!(
            prepare(
                &route,
                &held,
                node(),
                plan.proposed_body(),
                &digest_hex(plan.proposed_body())
            ),
            Err(PreflightError::Conflict)
        ));
    }

    #[test]
    fn refuse_non_shared_or_untrusted_shapes_and_only_allow_empty_after_actual_read() {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert!(select_route("docs", "https://node.example.ts.net:8443", &held).is_err());
        let route = select_route("docs", ISSUER, &held).unwrap();
        for raw in [
            b"".as_slice(),
            br#"{"TCP":{},"TCP":{}}"#,
            br#"{"unknown":0}"#,
        ] {
            assert!(prepare(&route, &held, node(), raw, &digest_hex(raw)).is_err());
        }
        let raw = b"null";
        assert!(prepare(&route, &held, node(), raw, &digest_hex(raw)).is_ok());
        assert!(prepare(&route, &held, Node::Unknown, raw, &digest_hex(raw)).is_err());
    }
}
