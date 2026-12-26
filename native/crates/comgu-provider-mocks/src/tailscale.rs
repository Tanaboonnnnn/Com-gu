//! Loopback Tailscale LocalAPI emulator.
//!
//! Serves realistic `/localapi/v0/status`, `/localapi/v0/serve-config` and
//! `/localapi/v0/prefs` JSON over a loopback TCP listener (all platforms) or a
//! temp Unix domain socket (Unix). Dummy node keys are test-only values.

use std::net::SocketAddr;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use crate::http::{HttpServer, Request, Response};

pub const DUMMY_TAILSCALE_KEY: &str = "tskey-test-node-0000000000000000";
pub const DEFAULT_HOST: &str = "node.fixture.ts.net";
pub const DEFAULT_TAILNET: &str = "fixture.ts.net";

pub struct TailscaleMock {
    server: HttpServer,
    state: Arc<Mutex<TailscaleState>>,
}

struct TailscaleState {
    status: Value,
    serve: Value,
    prefs: Value,
    requests: Vec<(String, String)>,
}

impl TailscaleMock {
    pub fn start_tcp() -> std::io::Result<Self> {
        let state = Arc::new(Mutex::new(TailscaleState::default()));
        let server = HttpServer::tcp(handler(Arc::clone(&state)))?;
        Ok(Self { server, state })
    }

    #[cfg(unix)]
    pub fn start_unix(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let state = Arc::new(Mutex::new(TailscaleState::default()));
        let server = HttpServer::unix(path, handler(Arc::clone(&state)))?;
        Ok(Self { server, state })
    }

    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.server.addr()
    }

    #[cfg(unix)]
    #[must_use]
    pub fn unix_path(&self) -> Option<&std::path::Path> {
        self.server.unix_path()
    }

    pub fn set_status(&self, status: Value) {
        self.lock().status = status;
    }

    pub fn set_offline(&self) {
        let mut state = self.lock();
        if let Some(node) = state.status.get_mut("Self").and_then(Value::as_object_mut) {
            node.insert("Online".to_owned(), Value::Bool(false));
        }
        if let Some(root) = state.status.as_object_mut() {
            root.insert("BackendState".to_owned(), json!("Stopped"));
        }
    }

    pub fn set_running(&self, running: bool) {
        let mut state = self.lock();
        if let Some(root) = state.status.as_object_mut() {
            root.insert(
                "BackendState".to_owned(),
                json!(if running { "Running" } else { "Stopped" }),
            );
            root.insert("Running".to_owned(), Value::Bool(running));
        }
        if let Some(node) = state.status.get_mut("Self").and_then(Value::as_object_mut) {
            node.insert("Online".to_owned(), Value::Bool(running));
        }
    }

    pub fn set_serve_config(&self, serve: Value) {
        self.lock().serve = serve;
    }

    pub fn set_serve_config_null(&self) {
        self.lock().serve = Value::Null;
    }

    pub fn set_prefs(&self, prefs: Value) {
        self.lock().prefs = prefs;
    }

    pub fn set_advertise_services(&self, services: &[&str]) {
        let mut state = self.lock();
        if let Some(prefs) = state.prefs.as_object_mut() {
            prefs.insert("AdvertiseServices".to_owned(), json!(services));
        }
    }

    #[must_use]
    pub fn requests(&self) -> Vec<(String, String)> {
        self.lock().requests.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TailscaleState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Default for TailscaleState {
    fn default() -> Self {
        Self {
            status: default_status(),
            serve: Value::Null,
            prefs: default_prefs(),
            requests: Vec::new(),
        }
    }
}

fn handler(state: Arc<Mutex<TailscaleState>>) -> impl Fn(&Request) -> Response + Send + 'static {
    move |request| {
        let mut state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .requests
            .push((request.method.clone(), request.path.clone()));
        if request.method != "GET" {
            return Response::json(405, json!({ "error": "method not allowed" }));
        }
        match request.path.as_str() {
            "/localapi/v0/status" if request.query.as_deref() == Some("peers=false") => {
                Response::json(200, state.status.clone())
            }
            "/localapi/v0/serve-config" => Response::json(200, state.serve.clone()),
            "/localapi/v0/prefs" => Response::json(200, state.prefs.clone()),
            _ => Response::json(404, json!({ "error": "not found" })),
        }
    }
}

