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


class PassivePage(HTMLParser):
    def __init__(self):
        super().__init__()
        self.resources = []

    def handle_starttag(self, tag, attrs):
        allowed = {
            "html": {"lang"}, "head": set(), "meta": {"name", "content", "charset"},
            "title": set(), "link": {"rel", "href"}, "body": set(),
            "div": {"class"}, "header": set(), "span": {"class"},
            "img": {"src", "alt"}, "h1": {"class"}, "h2": {"id"},
            "main": set(), "section": {"class", "aria-labelledby"}, "p": {"class"},
        }
        if tag not in allowed or any(name not in allowed[tag] for name, _ in attrs):
            raise ValueError("unexpected element or attribute")
        attr = dict(attrs)
        if len(attr) != len(attrs):
            raise ValueError("duplicate attribute")
        if tag == "link":
            if attr != {"rel": "stylesheet", "href": "./styles.css"}:
                raise ValueError("unexpected stylesheet")
            self.resources.append("styles.css")
        if tag == "img":
            if attr != {"src": "./comgu-logo.jpg", "alt": ""}:
                raise ValueError("unexpected image")
            self.resources.append("comgu-logo.jpg")

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)


class SourceChecks(unittest.TestCase):
    def test_main_admits_v5_location_before_tauri_and_passes_data_directory(self):
        rust = (APP / "src/main.rs").read_text()
        self.assertLess(rust.index("admit_from_env()"), rust.index("tauri::Builder::default()"))
        self.assertIn("ExitCode::from(78)", rust)
        self.assertIn(".data_directory(data_directory.clone())", rust)
        self.assertIn(
            '#[path = "../../../native/crates/comgu-local-control/src/status_client/reply.rs"]',
            rust,
        )
        self.assertIn('#[path = "../../desktop-linux-home/src/origin.rs"]', rust)
        for item in (".disable_javascript()", ".devtools(false)", "NewWindowResponse::Deny",
                     "PermissionResponse::Deny", ".on_download(|_, _| false)",
                     ".on_navigation(", ".run(tauri::generate_context!())"):
            self.assertIn(item, rust)
        for item in (".incognito(true)", ".invoke_handler(", ".plugin(", "tauri::command",
                     "Command::new", "std::net", "WebviewUrl::External", "use_https_scheme(",
                     "additional_browser_args", "user_data_directory", "std::fs"):
            self.assertNotIn(item, rust)

    def test_status_client_is_bounded_same_owner_and_uses_only_the_fixed_decoder(self):
        rust = (APP / "src/status.rs").read_text()
        for item in ("COMGU_V5_STATUS_SOCKET", "COMGU_V5_STATUS_TOKEN",
                     "socket_peer_uid(&stream)", "effective_uid()", "decode_status_reply",
                     "STATUS_REPLY_LIMIT", "set_read_timeout", "set_write_timeout",
                     "symlink_metadata", "is_socket()", "0o600", "UnixStream::connect"):
            self.assertIn(item, rust)
        for item in ("TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
                     "std::process", "unsafe", "reqwest", "http://", "https://"):
            self.assertNotIn(item, rust)

    def test_tauri_config_keeps_build_authority_off(self):
        c = json.loads((APP / "tauri.conf.json").read_bytes())
        self.assertEqual(set(c), {"productName", "version", "identifier", "build", "app", "bundle"})
        self.assertEqual(c["identifier"], "com.comgu.v5.desktop")
        self.assertEqual(c["build"], {"frontendDist": [
            "assets/index.html",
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
        self.assertEqual(set(a["security"]["csp"].split("; ")), {
            "default-src 'none'", "connect-src 'none'", "script-src 'none'", "object-src 'none'",
            "base-uri 'none'", "form-action 'none'", "frame-ancestors 'none'",
            "style-src tauri://localhost", "img-src tauri://localhost",
        })
        self.assertEqual(c["bundle"], {
            "active": False, "resources": [], "externalBin": [], "icon": ["icons/icon.png"],
        })
        icon = APP / "icons/icon.png"
        self.assertEqual(
            hashlib.sha256(icon.read_bytes()).hexdigest(),
            "f328fce9c5ecaba573a92fd841301ffebaf061656e63c487db7b24c79ed7d6f3",
        )
        build = (APP / "build.rs").read_text()
        self.assertIn('var_os("TAURI_CONFIG").is_none()', build)
        self.assertIn('"x86_64-unknown-linux-gnu"', build)

    def test_packaged_page_is_passive_with_only_two_local_resources(self):
        html = (APP / "assets/index.html").read_text()
        page = PassivePage()
        page.feed(html)
        self.assertCountEqual(page.resources, ["styles.css", "comgu-logo.jpg"])
        self.assertIn("Version 5", html)
        self.assertIn("no live connection to Core", html)
        self.assertNotIn("<script", html.lower())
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
        self.assertIsNone(re.search(r"(?i)@import|url\s*\(", css.read_text()))
        for bad in ("<script></script>", '<a href="https://example.invalid">x</a>',
                    '<img src="./other" alt="" />', '<div onclick="f()"></div>'):
            with self.assertRaises(ValueError):
                PassivePage().feed(bad)

    def test_cargo_target_and_lock_pin_the_reviewed_tauri_versions(self):
        manifest = tomllib.loads((APP / "Cargo.toml").read_text())
        self.assertEqual(manifest["package"]["name"], "comgu-v5-desktop")
        self.assertEqual(manifest["bin"], [{"name": "comgu5-desktop", "path": "src/main.rs"}])
        self.assertEqual(manifest["dependencies"]["tauri"]["version"], "=2.13.1")
        self.assertEqual(manifest["build-dependencies"]["tauri-build"]["version"], "=2.8.1")
        self.assertEqual(
            manifest["dependencies"]["comgu-linux-location"]["path"],
            "../../native/crates/comgu-linux-location",
        )
        lock = tomllib.loads((APP / "Cargo.lock").read_text())
        own = {p["name"]: p for p in lock["package"] if "source" not in p}
        self.assertEqual(set(own), {"comgu-v5-desktop", "comgu-linux-location"})
        self.assertEqual(
            own["comgu-v5-desktop"]["dependencies"],
            ["comgu-linux-location", "tauri", "tauri-build"],
        )
        self.assertEqual(own["comgu-linux-location"]["dependencies"], ["rustix"])
        versions = {p["name"]: p["version"] for p in lock["package"]}
        self.assertEqual(versions["tauri"], "2.13.1")
        self.assertEqual(versions["tauri-build"], "2.8.1")
        self.assertEqual(versions["tauri-runtime-wry"], "2.14.0")
        self.assertEqual(versions["wry"], "0.58.2")
        self.assertEqual(versions["rustix"], "1.1.6")

    def test_shared_origin_and_reply_sources_are_present(self):
        origin = CHECKOUT / "apps/desktop-linux-home/src/origin.rs"
        reply = CHECKOUT / "native/crates/comgu-local-control/src/status_client/reply.rs"
        self.assertIn("pub(super) fn is_packaged_document", origin.read_text())
        self.assertIn("pub fn decode_status_reply", reply.read_text())


if __name__ == "__main__":
    unittest.main()
