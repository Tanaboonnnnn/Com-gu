"""Static checks for the Windows Desktop v5 source. Never builds or launches Tauri/WebView2."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import tomllib
import unittest

APP = Path(__file__).resolve().parents[1]
CHECKOUT = APP.parents[1]


class ActivityPage(HTMLParser):
    def __init__(self):
        super().__init__()
        self.resources = []
        self.scripts = []
        self.pages = []
        self.panels = []
        self.in_script = False
        self.inline_script_text = ""

    def handle_starttag(self, tag, attrs):
        allowed = {
            "html": {"lang"}, "head": set(), "meta": {"name", "content", "charset"},
            "title": set(), "link": {"rel", "href"}, "body": set(),
            "div": {"class", "id", "role", "hidden", "aria-live", "data-panel"},
            "header": set(), "span": {"class", "id", "data-state", "aria-hidden"},
            "img": {"src", "alt"}, "h1": {"class"}, "h2": {"id"},
            "main": set(), "section": {"class", "aria-labelledby"},
            "aside": {"id", "class", "aria-labelledby"}, "p": {"class", "id"},
            "button": {"id", "class", "type", "data-page", "aria-current", "disabled"},
            "script": {"src", "defer"}, "nav": set(), "code": {"class"},
            "strong": set(),
        }
        if tag not in allowed or any(name not in allowed[tag] for name, _ in attrs):
            raise ValueError("unexpected element or attribute")
        attr = dict(attrs)
        if len(attr) != len(attrs):
            raise ValueError("duplicate attribute")
        if tag == "button" and "data-page" in attr:
            self.pages.append(attr["data-page"])
        if tag == "div" and "data-panel" in attr:
            self.panels.append(attr["data-panel"])
        if tag == "link":
            if attr.get("rel") != "stylesheet" or attr.get("href") not in (
                "./styles.css", "./activity.css",
            ):
                raise ValueError("unexpected stylesheet")
            self.resources.append(attr["href"][2:])
        if tag == "img":
            if attr != {"src": "./comgu-logo.jpg", "alt": ""}:
                raise ValueError("unexpected image")
            self.resources.append("comgu-logo.jpg")
        if tag == "script":
            if attr != {"src": "./activity.js", "defer": None}:
                raise ValueError("unexpected script")
            self.resources.append("activity.js")
            self.scripts.append(attr["src"])
            self.in_script = True

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)

    def handle_endtag(self, tag):
        if tag == "script":
            self.in_script = False

    def handle_data(self, data):
        if self.in_script and data.strip():
            self.inline_script_text += data


class SourceChecks(unittest.TestCase):
    def test_main_keeps_webview_locked_down_and_registers_activity_commands(self):
        rust = (APP / "src/main.rs").read_text(encoding="utf-8")
        for item in (
            "activity::parse_profile_arg", "activity::admit_profile",
            ".invoke_handler(tauri::generate_handler![", "activity::activity_list",
            "activity::activity_detail", "activity::core_status", "activity::core_stop",
            "activity::tools_state", "activity::connections_state",
            "activity::settings_summary",
            "WebviewUrl::App(\"index.html\".into())",
            ".use_https_scheme(true)", ".browser_extensions_enabled(false)",
            ".data_directory(path)", ".incognito(true)", ".devtools(false)",
            ".on_navigation(|url| origin::is_packaged_document(url.as_str()))",
            "NewWindowResponse::Deny", "PermissionResponse::Deny",
            ".on_download(|_, _| false)", ".run(tauri::generate_context!())",
        ):
            self.assertIn(item, rust)
        self.assertIn("activity::ActivityState::new(profile)", rust)
        self.assertTrue(
            ".manage(activity::ActivityState::new(profile))" in rust
            or ".manage(state)" in rust
        )
        for item in (
            "mod updater;", ".manage(updater::UpdateState::default())",
            "updater::update_status", "updater::update_check", "updater::update_install",
        ):
            self.assertIn(item, rust)
        for item in (
            ".disable_javascript()", "WebviewUrl::External", "std::net", "Command::new",
            ".plugin(", "user_data_directory", "tauri::command", "std::fs",
        ):
            self.assertNotIn(item, rust)

    def test_core_host_runs_hosted_without_native_window_actions(self):
        rust = (APP / "src/core_host.rs").read_text(encoding="utf-8")
        for item in (
            "run_own_local_core_hosted", "CoreRuntime::start_shared",
            "ControlHost::new", "serve_windows", "shutdown_runtime",
            "exit_code", "pipe.join()",
        ):
            self.assertIn(item, rust)
        for item in (
            "run_own_local_core_with_preview", "dispatch_with_workspace_preview_until_close",
            "LocalCoreHomeOffer", "LocalWorkspaceIntent", "LocalCoreStop",
        ):
            self.assertNotIn(item, rust)
        main = (APP / "src/main.rs").read_text(encoding="utf-8")
        self.assertIn("core_host::CoreHost::spawn", main)
        self.assertLess(
            main.index("WebviewWindowBuilder::new"),
            main.index("core_host::CoreHost::spawn"),
        )

    def test_activity_client_uses_the_shared_wire_codec_and_private_pipe(self):
        rust = (APP / "src/activity.rs").read_text(encoding="utf-8")
        for item in (
            '#[path = "../../../native/crates/comgu-local-control/src/activity.rs"]',
            '#[path = "../../../native/crates/comgu-local-control/src/windows_client.rs"]',
            '#[path = "../../../native/crates/comgu-local-control/src/state.rs"]',
            "windows_client::admit_profile", "windows_client::read_token",
            "windows_client::pipe_name", "OpenOptions", "security_qos_flags",
            "SECURITY_SQOS_PRESENT", "SECURITY_IDENTIFICATION", "decode_list_reply",
            "decode_detail_reply", "ACTIVITY_REPLY_LIMIT", "spawn_blocking",
            "activity_list", "activity_detail", "parse_profile_arg", "valid_job_id",
            "status_frame", "stop_frame", "decode_status_report", "STATUS_REPLY_LIMIT",
            "StatusReply", "StatusReport", "StatusFailure", "core_status", "core_stop",
            "CoreStatus", "core_version", "shutdown",
            "tools_state_frame", "connections_state_frame", "settings_summary_frame",
            "tools.state", "connections.state", "settings.summary",
            "STATE_REPLY_LIMIT", "decode_tools_state_reply",
            "decode_connections_state_reply", "decode_settings_summary_reply",
            "StateDecodeError", "StateError", "tools_state", "connections_state",
            "settings_summary",
        ):
            self.assertIn(item, rust)
        for item in (
            "TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
            "std::process", "unsafe", "reqwest", "http://", "https://", "tokio",
            "ensure_token",
        ):
            self.assertNotIn(item, rust)

    def test_tauri_config_keeps_build_authority_off_and_strict_csp(self):
        c = json.loads((APP / "tauri.conf.json").read_text(encoding="utf-8"))
        self.assertEqual(set(c), {"productName", "version", "identifier", "build", "app", "bundle"})
        self.assertEqual(c["identifier"], "dev.comgu.v5.desktop")
        self.assertEqual(c["build"], {"frontendDist": [
            "assets/index.html",
            "assets/activity.js",
            "assets/activity.css",
            "../desktop-windows-home/assets/styles.css",
            "../../artwork/comgu-logo.jpg",
        ]})
        a = c["app"]
        self.assertEqual(set(a), {"withGlobalTauri", "windows", "security"})
        self.assertIs(a["withGlobalTauri"], False)
        self.assertEqual(a["windows"], [])
        self.assertEqual(a["security"].keys(), {"capabilities", "assetProtocol", "csp"})
        self.assertEqual(a["security"]["capabilities"], [])
        self.assertEqual(a["security"]["assetProtocol"], {"enable": False, "scope": []})
        csp = a["security"]["csp"]
        self.assertEqual(set(csp.split("; ")), {
            "default-src 'self'", "script-src 'self'", "style-src 'self'", "img-src 'self'",
            "connect-src 'self' ipc: http://ipc.localhost", "object-src 'none'",
            "base-uri 'none'", "form-action 'none'", "frame-ancestors 'none'",
        })
        for bad in ("'unsafe-inline'", "'unsafe-eval'", "*", "https://"):
            self.assertNotIn(bad, csp)
        self.assertEqual(csp.count("http://"), 1)
        self.assertIn("http://ipc.localhost", csp)
        self.assertEqual(c["bundle"], {
            "active": False, "resources": [], "externalBin": [], "icon": [],
        })

    def test_packaged_page_has_running_history_and_detail_with_local_assets(self):
        html = (APP / "assets/index.html").read_text(encoding="utf-8")
        page = ActivityPage()
        page.feed(html)
        self.assertCountEqual(
            page.resources, ["styles.css", "activity.css", "comgu-logo.jpg", "activity.js"],
        )
        self.assertEqual(page.scripts, ["./activity.js"])
        self.assertEqual(page.inline_script_text, "")
        self.assertEqual(page.pages, ["activity", "status", "tools", "connections", "profile"])
        self.assertEqual(page.panels, ["activity", "status", "tools", "connections", "profile"])
        for item in ("Running", "History", "Job detail", "running-list", "history-list",
                     "detail-body", "activity-error", "Select a job",
                     "Status", "Tools", "Connections", "Profile", "Core state",
                     "Start Core", "Stop Core", "not reported by Core yet",
                     "read", "view_image", "find", "apply_patch", "exec_command",
                     "write_stdin", "observe", "computer", "chat-on-steroids-gemini",
                     "ChatGPT · Core surface", "ChatGPT · Desktop surface", "Dotmai",
                     "Gemini · combined gateway", "OpenAI tunnel (OAI)", "Tailscale",
                     "zrok2", "status --profile", "shutdown", "activity.list",
                     "activity.detail", "tools.state", "connections.state",
                     "settings.summary", "documented reference",
                     "tools-live-state", "tools-live-message", "tools-surfaces",
                     "tools-error", "connections-channels-state",
                     "connections-channels-message", "connections-error",
                     "channel-chatgpt-core-state", "channel-chatgpt-core-detail",
                     "channel-chatgpt-desktop-state", "channel-chatgpt-desktop-detail",
                     "channel-dotmai-state", "channel-dotmai-detail",
                     "channel-gemini-gateway-state", "channel-gemini-gateway-detail",
                     "channel-oai-tunnel-state", "channel-oai-tunnel-detail",
                     "channel-tailscale-state", "channel-tailscale-detail",
                     "channel-zrok2-state", "channel-zrok2-detail",
                     "profile-settings", "profile-settings-message",
                     "profile-settings-body", "profile-error",
                     "profile-path", "status-core",
                     "connections-core", "status-admission", "profile-admission",
                     "status-start-note", "status-action-result"):
            self.assertIn(item, html)
        self.assertNotIn("http://", html)
        self.assertNotIn("https://", html)
        self.assertNotIn("onclick", html.lower())
        self.assertNotIn("<iframe", html.lower())
        for bad in ("<script></script>", '<a href="https://example.invalid">x</a>',
                    '<img src="./other" alt="" />', '<div onclick="f()"></div>'):
            with self.assertRaises(ValueError):
                ActivityPage().feed(bad)

    def test_activity_assets_are_vanilla_local_and_escape_job_text(self):
        js = (APP / "assets/activity.js").read_text(encoding="utf-8")
        for item in ("window.__TAURI_INTERNALS__", "invoke('activity_list')",
                     "invoke('activity_detail', { id })", "textContent", "createElement",
                     "replaceChildren", "stateLabels", "command", "output",
                     "invoke('core_status')", "invoke('core_stop')", "coreStateLabels",
                     "not reported by Core yet", "showPage", "dataset.page",
                     "dataset.panel", "classList.toggle", "aria-current",
                     "status-core", "connections-core", "profile-path",
                     "status-start-note", "status-action-result", "stopCore",
                     "refreshStatus", "renderStatus", "admissionText",
                     "refreshActivity", "refreshActive",
                     "invoke('tools_state')", "invoke('connections_state')",
                     "invoke('settings_summary')", "renderTools",
                     "renderToolsUnavailable", "renderConnections",
                     "renderConnectionsUnavailable", "renderSettings",
                     "renderSettingsUnavailable", "refreshTools",
                     "refreshConnections", "refreshSettings", "tools-live-state",
                     "tools-surfaces", "tools-error", "connections-channels-state",
                     "connections-channels-message", "connections-error",
                     "channel-chatgpt-core-state", "profile-settings",
                     "profile-settings-body", "profile-error", "core_version",
                     "server_name", "capabilities", "approved_roots",
                     "desktop_backend", "max_concurrent_jobs", "exec_max_sessions",
                     "exec_output_limit", "log_limit_bytes", "surfaceLabels",
                     "channelNotes", "channelStateLabels", "grantNames"):
            self.assertIn(item, js)
        for item in ("innerHTML", "outerHTML", "insertAdjacentHTML", "eval(", "new Function",
                     "fetch(", "XMLHttpRequest", "WebSocket", "EventSource", "document.write",
                     "http://", "https://", "localStorage", "sessionStorage", "onclick="):
            self.assertNotIn(item, js)
        css = (APP / "assets/activity.css").read_text(encoding="utf-8")
        for item in (".activity-page", ".job-row", ".detail-pre", ".state-running",
                     ".info-page", ".info-state", ".info-grid", ".info-field",
                     ".info-note", ".info-actions", ".code-list", ".channel-row",
                     ".surface-list", ".surface-block", ".surface-head",
                     ".tool-list", ".tool-row",
                     '.info-state[data-state="reported"]',
                     '.info-state[data-state="listening"]',
                     '.info-state[data-state="stopped"]',
                     '.info-state[data-state="not_configured"]',
                     '.info-state[data-state="live"]',
                     '.info-state[data-state="disabled"]'):
            self.assertIn(item, css)
        self.assertIsNone(re.search(r"(?i)@import|url\s*\(", css))
        self.assertNotIn("http://", css)
        self.assertNotIn("https://", css)

    def test_cargo_target_and_lock_pin_the_reviewed_tauri_versions(self):
        manifest = tomllib.loads((APP / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(manifest["package"]["name"], "comgu-v5-desktop")
        self.assertEqual(manifest["dependencies"]["tauri"]["version"], "=2.13.1")
        self.assertEqual(manifest["build-dependencies"]["tauri-build"]["version"], "=2.8.1")
        self.assertIn(manifest["dependencies"]["serde"]["version"], ("=1.0.228", "=1.0.230"))
        self.assertEqual(manifest["dependencies"]["serde_json"], "=1.0.157")
        self.assertEqual(
            manifest["target"]["cfg(target_os = \"windows\")"]["dependencies"]
            ["comgu-windows-owner-fs"]["path"],
            "../../native/crates/comgu-windows-owner-fs",
        )
        self.assertEqual(
            manifest["dependencies"]["comgu-updater"]["path"],
            "../../native/crates/comgu-updater",
        )
        self.assertEqual(
            manifest["target"]["cfg(target_os = \"windows\")"]["dependencies"]
            ["windows-sys"]["version"],
            "=0.61.2",
        )
        self.assertEqual(
            manifest["target"]["cfg(target_os = \"windows\")"]["dependencies"]
            ["getrandom"],
            "=0.3.4",
        )
        lock = tomllib.loads((APP / "Cargo.lock").read_text(encoding="utf-8"))
        own = {p["name"]: p for p in lock["package"] if "source" not in p}
        self.assertTrue({"comgu-v5-desktop", "comgu-windows-owner-fs"} <= set(own))
        self.assertTrue(set(own) <= {
            "comgu-v5-desktop", "comgu-windows-owner-fs",
            "comgu-core-runtime", "comgu-local-control", "comgu-profile", "comgu-updater",
            "comgu-cua-adapter", "comgu-cua-driver-lifecycle",
            "comgu-activity", "comgu-confinement", "comgu-core-backend",
            "comgu-core-mcp-admission", "comgu-core-mcp-envelope", "comgu-exec",
            "comgu-files", "comgu-gemini-gateway", "comgu-image", "comgu-jobs",
            "comgu-mcp-discovery-cache", "comgu-mcp-server", "comgu-patch",
            "comgu-terminal", "comgu-tunnel",
        })
        deps = own["comgu-v5-desktop"]["dependencies"]
        self.assertTrue({
            "base64 0.23.1", "comgu-windows-owner-fs", "getrandom 0.3.4", "serde",
            "serde_json", "tauri", "tauri-build", "windows-sys 0.61.2",
        } <= set(deps))
        self.assertTrue(set(deps) <= {
            "base64 0.23.1", "comgu-windows-owner-fs", "getrandom 0.3.4", "serde",
            "serde_json", "tauri", "tauri-build", "windows-sys 0.61.2",
            "comgu-core-runtime", "comgu-local-control", "comgu-profile", "comgu-updater",
        })
        self.assertEqual(own["comgu-updater"]["dependencies"], [
            "rustls", "serde", "serde_json", "sha2", "ureq",
        ])
        versions = {p["name"]: p["version"] for p in lock["package"]}
        self.assertEqual(versions["tauri"], "2.13.1")
        self.assertEqual(versions["tauri-build"], "2.8.1")
        self.assertIn(versions["serde"], ("1.0.228", "1.0.230"))
        self.assertEqual(
            manifest["dependencies"]["serde"]["version"], "=" + versions["serde"],
        )
        self.assertEqual(versions["serde_json"], "1.0.157")
        self.assertIn(
            "0.61.2",
            [p["version"] for p in lock["package"] if p["name"] == "windows-sys"],
        )

    def test_updater_verifies_checksums_and_installs_only_on_explicit_command(self):
        rust = (APP / "src/updater.rs").read_text(encoding="utf-8")
        for item in (
            "comgu_updater::", "UpdateState", "UpdateStatus", "UreqTransport",
            "RELEASES_URL", "MAX_RELEASE_BYTES", "Platform::current", "select_release",
            "download_and_verify", "install_command", "interpret_exit", "spawn_failure",
            "UpdateError::NotAvailable", "UpdateStatus::installed", "UpdateStatus::error",
            "spawn_blocking", "update_status", "update_check", "update_install",
            "tauri::command", "std::process::Command",
        ):
            self.assertIn(item, rust)
        for item in ("unsafe", "reqwest", "tokio", "std::net", "http://", "ensure_token"):
            self.assertNotIn(item, rust)
        check = rust[rust.index("fn check(&self)"):rust.index("fn install(&self)")]
        for item in ("download_and_verify", "install_command", "Command::new", "remove_file"):
            self.assertNotIn(item, check)
        install = rust[rust.index("fn install(&self)"):rust.index("fn staging_root")]
        for item in ("download_and_verify", "install_command", "Command::new"):
            self.assertIn(item, install)
        commands = rust[rust.index("pub async fn update_install"):rust.index("#[cfg(test)]")]
        self.assertIn("state.install()", commands)
        crate = (CHECKOUT / "native/crates/comgu-updater/src/lib.rs").read_text(encoding="utf-8")
        for item in (
            "https://api.github.com/repos/Tanaboonnnnn/Com-gu/releases?per_page=100",
            "https://github.com/Tanaboonnnnn/Com-gu/releases/download/",
            "SHA256SUMS.txt", "ComGu5.msi", "comgu5_{version}_amd64.deb",
            "msiexec.exe", "/qn", "/norestart", "pkexec", "dpkg", "-i",
            "ChecksumMismatch", "https_only(true)", "max_redirects(5)",
        ):
            self.assertIn(item, crate)
        for item in ("unsafe", "http://", "reqwest", "tokio", "std::net"):
            self.assertNotIn(item, crate)

    def test_shared_wire_and_windows_client_sources_are_present(self):
        wire = CHECKOUT / "native/crates/comgu-local-control/src/activity.rs"
        client = CHECKOUT / "native/crates/comgu-local-control/src/windows_client.rs"
        wire_text = wire.read_text(encoding="utf-8")
        for item in ("pub fn decode_list_reply", "pub fn decode_detail_reply",
                     "pub const ACTIVITY_REPLY_LIMIT", "pub fn valid_job_id"):
            self.assertIn(item, wire_text)
        client_text = client.read_text(encoding="utf-8")
        for item in ("pub fn admit_profile", "pub fn read_token", "pub fn pipe_name",
                     "FILE_ATTRIBUTE_REPARSE_POINT", "fnv1a_128"):
            self.assertIn(item, client_text)
        reply = CHECKOUT / "native/crates/comgu-local-control/src/status_client/reply.rs"
        reply_text = reply.read_text(encoding="utf-8")
        for item in ("pub fn decode_status_reply", "pub fn decode_status_report"):
            self.assertIn(item, reply_text)
        state = CHECKOUT / "native/crates/comgu-local-control/src/state.rs"
        state_text = state.read_text(encoding="utf-8")
        for item in ("pub fn decode_tools_state_reply",
                     "pub fn decode_connections_state_reply",
                     "pub fn decode_settings_summary_reply",
                     "pub const STATE_REPLY_LIMIT", "pub const SURFACES",
                     "pub const CHANNELS", "pub const CHANNEL_STATES"):
            self.assertIn(item, state_text)
        origin = CHECKOUT / "apps/desktop-windows-home/src/origin.rs"
        self.assertIn("pub fn is_packaged_document", origin.read_text(encoding="utf-8"))

    def test_core_host_wires_the_cua_desktop_backend_when_the_sibling_driver_exists(self):
        host = (APP / "src/core_host.rs").read_text(encoding="utf-8")
        for item in (
            ".with_capabilities(comgu_core_runtime::desktop_capabilities())",
            "if let Some(backend) = comgu_core_runtime::cua_desktop_backend()",
            "config = config.with_desktop_backend(backend);",
            "CoreRuntime::start_shared(config, lease)",
        ):
            self.assertIn(item, host)


if __name__ == "__main__":
    unittest.main()
