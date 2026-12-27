#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use comgu_gemini_gateway::crypto::{base64_standard_encode, digest_b64, opaque_token};
use comgu_gemini_gateway::{BoxFuture, Clock, McpProxy, PairingGrant, ProxyRequest, ProxyResponse};
use serde_json::{Value, json};

pub const REDIRECT: &str = "https://oauth-redirect.googleusercontent.com/r/test-app";
pub const TAILSCALE_ISSUER: &str = "https://tan.tailnet.ts.net/comgu";
pub const TAILSCALE_HOST: &str = "tan.tailnet.ts.net";
pub const ZROK_ISSUER: &str = "https://tan-comgu-mcp.shares.zrok.io";
pub const ZROK_HOST: &str = "tan-comgu-mcp.shares.zrok.io";
pub const MANUAL_ISSUER: &str = "https://bridge.example.test";

pub const ZROK_HEADERS: &[(&str, &str)] = &[("Host", ZROK_HOST)];
pub const ZROK_ORIGIN: &[(&str, &str)] = &[("Origin", ZROK_ISSUER)];

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let count = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "comgu-gateway-it-{name}-{}-{count}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone)]
pub struct TestClock {
    now: Arc<AtomicU64>,
}

impl TestClock {
    pub fn new(start: u64) -> Self {
        Self {
            now: Arc::new(AtomicU64::new(start)),
        }
    }

    pub fn clock(&self) -> Clock {
        let now = Arc::clone(&self.now);
        Arc::new(move || now.load(Ordering::SeqCst))
    }

    pub fn advance(&self, millis: u64) {
        self.now.fetch_add(millis, Ordering::SeqCst);
    }

    pub fn set(&self, millis: u64) {
        self.now.store(millis, Ordering::SeqCst);
    }

    pub fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
}

#[derive(Clone)]
pub struct StubProxy {
    inner: Arc<Mutex<Vec<ProxyRequest>>>,
    authorities: Arc<Mutex<Vec<comgu_gemini_gateway::gateway::AuthenticatedProxyAuthority>>>,
    grant: PairingGrant,
}

impl Default for StubProxy {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Vec::new())),
            authorities: Arc::new(Mutex::new(Vec::new())),
            grant: PairingGrant::new([1; 32], || true),
        }
    }
}

impl StubProxy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn requests(&self) -> Vec<ProxyRequest> {
        self.inner.lock().unwrap().clone()
    }

    pub fn authorities(&self) -> Vec<comgu_gemini_gateway::gateway::AuthenticatedProxyAuthority> {
        self.authorities.lock().unwrap().clone()
    }

    pub fn into_proxy(self) -> Arc<dyn McpProxy> {
        Arc::new(self)
    }
}

impl McpProxy for StubProxy {
    fn pairing_grant(&self) -> PairingGrant {
        self.grant.clone()
    }
    fn forward_authenticated(
        &self,
        request: ProxyRequest,
        authority: comgu_gemini_gateway::gateway::AuthenticatedProxyAuthority,
    ) -> BoxFuture<'static, ProxyResponse> {
        assert_eq!(request.principal, authority.principal());
        self.authorities.lock().unwrap().push(authority);
        self.forward(request)
    }
    fn forward(&self, request: ProxyRequest) -> BoxFuture<'static, ProxyResponse> {
        let parsed: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let id = parsed.get("id").cloned().unwrap_or(Value::Null);
        let method = parsed
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let principal = request.principal.clone();
        self.inner.lock().unwrap().push(request);
        let response = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": format!("stub:{method}") }],
                "principal": principal,
            }
        });
        Box::pin(async move { ProxyResponse::json(200, &response) })
    }
}

#[derive(Clone, Debug)]
pub struct TestResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl TestResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("expected JSON body, got: {}", self.text()))
    }
}

pub struct TestClient {
    port: u16,
}

impl TestClient {
    pub fn new(port: u16) -> Self {
        Self { port }
    }

