//! Loopback zrok2 API emulator.
//!
//! Emulates the reserve/share/status/delete endpoints used by the adapter's
//! loopback API seam, plus the public `.shares.zrok.io` proof path on the same
//! loopback listener. Dummy account token is test-only.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::http::{HttpServer, Request, Response};

pub const DUMMY_ZROK_TOKEN: &str = "zrok_test_0123456789abcdef0123456789abcdef";
pub const RESERVED_NAME: &str = "tan-comgu-mcp";
pub const PROOF_PREFIX: &str = "/.well-known/comgu-route-check/";

pub struct ZrokMock {
    server: HttpServer,
    state: Arc<Mutex<ZrokState>>,
}

struct ZrokState {
    token: String,
    reservations: BTreeMap<String, String>,
    shares: BTreeMap<String, ShareState>,
    next_share: u64,
    proof: Option<ProofState>,
    requests: Vec<String>,
    refuse_stop: bool,
    refuse_release: bool,
}

struct ShareState {
    name: String,
    origin: String,
    target: String,
    state: String,
}

struct ProofState {
    path: String,
    response: String,
    interstitial: bool,
}

impl ZrokMock {
    pub fn start() -> std::io::Result<Self> {
        let state = Arc::new(Mutex::new(ZrokState {
            token: DUMMY_ZROK_TOKEN.to_owned(),
            reservations: BTreeMap::new(),
            shares: BTreeMap::new(),
            next_share: 1,
            proof: None,
            requests: Vec::new(),
            refuse_stop: false,
            refuse_release: false,
        }));
        let server = HttpServer::tcp(handler(Arc::clone(&state)))?;
        Ok(Self { server, state })
    }

    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.server.addr()
    }

    #[must_use]
    pub fn base_url(&self) -> String {
        self.server.base_url()
    }

    pub fn set_proof(&self, path: &str, response: &str) {
        self.lock().proof = Some(ProofState {
            path: path.to_owned(),
            response: response.to_owned(),
            interstitial: false,
        });
    }

    pub fn set_proof_interstitial(&self, path: &str) {
        self.lock().proof = Some(ProofState {
            path: path.to_owned(),
            response: String::new(),
            interstitial: true,
        });
    }

    pub fn refuse_cleanup(&self, stop: bool, release: bool) {
        let mut state = self.lock();
        state.refuse_stop = stop;
        state.refuse_release = release;
    }

    pub fn clear_proof(&self) {
        self.lock().proof = None;
    }

    #[must_use]
    pub fn share_state(&self, token: &str) -> Option<String> {
        self.lock()
            .shares
            .get(token)
            .map(|share| share.state.clone())
    }

    #[must_use]
    pub fn reservations(&self) -> Vec<String> {
        self.lock().reservations.keys().cloned().collect()
    }

    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.lock().requests.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ZrokState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn handler(state: Arc<Mutex<ZrokState>>) -> impl Fn(&Request) -> Response + Send + 'static {
    move |request| {
        let mut state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .requests
            .push(format!("{} {}", request.method, request.path));
        if request.method == "GET" && request.path.starts_with(PROOF_PREFIX) {
            return proof_response(&state, &request.path);
        }
        let expected = format!("Bearer {}", state.token);
        if request.header("authorization") != Some(expected.as_str()) {
            return Response::json(401, json!({ "error": "unauthorized" }));
        }
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/v2/reserve") => reserve(&mut state, request),
            ("POST", "/v2/share") => share(&mut state, request),
            ("DELETE", path) if path.starts_with("/v2/share/") => {
                delete_share(&mut state, &path["/v2/share/".len()..])
            }
            ("GET", path) if path.starts_with("/v2/share/") => {
                share_status(&state, &path["/v2/share/".len()..])
            }
            ("DELETE", path) if path.starts_with("/v2/reserve/") => {
                delete_reservation(&mut state, &path["/v2/reserve/".len()..])
            }
            _ => Response::json(404, json!({ "error": "not found" })),
        }
    }
}

