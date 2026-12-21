"""Static source/config checks only. Never initializes Tauri, Cargo dependencies, or widgets."""
import json
import pathlib
import tomllib
from html.parser import HTMLParser

ROOT = pathlib.Path(__file__).resolve().parents[1]

class Fixture(HTMLParser):
    # Only passive HTML, exactly a charset and lang attribute.
    tags = {"html": [("lang", "en")], "meta": [("charset", "utf-8")],
            "head": [], "title": [], "body": [], "h1": [], "p": []}

    def handle_starttag(self, tag, attrs):
        assert self.tags.get(tag) == attrs, (tag, attrs)

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)

cfg = json.loads((ROOT / "tauri.conf.json").read_text())
cargo = tomllib.loads((ROOT / "Cargo.toml").read_text())
assert cargo['package']['publish'] is False
assert cargo["dependencies"] == {"tauri": {"version": "=2.13.1", "default-features": False,
                                        "features": ["wry", "custom-protocol", "x11"]}}
assert cargo["build-dependencies"] == {"tauri-build": {"version": "=2.8.1", "default-features": False,
                                                       "features": ["config-json"]}}
assert cfg["build"] == {"frontendDist": "assets"}
assert not cfg.get("plugins") and not (ROOT / "capabilities").exists()
assert set(cfg["app"]) == {"withGlobalTauri", "windows", "security"}
assert cfg["app"]["withGlobalTauri"] is False and cfg["app"]["windows"] == []
sec = cfg["app"]["security"]
assert set(sec) == {"capabilities", "assetProtocol", "csp"}
assert sec["capabilities"] == [] and sec["assetProtocol"] == {"enable": False, "scope": []}
assert set(sec["csp"].split("; ")) == {
    "default-src 'none'", "connect-src 'none'", "script-src 'none'", "object-src 'none'",
    "base-uri 'none'", "form-action 'none'", "frame-ancestors 'none'",
}
assert cfg["bundle"] == {"active": False, "resources": [], "externalBin": [], "icon": ["icons/icon.png"]}
assert [x.name for x in (ROOT / "assets").iterdir()] == ["index.html"]
markup = (ROOT / "assets/index.html").read_text()
fixture = Fixture()
fixture.feed(markup)
fixture.close()
assert '<title>ComGu Tauri Shell Proof - Synthetic Asset</title>' in markup
icon = (ROOT / "icons/icon.png").read_bytes()
assert icon[:8] == bytes.fromhex("89504e470d0a1a0a") and len(icon) < 2048
code = (ROOT / "src/main.rs").read_text()
for bad in ("invoke_handler(", "#[tauri::command]", ".plugin(", "http://", "https://", "Command::new("):
    assert bad not in code
assert code.count("WebviewWindowBuilder::new") == 1
assert '.on_navigation(local_asset)' in code and 'url.scheme() == "tauri"' in code
assert 'NewWindowResponse::Deny' in code and 'PermissionResponse::Deny' in code and '.on_download(|_, _| false)' in code
print(f"PASS static source/config only: {len(markup.encode())} HTML bytes, {len(icon)} icon bytes; no product wiring")
