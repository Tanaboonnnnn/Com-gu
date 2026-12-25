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
use std::{fs, os::windows::fs::OpenOptionsExt, path::Path, sync::Arc};
use support::Scratch;

struct Endpoint {
    manager: ConnectionManager,
    server: RunningServer,
    tokens: RouteTokens,
    editor: Option<Arc<GeminiWorkspaceEditor>>,
}
impl Endpoint {
    fn start(profile: &Path, restore: bool, expect_editor: bool) -> Self {
        let settings = Settings::load(profile).unwrap();
        let host = core_capabilities();
        let caps = settings.restrict(host);
        // Invoke the same production CoreRuntime composition, never inject an
        // editor or construct an alternate gateway grant from fixture state.
        let gemini = GeminiFiles::from_profile(&settings, profile, host).unwrap();
        let editor = gemini.fixture_editor();
        assert_eq!(
            editor.is_some(),
            expect_editor,
            "Windows production held-root qualification"
        );
        let grant = gemini
            .pairing_grant()
            .expect("current scoped production pairing grant");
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
        let server = gemini
            .configure_server(
                McpServer::new(config, move || LiveContext { capabilities: caps }, backend),
                caps,
            )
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
fn windows_production_held_editor_authenticated_gateway_receipt_and_grant_revocation() {
    let scratch = Scratch::new("windows-edit-endpoint");
    let profile = scratch.profile();
    assert!(matches!(
        comgu_profile::ProfileLease::try_acquire(&profile),
        Err(comgu_profile::LeaseError::Unsupported)
    ));
    // The unique zero-share fixture handle remains held through the test.
    let _fixture_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .create_new(true)
        .open(profile.join(".windows-endpoint-fixture.lock"))
        .unwrap();
    let alpha = scratch.dir("alpha");
    let beta = scratch.dir("beta");
    let alpha_file = scratch.file("alpha/note.txt", b"alpha original\n");
    let beta_file = scratch.file("beta/note.txt", b"\xef\xbb\xbfbeta original\r\n");
    let generic_file = scratch.file("beta/generic.txt", b"generic original\n");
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
        SettingsEdit::ShareQualified {
            alias: "beta".into(),
            chatgpt: true,
            gemini: "edit".into(),
            host_ceiling: core_capabilities(),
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
    assert_eq!(
        names,
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "files_patch_v1"
        ]
    );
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
        call("apply_patch", json!({"patch":"not available"}))["result"]["isError"],
        true
    );
    let generic = call(
        "apply_patch",
        json!({"workspace":"beta","patch":"*** Begin Patch\n*** Update File: generic.txt\n@@\n-generic original\n+generic changed\n*** End Patch"}),
    );
    assert_eq!(
        generic["result"]["structuredContent"]["status"], "updated",
        "{generic}"
    );
    assert_eq!(fs::read(&generic_file).unwrap(), b"generic changed\n");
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

#[test]
fn windows_production_gemini_composition_preserves_v2_and_requires_disk_edit_and_host_ceiling() {
    let scratch = Scratch::new("windows-production-edit-grants");
    let profile = scratch.profile();
    let root = scratch.dir("workspace");
    let file = scratch.file("workspace/note.txt", b"ordinary original\n");
    // The unique zero-share fixture handle remains held through the test.
    let _fixture_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .create_new(true)
        .open(profile.join(".windows-endpoint-fixture.lock"))
        .unwrap();
    Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
    let share = |mode: &str| {
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "workspace".into(),
                chatgpt: true,
                gemini: mode.into(),
            },
        )
        .unwrap()
    };
    share("read");
    let host = core_capabilities();
    let settings = Settings::load(&profile).unwrap();
    // An approved read folder can be promoted but the hint must not mutate
    // settings or expose patch until the local owner explicitly saves edit.
    let before_hint = fs::read(profile.join(crate::SETTINGS_FILE)).unwrap();
    assert!(settings.gemini_edit_available("workspace", host));
    assert!(!settings.gemini_edit_available("missing", host));
    assert_eq!(
        fs::read(profile.join(crate::SETTINGS_FILE)).unwrap(),
        before_hint
    );
    let mut unqualified = settings.clone();
    unqualified.approved_roots[0].path = scratch.path.join("absent");
    assert!(!unqualified.gemini_edit_available("workspace", host));
    let v2 = settings.live_pairing_grant(&profile, host, &[]).unwrap();
    let read = GeminiFiles::from_profile(&settings, &profile, host).unwrap();
    let grant = read.pairing_grant();
    assert!(read.fixture_editor().is_none());
    assert!(!read.capabilities(host).edit);
    assert_eq!(grant.unwrap().digest(), v2.digest());

