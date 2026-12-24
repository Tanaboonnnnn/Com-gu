"""Static and inert checks. Never builds or launches Tauri/WebKit."""
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
import sys

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP))
import stage


class PassiveHome(HTMLParser):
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
    def test_locked_inputs_stage_only_the_exact_portable_source(self):
        staged = stage.collect(APP)
        self.assertEqual(set(staged), {
            "Cargo.toml", "Cargo.lock", "build.rs", "tauri.conf.json", "src/main.rs",
            "src/origin.rs", "assets/index.html", "assets/styles.css",
            "assets/comgu-logo.jpg", "icons/icon.png",
        })
        lock = tomllib.loads(staged["Cargo.lock"].decode())
        own = [p for p in lock["package"] if "source" not in p]
        self.assertEqual(own, [{
            "name": "comgu-linux-home-link-dev", "version": "0.1.0",
            "dependencies": ["tauri", "tauri-build"],
        }])
        self.assertEqual({p["name"]: p["version"] for p in lock["package"]
                          if p["name"] in {"tauri", "tauri-build", "tauri-runtime-wry", "wry"}},
                         {"tauri": "2.13.1", "tauri-build": "2.8.1",
                          "tauri-runtime-wry": "2.14.0", "wry": "0.58.2"})
        self.assertEqual(hashlib.sha256(staged["assets/comgu-logo.jpg"]).hexdigest(),
                         "f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5")

    def test_pinned_read_rejects_changed_and_aliased_inert_input(self):
        with tempfile.TemporaryDirectory() as scratch:
            p = Path(scratch)
            expected = hashlib.sha256(b"same").hexdigest()
            text = p / "fixed"
            text.write_bytes(b"same")
            self.assertEqual(stage.read_pinned(text, expected, 4), b"same")
            text.write_bytes(b"else")
            with self.assertRaises(ValueError):
                stage.read_pinned(text, expected, 4)
            text.write_bytes(b"longer")
            with self.assertRaises(ValueError):
                stage.read_pinned(text, expected, 4)
            alias = p / "alias"
            alias.symlink_to(text)
            with self.assertRaises((ValueError, OSError)):
                stage.read_pinned(alias, expected, 4)

    def test_native_entry_is_inert_and_the_link_anchor_has_no_event_loop(self):
        rust = (APP / "src/main.rs").read_text()
        expected_main = (
            "fn main() -> ExitCode {\n"
            "    let _ = std::hint::black_box(configure_home as PreviewLink);\n"
            "    ExitCode::from(78)\n}\n"
        )
        self.assertEqual(rust[rust.index("fn main() -> ExitCode"):], expected_main)
        self.assertEqual(rust.count("configure_home("), 1)  # definition, not a call
        self.assertEqual(rust.count("tauri::generate_context!()"), 1)
        self.assertEqual(rust.count("WebviewWindowBuilder::new"), 1)
        for item in (".run(", ".invoke_handler(", ".plugin(", "tauri::command", "Command::new",
                     "std::env", "data_directory(", "WebviewUrl::External", "std::fs",
                     "std::net", "use_https_scheme(", "user_data_directory"):
            self.assertNotIn(item, rust)
        for item in (".disable_javascript()", ".incognito(true)", ".devtools(false)",
                     "NewWindowResponse::Deny", "PermissionResponse::Deny",
                     ".on_download(|_, _| false)", ".on_navigation("):
            self.assertIn(item, rust)

    def test_packaged_home_is_passive_with_only_its_two_local_resources(self):
        s = stage.collect(APP)
        html = s["assets/index.html"].decode()
        home = PassiveHome()
        home.feed(html)
        self.assertCountEqual(home.resources, ["styles.css", "comgu-logo.jpg"])
        self.assertIn("Native Linux Home", html)
        self.assertIn("No app launches from this build.", html)
        self.assertIsNone(re.search(r"(?i)@import|url\s*\(", s["assets/styles.css"].decode()))
        for bad in ("<script></script>", '<a href="https://example.invalid">x</a>',
                    '<img src="./other" alt="" />', '<div onclick="f()"></div>'):
            with self.assertRaises(ValueError):
                PassiveHome().feed(bad)

    def test_tauri_build_authority_stays_off(self):
        c = json.loads((APP / "tauri.conf.json").read_bytes())
        self.assertEqual(set(c), {"productName", "version", "identifier", "build", "app", "bundle"})
        self.assertEqual(c["build"], {"frontendDist": "assets"})
        self.assertNotEqual(c["identifier"], "dev.comgu.native.home")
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
        self.assertIn('var_os("TAURI_CONFIG").is_none()', (APP / "build.rs").read_text())

if __name__ == "__main__":
    unittest.main()