    pub fn request(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> TestResponse {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).expect("connect gateway");
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let has_host = headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("host"));
        let mut head = format!("{method} {target} HTTP/1.1\r\n");
        if !has_host {
            head.push_str(&format!("Host: 127.0.0.1:{}\r\n", self.port));
        }
        for (key, value) in headers {
            head.push_str(&format!("{key}: {value}\r\n"));
        }
        if let Some(body) = body {
            head.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        head.push_str("Connection: close\r\n\r\n");
        stream.write_all(head.as_bytes()).expect("write head");
        if let Some(body) = body {
            stream.write_all(body).expect("write body");
        }
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).expect("read response");
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("response head separator");
        let head_text = String::from_utf8_lossy(&raw[..split]).into_owned();
        let mut lines = head_text.split("\r\n");
        let status = lines
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let headers = lines
            .filter_map(|line| {
                line.split_once(':')
                    .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_owned()))
            })
            .collect();
        TestResponse {
            status,
            headers,
            body: raw[split + 4..].to_vec(),
        }
    }

    pub fn get(&self, target: &str) -> TestResponse {
        self.request("GET", target, &[], None)
    }

    pub fn get_with(&self, target: &str, headers: &[(&str, &str)]) -> TestResponse {
        self.request("GET", target, headers, None)
    }

    pub fn post_form(
        &self,
        target: &str,
        pairs: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> TestResponse {
        let body = encode_form(pairs);
        let mut all: Vec<(&str, &str)> =
            vec![("Content-Type", "application/x-www-form-urlencoded")];
        all.extend_from_slice(headers);
        self.request("POST", target, &all, Some(body.as_bytes()))
    }

    pub fn post_json(&self, target: &str, value: &Value, headers: &[(&str, &str)]) -> TestResponse {
        let body = serde_json::to_vec(value).unwrap();
        let mut all: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
        all.extend_from_slice(headers);
        self.request("POST", target, &all, Some(&body))
    }

    pub fn post_raw(
        &self,
        target: &str,
        content_type: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> TestResponse {
        let mut all: Vec<(&str, &str)> = vec![("Content-Type", content_type)];
        all.extend_from_slice(headers);
        self.request("POST", target, &all, Some(body))
    }

    pub fn mcp(
        &self,
        token: Option<&str>,
        value: &Value,
        headers: &[(&str, &str)],
    ) -> TestResponse {
        let body = serde_json::to_vec(value).unwrap();
        let auth = token.map(|token| format!("Bearer {token}"));
        let mut all: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
        if let Some(auth) = auth.as_deref() {
            all.push(("Authorization", auth));
        }
        all.extend_from_slice(headers);
        self.request("POST", "/mcp", &all, Some(&body))
    }
}

pub fn encode_form(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

pub fn combine<'a>(
    first: &[(&'a str, &'a str)],
    second: &[(&'a str, &'a str)],
) -> Vec<(&'a str, &'a str)> {
    let mut out = first.to_vec();
    out.extend_from_slice(second);
    out
}

pub fn pkce() -> (String, String) {
    let verifier = opaque_token().unwrap();
    let challenge = digest_b64(verifier.as_bytes());
    (verifier, challenge)
}

pub fn extract_confirmation(html: &str) -> String {
    let marker = "name=\"confirmation\" value=\"";
    let start = html.find(marker).expect("confirmation field") + marker.len();
    let end = html[start..].find('"').expect("confirmation end") + start;
    html[start..end].to_owned()
}

pub fn extract_continue_href(html: &str) -> String {
    let marker = "id=\"continue\" href=\"";
    let start = html.find(marker).expect("continue link") + marker.len();
    let end = html[start..].find('"').expect("continue end") + start;
    html[start..end].replace("&amp;", "&")
}

pub fn register_client(
    client: &TestClient,
    headers: &[(&str, &str)],
    auth_method: &str,
) -> TestResponse {
    client.post_json(
        "/register",
        &json!({
            "redirect_uris": [REDIRECT],
            "token_endpoint_auth_method": auth_method,
        }),
        headers,
    )
}

pub struct Tokens {
    pub access: String,
    pub refresh: String,
    pub response: Value,
}

pub fn authorize_code(
    client: &TestClient,
    issuer: &str,
    client_id: &str,
    pin: &str,
    request_headers: &[(&str, &str)],
    origin_headers: &[(&str, &str)],
) -> (String, String) {
    let redirect = REDIRECT;
    let (verifier, challenge) = pkce();
    let state = "state-fixture-1234567890";
    let resource = format!("{issuer}/mcp");
    let query = encode_form(&[
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("resource", resource.as_str()),
    ]);
    let consent = client.get_with(&format!("/authorize?{query}"), request_headers);
    assert_eq!(consent.status, 200, "consent page: {}", consent.text());
    let confirmation = extract_confirmation(&consent.text());
    let form = [
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("resource", resource.as_str()),
        ("pin", pin),
        ("confirmation", confirmation.as_str()),
    ];
    let approval = client.post_form(
        "/authorize",
        &form,
        &combine(request_headers, origin_headers),
    );
    assert_eq!(approval.status, 200, "approval: {}", approval.text());
    let href = extract_continue_href(&approval.text());
    let url = url::Url::parse(&href).expect("continue href");
    let code = url
        .query_pairs()
        .find(|(key, _)| key == "code")
        .map(|(_, value)| value.into_owned())
        .expect("authorization code");
    let returned_state = url
        .query_pairs()
        .find(|(key, _)| key == "state")
        .map(|(_, value)| value.into_owned());
    assert_eq!(returned_state.as_deref(), Some(state));
    (code, verifier)
}

#[allow(clippy::too_many_arguments)]
pub fn exchange_code(
    client: &TestClient,
    client_id: &str,
    client_secret: &str,
    code: &str,
    verifier: &str,
    auth_method: &str,
    request_headers: &[(&str, &str)],
) -> TestResponse {
    let redirect = REDIRECT;
    let mut pairs: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect),
        ("code_verifier", verifier),
    ];
    let basic = format!(
        "Basic {}",
        base64_standard_encode(format!("{client_id}:{client_secret}").as_bytes())
    );
    let mut headers: Vec<(&str, &str)> = request_headers.to_vec();
    match auth_method {
        "client_secret_post" => {
            pairs.push(("client_id", client_id));
            pairs.push(("client_secret", client_secret));
        }
        "client_secret_basic" => headers.push(("Authorization", basic.as_str())),
        "none" => pairs.push(("client_id", client_id)),
        other => panic!("unknown auth method {other}"),
    }
    client.post_form("/token", &pairs, &headers)
}