fn proof_response(state: &ZrokState, path: &str) -> Response {
    let Some(proof) = &state.proof else {
        return Response::json(404, json!({ "error": "not found" }));
    };
    if proof.path != path {
        return Response::json(404, json!({ "error": "not found" }));
    }
    if proof.interstitial {
        return Response::html(
            200,
            "<!doctype html><html><head><meta name=\"zrok interstitial\" content=\"zrok interstitial\"><title>zrok</title></head><body>Visit Share</body></html>",
        );
    }
    Response::text(200, proof.response.clone())
}

fn reserve(state: &mut ZrokState, request: &Request) -> Response {
    let Some(body) = request.json() else {
        return Response::json(400, json!({ "error": "invalid json" }));
    };
    let Some(name) = body.get("name").and_then(Value::as_str) else {
        return Response::json(400, json!({ "error": "missing name" }));
    };
    if !valid_name(name) {
        return Response::json(400, json!({ "error": "invalid name" }));
    }
    if state.reservations.contains_key(name) {
        return Response::json(409, json!({ "error": "name already reserved" }));
    }
    let origin = format!("https://{name}.shares.zrok.io");
    state.reservations.insert(name.to_owned(), origin.clone());
    Response::json(
        201,
        json!({ "name": name, "origin": origin, "state": "reserved" }),
    )
}

fn share(state: &mut ZrokState, request: &Request) -> Response {
    let Some(body) = request.json() else {
        return Response::json(400, json!({ "error": "invalid json" }));
    };
    let Some(name) = body.get("name").and_then(Value::as_str) else {
        return Response::json(400, json!({ "error": "missing name" }));
    };
    let Some(target) = body.get("target").and_then(Value::as_str) else {
        return Response::json(400, json!({ "error": "missing target" }));
    };
    let Some(origin) = state.reservations.get(name).cloned() else {
        return Response::json(404, json!({ "error": "reservation not found" }));
    };
    if !valid_target(target) {
        return Response::json(
            400,
            json!({ "error": "target must be a loopback http origin" }),
        );
    }
    let token = format!("shr_test_{:04}", state.next_share);
    state.next_share += 1;
    state.shares.insert(
        token.clone(),
        ShareState {
            name: name.to_owned(),
            origin: origin.clone(),
            target: target.to_owned(),
            state: "active".to_owned(),
        },
    );
    Response::json(
        201,
        json!({
            "share_token": token,
            "name": name,
            "origin": origin,
            "target": target,
            "state": "active"
        }),
    )
}

fn delete_share(state: &mut ZrokState, token: &str) -> Response {
    if state.refuse_stop {
        return Response::json(503, json!({ "error": "cleanup temporarily unavailable" }));
    }
    let Some(share) = state.shares.get_mut(token) else {
        return Response::json(404, json!({ "error": "share not found" }));
    };
    share.state = "stopped".to_owned();
    Response::empty(204)
}

fn share_status(state: &ZrokState, token: &str) -> Response {
    let Some(share) = state.shares.get(token) else {
        return Response::json(404, json!({ "error": "share not found" }));
    };
    Response::json(
        200,
        json!({
            "share_token": token,
            "name": share.name,
            "origin": share.origin,
            "target": share.target,
            "state": share.state
        }),
    )
}

fn delete_reservation(state: &mut ZrokState, name: &str) -> Response {
    if state.refuse_release {
        return Response::json(503, json!({ "error": "cleanup temporarily unavailable" }));
    }
    if state.reservations.remove(name).is_none() {
        return Response::json(404, json!({ "error": "reservation not found" }));
    }
    for share in state.shares.values_mut() {
        if share.name == name {
            share.state = "stopped".to_owned();
        }
    }
    Response::empty(204)
}

fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=32).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'_')
        })
}

fn valid_target(target: &str) -> bool {
    let Some(rest) = target.strip_prefix("http://") else {
        return false;
    };
    if rest.contains(['/', '?', '#', '@', '\\']) {
        return false;
    }
    let port = if let Some(port) = rest.strip_prefix("127.0.0.1:") {
        port
    } else if let Some(port) = rest.strip_prefix("localhost:") {
        port
    } else if let Some(port) = rest.strip_prefix("[::1]:") {
        port
    } else {
        return false;
    };
    if port.is_empty()
        || port.len() > 5
        || port.starts_with('0')
        || !port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    matches!(port.parse::<u16>(), Ok(1024..=65535))
}
