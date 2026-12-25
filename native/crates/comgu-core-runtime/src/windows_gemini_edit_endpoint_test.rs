//! Hosted Windows-only synthetic held-editor endpoint qualification.
//! The unsupported generic ProfileLease is not bypassed in production.
//! Scratch has an independent fixture lock and no installed profile, real
//! OAuth account, user data, terminal or external provider.

#[path = "../tests/support/gateway.rs"]
mod gateway_support;
#[path = "../tests/support/mod.rs"]
mod support;

use crate::gemini_edit_backend::GeminiWorkspaceEditor;
use crate::gemini_files::GeminiFiles;
use crate::{
    BoundedLog, ConnectionConfig, ConnectionManager, DEFAULT_LOG_LIMIT_BYTES, GeminiGatewayConfig,
    RouteSpec, RouteTokens, Settings, SettingsEdit, core_capabilities,
};
use comgu_core_backend::NativeCoreBackend;
use comgu_files::ApprovedRoots;
use comgu_gemini_gateway::crypto::digest_hex;
use comgu_mcp_server::{LiveContext, McpServer, McpServerConfig, RunningServer};
use gateway_support::*;
use serde_json::{Value, json};
use std::{fs, path::Path, sync::Arc};
use support::Scratch;

struct Endpoint {
    manager: ConnectionManager,
    server: RunningServer,
    tokens: RouteTokens,
    editor: Option<Arc<GeminiWorkspaceEditor>>,
}
impl Endpoint {
    fn start(profile: &Path, restore: bool, permit_editor: bool) -> Self {
        let settings = Settings::load(profile).unwrap();
        let host = core_capabilities();
        let caps = settings.restrict(host);
        let editor = if permit_editor {
            // On hosted Windows CI this fixture MUST obtain a real qualified
            // held native root. Do not silently fall back to read-only.
            Some(Arc::new(
                GeminiWorkspaceEditor::start(&settings, profile, host)
                    .unwrap()
                    .expect("Windows held editor fixture"),
            ))
        } else {
            None
        };
        let grant = editor
            .as_ref()
            .map(|editor| editor.grant())
            .unwrap_or_else(|| settings.live_pairing_grant(profile, host, &[]).unwrap());
        let tokens = RouteTokens::for_grant(profile, Some(grant.digest())).unwrap();
        let config = McpServerConfig::new(
            tokens.core(),
            tokens.desktop(),
            tokens.gemini(),
            "5.0.1-windows-held-fixture",
        )
        .unwrap();
        let roots = Arc::new(ApprovedRoots::new());
        for (alias, path) in settings.root_pairs() {
            roots.add_root(&alias, &path).unwrap();
        }
        let backend = NativeCoreBackend::new(roots);
        let gemini = GeminiFiles::from_settings(&settings.approved_roots)
            .unwrap()
            .with_editor(editor.clone());
        let gemini_caps = gemini.capabilities(caps);
        let raw_grant = grant.clone();
        let server = McpServer::new(config, move || LiveContext { capabilities: caps }, backend)
            .with_gemini_backend(gemini_caps, gemini)
            .with_gemini_guard(move || raw_grant.is_current())
            .start()
            .unwrap();
        let gateway = if restore {
            GeminiGatewayConfig::restore(0)
        } else {
            GeminiGatewayConfig::start(
                RouteSpec::Manual {
                    issuer: MANUAL_ISSUER.into(),
                },
                0,
            )
        };
        let log = BoundedLog::open(profile, DEFAULT_LOG_LIMIT_BYTES);
        let manager = ConnectionManager::start(
            ConnectionConfig::new().with_gateway(gateway),
            Some(grant),
            profile,
            &server,
            &log,
        );
        assert!(manager.gateway_port().is_some());
        Self {
            manager,
            server,
            tokens,
            editor,
        }
    }
    fn pair(&self) -> (String, String, String, String) {
        let client = TestClient::new(self.manager.gateway_port().unwrap());
        let pin = self.manager.gateway().unwrap().arm().unwrap().pin;
        let client_row = register_client(&client, &[], "client_secret_post").json();
        let id = client_row["client_id"].as_str().unwrap().to_owned();
        let secret = client_row["client_secret"].as_str().unwrap().to_owned();
        let tokens = authorize_and_exchange(
            &client,
            MANUAL_ISSUER,
            &id,
            &secret,
            &pin,
            "client_secret_post",
            &[],
            &[],
        );
        (id, secret, tokens.access, tokens.refresh)
    }
    fn shutdown(mut self) {
        self.manager.shutdown();
        self.server.stop();
    }
}

