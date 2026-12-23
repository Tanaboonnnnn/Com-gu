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
            "aside": {"id", "class", "aria-labelledby"}, "p": {"class"},
            "button": {"id", "class", "type"}, "script": {"src", "defer"},
        }
        if tag not in allowed or any(name not in allowed[tag] for name, _ in attrs):
            raise ValueError("unexpected element or attribute")
        attr = dict(attrs)
        if len(attr) != len(attrs):
            raise ValueError("duplicate attribute")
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
        rust = (APP / "src/main.rs").read_text()
        for item in (
            "activity::parse_profile_arg", "activity::admit_profile",
            ".manage(activity::ActivityState::new(profile))",
            ".invoke_handler(tauri::generate_handler![", "activity::activity_list",
            "activity::activity_detail", "WebviewUrl::App(\"index.html\".into())",
            ".use_https_scheme(true)", ".browser_extensions_enabled(false)",
            ".data_directory(path)", ".incognito(true)", ".devtools(false)",
            ".on_navigation(|url| origin::is_packaged_document(url.as_str()))",
            "NewWindowResponse::Deny", "PermissionResponse::Deny",
            ".on_download(|_, _| false)", ".run(tauri::generate_context!())",
        ):
            self.assertIn(item, rust)
        for item in (
            ".disable_javascript()", "WebviewUrl::External", "std::net", "Command::new",
            ".plugin(", "user_data_directory", "tauri::command", "std::fs",
        ):
            self.assertNotIn(item, rust)

    def test_activity_client_uses_the_shared_wire_codec_and_private_pipe(self):
        rust = (APP / "src/activity.rs").read_text()
        for item in (
            '#[path = "../../../native/crates/comgu-local-control/src/activity.rs"]',
            '#[path = "../../../native/crates/comgu-local-control/src/windows_client.rs"]',
            "windows_client::admit_profile", "windows_client::read_token",
            "windows_client::pipe_name", "OpenOptions", "security_qos_flags",
            "SECURITY_SQOS_PRESENT", "SECURITY_IDENTIFICATION", "decode_list_reply",
            "decode_detail_reply", "ACTIVITY_REPLY_LIMIT", "spawn_blocking",
            "activity_list", "activity_detail", "parse_profile_arg", "valid_job_id",
        ):
            self.assertIn(item, rust)
        for item in (
            "TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
            "std::process", "unsafe", "reqwest", "http://", "https://", "tokio",
            "ensure_token",
        ):
            self.assertNotIn(item, rust)

    def test_tauri_config_keeps_build_authority_off_and_strict_csp(self):
        c = json.loads((APP / "tauri.conf.json").read_bytes())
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
        html = (APP / "assets/index.html").read_text()
        page = ActivityPage()
        page.feed(html)
        self.assertCountEqual(
            page.resources, ["styles.css", "activity.css", "comgu-logo.jpg", "activity.js"],
        )
        self.assertEqual(page.scripts, ["./activity.js"])
        self.assertEqual(page.inline_script_text, "")
        for item in ("Running", "History", "Job detail", "running-list", "history-list",
                     "detail-body", "activity-error", "Select a job"):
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
        js = (APP / "assets/activity.js").read_text()
        for item in ("window.__TAURI_INTERNALS__", "invoke('activity_list')",
                     "invoke('activity_detail', { id })", "textContent", "createElement",
                     "replaceChildren", "stateLabels", "command", "output"):
            self.assertIn(item, js)
        for item in ("innerHTML", "outerHTML", "insertAdjacentHTML", "eval(", "new Function",
                     "fetch(", "XMLHttpRequest", "WebSocket", "EventSource", "document.write",
                     "http://", "https://", "localStorage", "sessionStorage", "onclick="):
            self.assertNotIn(item, js)
        css = (APP / "assets/activity.css").read_text()
        for item in (".activity-page", ".job-row", ".detail-pre", ".state-running"):
            self.assertIn(item, css)
        self.assertIsNone(re.search(r"(?i)@import|url\s*\(", css))
        self.assertNotIn("http://", css)
        self.assertNotIn("https://", css)

    def test_cargo_target_and_lock_pin_the_reviewed_tauri_versions(self):
        manifest = tomllib.loads((APP / "Cargo.toml").read_text())
        self.assertEqual(manifest["package"]["name"], "comgu-v5-desktop")
        self.assertEqual(manifest["dependencies"]["tauri"]["version"], "=2.13.1")
        self.assertEqual(manifest["build-dependencies"]["tauri-build"]["version"], "=2.8.1")
        self.assertEqual(manifest["dependencies"]["serde"]["version"], "=1.0.230")
        self.assertEqual(manifest["dependencies"]["serde_json"], "=1.0.157")
        self.assertEqual(
            manifest["target"]["cfg(target_os = \"windows\")"]["dependencies"]
            ["comgu-windows-owner-fs"]["path"],
            "../../native/crates/comgu-windows-owner-fs",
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
        lock = tomllib.loads((APP / "Cargo.lock").read_text())
        own = {p["name"]: p for p in lock["package"] if "source" not in p}
        self.assertEqual(set(own), {"comgu-v5-desktop", "comgu-windows-owner-fs"})
        self.assertEqual(
            own["comgu-v5-desktop"]["dependencies"],
            ["base64 0.23.1", "comgu-windows-owner-fs", "getrandom 0.3.4", "serde",
             "serde_json", "tauri", "tauri-build", "windows-sys 0.61.2"],
        )
        versions = {p["name"]: p["version"] for p in lock["package"]}
        self.assertEqual(versions["tauri"], "2.13.1")
        self.assertEqual(versions["tauri-build"], "2.8.1")
        self.assertEqual(versions["serde"], "1.0.230")
        self.assertEqual(versions["serde_json"], "1.0.157")
        self.assertIn(
            "0.61.2",
            [p["version"] for p in lock["package"] if p["name"] == "windows-sys"],
        )

    def test_shared_wire_and_windows_client_sources_are_present(self):
        wire = CHECKOUT / "native/crates/comgu-local-control/src/activity.rs"
        client = CHECKOUT / "native/crates/comgu-local-control/src/windows_client.rs"
        wire_text = wire.read_text()
        for item in ("pub fn decode_list_reply", "pub fn decode_detail_reply",
                     "pub const ACTIVITY_REPLY_LIMIT", "pub fn valid_job_id"):
            self.assertIn(item, wire_text)
        client_text = client.read_text()
        for item in ("pub fn admit_profile", "pub fn read_token", "pub fn pipe_name",
                     "FILE_ATTRIBUTE_REPARSE_POINT", "fnv1a_128"):
            self.assertIn(item, client_text)
        origin = CHECKOUT / "apps/desktop-windows-home/src/origin.rs"
        self.assertIn("pub fn is_packaged_document", origin.read_text())


if __name__ == "__main__":
    unittest.main()