#[allow(clippy::too_many_arguments)]
pub fn authorize_and_exchange(
    client: &TestClient,
    issuer: &str,
    client_id: &str,
    client_secret: &str,
    pin: &str,
    auth_method: &str,
    request_headers: &[(&str, &str)],
    origin_headers: &[(&str, &str)],
) -> Tokens {
    let (code, verifier) = authorize_code(
        client,
        issuer,
        client_id,
        pin,
        request_headers,
        origin_headers,
    );
    let token = exchange_code(
        client,
        client_id,
        client_secret,
        &code,
        &verifier,
        auth_method,
        request_headers,
    );
    assert_eq!(token.status, 200, "token: {}", token.text());
    let response = token.json();
    Tokens {
        access: response["access_token"]
            .as_str()
            .expect("access_token")
            .to_owned(),
        refresh: response["refresh_token"]
            .as_str()
            .expect("refresh_token")
            .to_owned(),
        response,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn refresh(
    client: &TestClient,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    auth_method: &str,
    resource: Option<&str>,
    request_headers: &[(&str, &str)],
) -> TestResponse {
    let mut pairs: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    if let Some(resource) = resource {
        pairs.push(("resource", resource));
    }
    let basic = format!(
        "Basic {}",
        base64_standard_encode(format!("{client_id}:{client_secret}").as_bytes())
    );
    let mut headers: Vec<(&str, &str)> = request_headers.to_vec();
    match auth_method {
        "client_secret_post" => {
            pairs.push(("client_id", client_id));
            pairs.push(("client_secret", client_secret));
        }
        "client_secret_basic" => headers.push(("Authorization", basic.as_str())),
        "none" => pairs.push(("client_id", client_id)),
        other => panic!("unknown auth method {other}"),
    }
    client.post_form("/token", &pairs, &headers)
}

pub fn mcp_rpc(id: u64, method: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": {},
    })
}

pub fn state_json(dir: &Path) -> Value {
    let raw = std::fs::read_to_string(dir.join("pairing.json")).expect("pairing.json");
    serde_json::from_str(&raw).expect("pairing state JSON")
}

pub fn log_lines(dir: &Path) -> Vec<Value> {
    let raw = std::fs::read_to_string(dir.join("handshake-status.ndjson")).unwrap_or_default();
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("ndjson line"))
        .collect()
}

pub fn prove_zrok(gateway: &comgu_gemini_gateway::RunningGateway, client: &TestClient) {
    let proof = gateway.zrok_begin_proof().expect("begin zrok proof");
    let response = client.get_with(&proof.path, ZROK_HEADERS);
    assert_eq!(response.status, 200, "proof challenge: {}", response.text());
    assert_eq!(response.text(), proof.response);
    gateway
        .zrok_complete_proof(true)
        .expect("complete zrok proof");
    assert!(gateway.zrok_ready());
}