#[test]
fn windows_held_editor_authenticated_gateway_receipt_and_grant_revocation() {
    let scratch = Scratch::new("windows-edit-endpoint");
    let profile = scratch.profile();
    assert!(matches!(
        comgu_profile::ProfileLease::try_acquire(&profile),
        Err(comgu_profile::LeaseError::Unsupported)
    ));
    let fixture_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(profile.join(".windows-endpoint-fixture.lock"))
        .unwrap();
    fixture_lock.try_lock().unwrap();
    let alpha = scratch.dir("alpha");
    let beta = scratch.dir("beta");
    let alpha_file = scratch.file("alpha/note.txt", b"alpha original\n");
    let beta_file = scratch.file("beta/note.txt", b"\xef\xbb\xbfbeta original\r\n");
    Settings::edit(&profile, SettingsEdit::Add(alpha)).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(beta)).unwrap();
    for alias in ["alpha", "beta"] {
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: alias.into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
    }
    let readonly = Endpoint::start(&profile, false, false);
    let (old_id, old_secret, old_access, old_refresh) = readonly.pair();
    readonly
        .manager
        .gateway()
        .unwrap()
        .save_route("beta")
        .unwrap();
    let old_raw = readonly.tokens.clone();
    let old_client = TestClient::new(readonly.manager.gateway_port().unwrap());
    let list = old_client.mcp(Some(&old_access), &list_body(), &[]).rpc();
    assert!(
        !list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "files_patch_v1")
    );
    readonly.shutdown();

    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "beta".into(),
            chatgpt: true,
            gemini: "edit".into(),
        },
    )
    .unwrap();
    let editor = Endpoint::start(&profile, true, true);
    let client = TestClient::new(editor.manager.gateway_port().unwrap());
    assert_eq!(client.mcp(Some(&old_access), &list_body(), &[]).status, 401);
    assert_eq!(
        refresh(
            &client,
            &old_id,
            &old_secret,
            &old_refresh,
            "client_secret_post",
            None,
            &[]
        )
        .status,
        400
    );
    assert_ne!(editor.tokens.gemini(), old_raw.gemini());
    assert_eq!(editor.tokens.core(), old_raw.core());
    assert_eq!(editor.tokens.desktop(), old_raw.desktop());
    let (_id, _secret, access, _refresh) = editor.pair();
    let list = client.mcp(Some(&access), &list_body(), &[]).rpc();
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["read", "find", "files_patch_v1"]);
    let patch_tool = tools.last().unwrap();
    assert_eq!(patch_tool["annotations"]["destructiveHint"], true);
    assert_eq!(patch_tool["annotations"]["idempotentHint"], false);
    assert_eq!(patch_tool["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        patch_tool["inputSchema"]["properties"]["workspace"]["enum"],
        json!(["beta"])
    );
    assert!(
        patch_tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("workspace"))
    );
    let args = |alias: &str| {
        json!({
            "workspace":alias,"path":"note.txt","expected_sha256":digest_hex(b"\xef\xbb\xbfbeta original\r\n"),
            "patch":{"old_text":"beta original","new_text":"beta changed"}
        })
    };
    let call = |name: &str, arguments: Value| {
        client
            .mcp(Some(&access), &call_body(json!(7), name, arguments), &[])
            .rpc()
    };
    assert_eq!(
        call("files_patch_v1", args("alpha"))["result"]["isError"],
        true
    );
    let mut omitted = args("beta");
    omitted.as_object_mut().unwrap().remove("workspace");
    assert_eq!(call("files_patch_v1", omitted)["result"]["isError"], true);
    assert_eq!(
        call("apply_patch", json!({"patch":"not available"}))["error"]["code"],
        -32602
    );
    let read = call("read", json!({"workspace":"beta","paths":["note.txt"]}));
    assert!(
        read["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&digest_hex(b"\xef\xbb\xbfbeta original\r\n"))
    );
    // The shared mutation claim is the same claim taken by ChatGPT's
    // complete V4A transaction and owner Settings::edit. Verify the actual
    // Windows endpoint cannot dispatch while another holder owns it.
    let claim = comgu_files::claim_mutation().unwrap();
    let (entered, ready) = std::sync::mpsc::channel();
    editor.editor.as_ref().unwrap().notify_next_claim(entered);
    let (done, result) = std::sync::mpsc::channel();
    let success = std::thread::scope(|scope| {
        scope.spawn(|| {
            done.send(call("files_patch_v1", args("beta"))).unwrap();
        });
        let reached_claim = ready.recv_timeout(std::time::Duration::from_secs(10));
        let while_blocked = result.recv_timeout(std::time::Duration::from_millis(30));
        let before_release = fs::read(&beta_file);
        // Release before asserting so a failed assertion cannot leave the
        // scoped test worker waiting for the fixture's own mutation claim.
        drop(claim);
        reached_claim.expect("authenticated handler arrived at the mutation claim");
        assert!(matches!(
            while_blocked,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(before_release.unwrap(), b"\xef\xbb\xbfbeta original\r\n");
        result
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    let expected = json!({"status":"updated","path":"note.txt","sha256":digest_hex(b"\xef\xbb\xbfbeta changed\r\n")});
    assert_ne!(success["result"]["isError"], true, "{success}");
    assert_eq!(success["result"]["structuredContent"], expected);
    assert_eq!(
        success["result"]["content"][0]["text"],
        expected.to_string()
    );
    assert_eq!(
        fs::read(&beta_file).unwrap(),
        b"\xef\xbb\xbfbeta changed\r\n"
    );
    assert_eq!(fs::read(&alpha_file).unwrap(), b"alpha original\n");
    assert_eq!(
        call("files_patch_v1", args("beta"))["result"]["isError"],
        true
    );

    let port = editor.server.port();
    let core = support::url_path(editor.server.core_url(), port);
    let revoked_core_alias = support::post_json(
        port,
        core,
        &support::call_body(json!(8), "files_patch_v1", args("beta")),
    )
    .rpc();
    assert_eq!(revoked_core_alias["error"]["code"], -32602);
    let raw = support::url_path(editor.server.gemini_url(), port);
    Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
    Settings::edit(&profile, SettingsEdit::ReadOnly(false)).unwrap();
    assert_eq!(client.mcp(Some(&access), &list_body(), &[]).status, 401);
    let denied = support::post_json(
        port,
        raw,
        &support::call_body(json!(9), "files_patch_v1", args("beta")),
    );
    assert_eq!(denied.status, 404);
    assert_eq!(
        fs::read(&beta_file).unwrap(),
        b"\xef\xbb\xbfbeta changed\r\n"
    );
    editor.shutdown();
}