    // A host-only in-memory edit flag is not a disk matching owner grant.
    let mut override_settings = settings;
    override_settings.approved_roots[0].gemini = "edit".into();
    let denied = GeminiFiles::from_profile(&override_settings, &profile, host).unwrap();
    let grant = denied.pairing_grant();
    assert!(denied.fixture_editor().is_none());
    assert!(grant.is_none());
    assert!(!denied.capabilities(host).edit);

    let before_denied = fs::read(profile.join(crate::SETTINGS_FILE)).unwrap();
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "workspace".into(),
                chatgpt: true,
                gemini: "edit".into(),
            }
        ),
        Err(crate::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::ShareQualified {
                alias: "workspace".into(),
                chatgpt: true,
                gemini: "edit".into(),
                host_ceiling: crate::EffectiveCapabilities::default(),
            }
        ),
        Err(crate::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::ShareQualified {
                alias: "workspace".into(),
                chatgpt: true,
                gemini: "edit".into(),
                host_ceiling: crate::EffectiveCapabilities {
                    edit: false,
                    ..host
                },
            }
        ),
        Err(crate::SettingsError::GeminiEditUnavailable)
    );
    // A denied promotion must not change settings or the pairing epoch.
    assert_eq!(
        fs::read(profile.join(crate::SETTINGS_FILE)).unwrap(),
        before_denied
    );
    Settings::edit(
        &profile,
        SettingsEdit::ShareQualified {
            alias: "workspace".into(),
            chatgpt: true,
            gemini: "edit".into(),
            host_ceiling: host,
        },
    )
    .unwrap();
    let settings = Settings::load(&profile).unwrap();
    for ceiling in [
        crate::EffectiveCapabilities {
            read: false,
            ..host
        },
        crate::EffectiveCapabilities {
            edit: false,
            ..host
        },
    ] {
        assert!(!settings.gemini_edit_available("workspace", ceiling));
        let v2 = settings.live_pairing_grant(&profile, ceiling, &[]).unwrap();
        let limited = GeminiFiles::from_profile(&settings, &profile, ceiling).unwrap();
        let grant = limited.pairing_grant();
        assert!(limited.fixture_editor().is_none());
        assert!(!limited.capabilities(ceiling).edit);
        assert_eq!(grant.unwrap().digest(), v2.digest());
    }
    let qualified = GeminiFiles::from_profile(&settings, &profile, host).unwrap();
    let grant = qualified.pairing_grant();
    assert!(
        qualified.fixture_editor().is_some(),
        "real native root must qualify"
    );
    assert!(qualified.capabilities(host).edit);
    let grant = grant.unwrap();
    assert!(grant.is_current());
    let v2 = settings.live_pairing_grant(&profile, host, &[]).unwrap();
    assert_ne!(grant.digest(), v2.digest());
    Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
    assert!(!grant.is_current());
    let readonly = Settings::load(&profile).unwrap();
    assert!(!readonly.gemini_edit_available("workspace", host));
    // The owner may retain an earlier edit preference without thereby
    // acquiring write authority while read-only is active.
    Settings::edit(
        &profile,
        SettingsEdit::ShareQualified {
            alias: "workspace".into(),
            chatgpt: true,
            gemini: "edit".into(),
            host_ceiling: host,
        },
    )
    .unwrap();
    let denied = GeminiFiles::from_profile(&readonly, &profile, host).unwrap();
    let grant = denied.pairing_grant();
    assert!(denied.fixture_editor().is_none());
    assert!(!denied.capabilities(host).edit);
    assert_eq!(
        grant.unwrap().digest(),
        readonly
            .live_pairing_grant(&profile, host, &[])
            .unwrap()
            .digest()
    );
    assert_eq!(fs::read(file).unwrap(), b"ordinary original\n");
    Settings::edit(&profile, SettingsEdit::ReadOnly(false)).unwrap();
    share("read");
    let after_downgrade = fs::read(profile.join(crate::SETTINGS_FILE)).unwrap();
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "workspace".into(),
                chatgpt: true,
                gemini: "edit".into(),
            }
        ),
        Err(crate::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(
        fs::read(profile.join(crate::SETTINGS_FILE)).unwrap(),
        after_downgrade
    );
    Settings::edit(
        &profile,
        SettingsEdit::ShareQualified {
            alias: "workspace".into(),
            chatgpt: true,
            gemini: "edit".into(),
            host_ceiling: host,
        },
    )
    .unwrap();
    assert!(
        GeminiFiles::from_profile(&Settings::load(&profile).unwrap(), &profile, host)
            .unwrap()
            .fixture_editor()
            .is_some()
    );
}
