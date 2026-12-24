"""Static checks for the real Linux Desktop target. Never builds or launches Tauri/WebKit."""
import hashlib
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
    def test_main_admits_v5_location_before_tauri_and_passes_data_directory(self):
        rust = (APP / "src/main.rs").read_text(encoding="utf-8")
        admit = "admit_from_env()" if "admit_from_env()" in rust else "admit_data_home()"
        self.assertIn(admit, rust)
        self.assertLess(rust.index(admit), rust.index("tauri::Builder::default()"))
        self.assertIn("ExitCode::from(78)", rust)
        self.assertIn(".data_directory(data_directory.clone())", rust)
        self.assertIn(
            '#[path = "../../../native/crates/comgu-local-control/src/status_client/reply.rs"]',
            rust,
        )
        self.assertIn('#[path = "../../desktop-linux-home/src/origin.rs"]', rust)
        self.assertIn("activity::parse_profile_arg", rust)
        self.assertIn("activity::admit_profile", rust)
        self.assertTrue(
            ".manage(activity::ActivityState::new(profile))" in rust
            or ".manage(activity::ActivityState::new(Some(profile)))" in rust
        )
        self.assertIn(".invoke_handler(tauri::generate_handler![", rust)
        self.assertIn("activity::activity_list", rust)
        self.assertIn("activity::activity_detail", rust)
        self.assertIn("activity::core_status", rust)
        self.assertIn("activity::core_stop", rust)
        self.assertIn("activity::tools_state", rust)
        self.assertIn("activity::connections_state", rust)
        self.assertIn("activity::settings_summary", rust)
        for item in (
            "mod updater;", ".manage(updater::UpdateState::default())",
            "updater::update_status", "updater::update_check", "updater::update_install",
        ):
            self.assertIn(item, rust)
        for item in (".devtools(false)", "NewWindowResponse::Deny",
                     "PermissionResponse::Deny", ".on_download(|_, _| false)",
                     ".on_navigation(", ".run(tauri::generate_context!())"):
            self.assertIn(item, rust)
        for item in (".disable_javascript()", ".incognito(true)", ".plugin(", "tauri::command",
                     "Command::new", "std::net", "WebviewUrl::External", "use_https_scheme(",
                     "additional_browser_args", "user_data_directory", "std::fs"):
            self.assertNotIn(item, rust)

    def test_status_client_is_bounded_same_owner_and_uses_only_the_fixed_decoder(self):
        rust = (APP / "src/status.rs").read_text(encoding="utf-8")
        for item in ("COMGU_V5_STATUS_SOCKET", "COMGU_V5_STATUS_TOKEN",
                     "socket_peer_uid(&stream)", "effective_uid()", "decode_status_reply",
                     "STATUS_REPLY_LIMIT", "set_read_timeout", "set_write_timeout",
                     "symlink_metadata", "is_socket()", "0o600", "UnixStream::connect"):
            self.assertIn(item, rust)
        for item in ("TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
                     "std::process", "unsafe", "reqwest", "http://", "https://"):
            self.assertNotIn(item, rust)

    def test_activity_client_is_bounded_same_owner_and_read_only(self):
        rust = (APP / "src/activity.rs").read_text(encoding="utf-8")
        for item in (
            '#[path = "../../../native/crates/comgu-local-control/src/activity.rs"]',
            '#[path = "../../../native/crates/comgu-local-control/src/state.rs"]',
            "comgu_linux_location::admit_profile", "effective_uid()", "socket_peer_uid(&stream)",
            "UnixStream::connect", "symlink_metadata", "is_socket()", "0o600", "nlink() != 1",
            "OFlags::NOFOLLOW", "decode_list_reply", "decode_detail_reply",
            "ACTIVITY_REPLY_LIMIT", "spawn_blocking", "activity_list", "activity_detail",
            "parse_profile_arg", "valid_job_id", "set_read_timeout", "set_write_timeout",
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
        for item in ("TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
                     "unsafe", "reqwest", "http://", "https://", "ensure_token"):
            self.assertNotIn(item, rust)

    def test_tauri_config_keeps_build_authority_off_and_strict_csp(self):
        c = json.loads((APP / "tauri.conf.json").read_text(encoding="utf-8"))
        self.assertEqual(set(c), {"productName", "version", "identifier", "build", "app", "bundle"})
        self.assertEqual(c["identifier"], "com.comgu.v5.desktop")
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
        for bad in ("'unsafe-inline'", "'unsafe-eval'", "*", "https://", "http://"):
            if bad == "http://":
                self.assertEqual(csp.count("http://"), 1)
                self.assertIn("http://ipc.localhost", csp)
            else:
                self.assertNotIn(bad, csp)
        self.assertEqual(c["bundle"], {
            "active": False, "resources": [], "externalBin": [], "icon": ["icons/icon.png"],
        })
        icon = APP / "icons/icon.png"
        self.assertEqual(
            hashlib.sha256(icon.read_bytes()).hexdigest(),
            "f328fce9c5ecaba573a92fd841301ffebaf061656e63c487db7b24c79ed7d6f3",
        )
        build = (APP / "build.rs").read_text(encoding="utf-8")
        self.assertIn('var_os("TAURI_CONFIG").is_none()', build)
        self.assertIn('"x86_64-unknown-linux-gnu"', build)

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
        css = CHECKOUT / "apps/desktop-windows-home/assets/styles.css"
        logo = CHECKOUT / "artwork/comgu-logo.jpg"
        self.assertEqual(
            hashlib.sha256(css.read_bytes()).hexdigest(),
            "4dd2a35912b03e4f0e08613008910989a28b632d02fb523ab5699671f6532c4d",
        )
        self.assertEqual(
            hashlib.sha256(logo.read_bytes()).hexdigest(),
            "f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5",
        )
        self.assertIsNone(re.search(r"(?i)@import|url\s*\(", css.read_text(encoding="utf-8")))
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
        self.assertEqual(manifest["bin"], [{"name": "comgu5-desktop", "path": "src/main.rs"}])
        self.assertEqual(manifest["dependencies"]["tauri"]["version"], "=2.13.1")
        self.assertEqual(manifest["build-dependencies"]["tauri-build"]["version"], "=2.8.1")
        self.assertEqual(
            manifest["dependencies"]["comgu-linux-location"]["path"],
            "../../native/crates/comgu-linux-location",
        )
        self.assertEqual(
            manifest["dependencies"]["comgu-updater"]["path"],
            "../../native/crates/comgu-updater",
        )
        self.assertEqual(manifest["dependencies"]["rustix"]["version"], "=1.1.6")
        self.assertIn(manifest["dependencies"]["serde"]["version"], ("=1.0.228", "=1.0.230"))
        self.assertEqual(manifest["dependencies"]["serde_json"], "=1.0.157")
        lock = tomllib.loads((APP / "Cargo.lock").read_text(encoding="utf-8"))
        own = {p["name"]: p for p in lock["package"] if "source" not in p}
        self.assertTrue({"comgu-v5-desktop", "comgu-linux-location"} <= set(own))
        self.assertTrue(set(own) <= {
            "comgu-v5-desktop", "comgu-linux-location",
            "comgu-core-runtime", "comgu-profile", "comgu-updater",
            "comgu-cua-adapter", "comgu-cua-driver-lifecycle",
            "comgu-activity", "comgu-confinement", "comgu-core-backend",
            "comgu-core-mcp-admission", "comgu-core-mcp-envelope", "comgu-exec",
            "comgu-files", "comgu-gemini-gateway", "comgu-image", "comgu-jobs",
            "comgu-local-control", "comgu-mcp-discovery-cache", "comgu-mcp-server",
            "comgu-patch", "comgu-terminal", "comgu-tunnel", "comgu-windows-owner-fs",
        })
        deps = own["comgu-v5-desktop"]["dependencies"]
        self.assertTrue({
            "comgu-linux-location", "rustix", "serde", "serde_json", "tauri", "tauri-build",
        } <= set(deps))
        self.assertTrue(set(deps) <= {
            "comgu-linux-location", "rustix", "serde", "serde_json", "tauri", "tauri-build",
            "comgu-core-runtime", "comgu-profile", "comgu-updater",
        })
        self.assertEqual(own["comgu-updater"]["dependencies"], [
            "rustls", "serde", "serde_json", "sha2", "ureq",
        ])
        self.assertEqual(own["comgu-linux-location"]["dependencies"], ["rustix"])
        versions = {p["name"]: p["version"] for p in lock["package"]}
        self.assertEqual(versions["tauri"], "2.13.1")
        self.assertEqual(versions["tauri-build"], "2.8.1")
        self.assertEqual(versions["tauri-runtime-wry"], "2.14.0")
        self.assertEqual(versions["wry"], "0.58.2")
        self.assertEqual(versions["rustix"], "1.1.6")
        self.assertIn(versions["serde"], ("1.0.228", "1.0.230"))
        self.assertEqual(
            manifest["dependencies"]["serde"]["version"], "=" + versions["serde"],
        )
        self.assertEqual(versions["serde_json"], "1.0.157")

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

    def test_shared_origin_and_reply_sources_are_present(self):
        origin = CHECKOUT / "apps/desktop-linux-home/src/origin.rs"
        reply = CHECKOUT / "native/crates/comgu-local-control/src/status_client/reply.rs"
        wire = CHECKOUT / "native/crates/comgu-local-control/src/activity.rs"
        state = CHECKOUT / "native/crates/comgu-local-control/src/state.rs"
        self.assertIn("pub(super) fn is_packaged_document", origin.read_text(encoding="utf-8"))
        reply_text = reply.read_text(encoding="utf-8")
        for item in ("pub fn decode_status_reply", "pub fn decode_status_report"):
            self.assertIn(item, reply_text)
        wire_text = wire.read_text(encoding="utf-8")
        for item in ("pub fn decode_list_reply", "pub fn decode_detail_reply",
                     "pub const ACTIVITY_REPLY_LIMIT", "pub fn valid_job_id"):
            self.assertIn(item, wire_text)
        state_text = state.read_text(encoding="utf-8")
        for item in ("pub fn decode_tools_state_reply",
                     "pub fn decode_connections_state_reply",
                     "pub fn decode_settings_summary_reply",
                     "pub const STATE_REPLY_LIMIT", "pub const SURFACES",
                     "pub const CHANNELS", "pub const CHANNEL_STATES"):
            self.assertIn(item, state_text)

    def test_core_host_wires_the_cua_desktop_backend_when_the_sibling_driver_exists(self):
        host = (APP / "src/core_host.rs").read_text(encoding="utf-8")
        for item in (
            ".with_capabilities(comgu_core_runtime::desktop_capabilities())",
            "if let Some(backend) = comgu_core_runtime::cua_desktop_backend()",
            "config = config.with_desktop_backend(backend);",
            "CoreRuntime::start(config, lease)",
        ):
            self.assertIn(item, host)


if __name__ == "__main__":
    unittest.main()