fn default_status() -> Value {
    json!({
        "Version": "1.80.0-comgu-mock",
        "TUN": 0,
        "BackendState": "Running",
        "Running": true,
        "AuthURL": "",
        "TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"],
        "Self": {
            "ID": "nTEST123CNTRL",
            "PublicKey": "nodekey:0000000000000000000000000000000000000000000000000000000000000001",
            "HostName": "node",
            "DNSName": "node.fixture.ts.net.",
            "OS": "windows",
            "UserID": 1000,
            "TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"],
            "AllowedIPs": ["100.64.0.1/32", "fd7a:115c:a1e0::1/128"],
            "Addrs": ["100.64.0.1:41641"],
            "CurAddr": "",
            "Relay": "fra",
            "RxBytes": 1234,
            "TxBytes": 5678,
            "Created": "2026-12-23T00:00:00Z",
            "LastSeen": "2026-12-23T00:00:00Z",
            "LastHandshake": "2026-12-23T00:00:00Z",
            "Online": true,
            "Capabilities": ["https", "funnel"],
            "CapMap": {
                "https": null,
                "funnel": null,
                "https://tailscale.com/cap/funnel-ports?ports=443,8443,10000": null
            }
        },
        "MagicDNSSuffix": DEFAULT_TAILNET,
        "CertDomains": [DEFAULT_HOST],
        "Health": [],
        "CurrentTailnet": {
            "Name": DEFAULT_TAILNET,
            "MagicDNSSuffix": DEFAULT_TAILNET,
            "MagicDNSEnabled": true
        }
    })
}

fn default_prefs() -> Value {
    json!({
        "ControlURL": "https://controlplane.tailscale.com",
        "RouteAll": false,
        "AllowSingleHosts": true,
        "CorpDNS": true,
        "WantRunning": true,
        "LoggedOut": false,
        "ShieldsUp": false,
        "AdvertiseTags": [],
        "Hostname": "node",
        "NotepadURLs": false,
        "ForceDaemon": false,
        "AdvertiseRoutes": [],
        "NoSNAT": false,
        "NetfilterMode": 0,
        "AdvertiseServices": ["svc:comgu"],
        "RunSSH": false,
        "RunWebClient": false,
        "NoStatefulFiltering": false,
        "AuthKey": DUMMY_TAILSCALE_KEY,
        "Persist": {
            "PrivateNodeKey": "privkey:0000000000000000000000000000000000000000000000000000000000000002",
            "NodeID": "nTEST123CNTRL"
        }
    })
}

/// Realistic shared `/comgu` Serve config: HTTPS on 443, all three exact
/// mounts and Funnel enabled for the host.
#[must_use]
pub fn shared_serve_config(host: &str, local_port: u16) -> Value {
    let base = format!("http://127.0.0.1:{local_port}");
    let mut handlers = Map::new();
    handlers.insert("/comgu".to_owned(), json!({ "Proxy": base }));
    handlers.insert(
        "/.well-known/oauth-protected-resource/comgu/mcp".to_owned(),
        json!({ "Proxy": format!("{base}/.well-known/oauth-protected-resource/mcp") }),
    );
    handlers.insert(
        "/.well-known/oauth-authorization-server/comgu".to_owned(),
        json!({ "Proxy": format!("{base}/.well-known/oauth-authorization-server") }),
    );
    let mut web = Map::new();
    web.insert(
        format!("{host}:443"),
        json!({ "Handlers": Value::Object(handlers) }),
    );
    let mut allow_funnel = Map::new();
    allow_funnel.insert(format!("{host}:443"), Value::Bool(true));
    json!({
        "TCP": { "443": { "HTTPS": true } },
        "Web": Value::Object(web),
        "AllowFunnel": Value::Object(allow_funnel),
        "Services": {}
    })
}

/// Realistic dedicated-port Serve config (`:8443` or `:10000`) with a root
/// handler proxying to the loopback port.
#[must_use]
pub fn dedicated_serve_config(host: &str, public_port: u16, local_port: u16) -> Value {
    let mut handlers = Map::new();
    handlers.insert(
        "/".to_owned(),
        json!({ "Proxy": format!("http://127.0.0.1:{local_port}") }),
    );
    let mut web = Map::new();
    web.insert(
        format!("{host}:{public_port}"),
        json!({ "Handlers": Value::Object(handlers) }),
    );
    let mut allow_funnel = Map::new();
    allow_funnel.insert(format!("{host}:{public_port}"), Value::Bool(true));
    let mut tcp = Map::new();
    tcp.insert(public_port.to_string(), json!({ "HTTPS": true }));
    json!({
        "TCP": Value::Object(tcp),
        "Web": Value::Object(web),
        "AllowFunnel": Value::Object(allow_funnel),
        "Services": {}
    })
}

/// Same shared mapping but private Serve (`AllowFunnel` false).
#[must_use]
pub fn private_shared_serve_config(host: &str, local_port: u16) -> Value {
    let mut config = shared_serve_config(host, local_port);
    if let Some(allow) = config.get_mut("AllowFunnel").and_then(Value::as_object_mut) {
        allow.insert(format!("{host}:443"), Value::Bool(false));
    }
    config
}

/// Same shared mapping wrapped in a foreground frame (foreground frames do
/// not carry the top-level `Services` map).
#[must_use]
pub fn foreground_shared_serve_config(host: &str, local_port: u16) -> Value {
    let mut inner = shared_serve_config(host, local_port);
    if let Some(object) = inner.as_object_mut() {
        object.remove("Services");
    }
    json!({ "Foreground": { "opaque": inner } })
}
