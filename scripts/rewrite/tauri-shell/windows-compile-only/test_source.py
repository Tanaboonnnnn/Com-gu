"""Source-only tests: never invokes a package manager, compiler, shell, or browser."""
from hashlib import sha256
from html.parser import HTMLParser
import json
import re
from pathlib import Path
from struct import unpack_from
import unittest

ROOT = Path(__file__).resolve().parent
CRATE = ROOT / 'windows-shell'
ORIGIN = 'https://tauri.localhost'
PINS = {
    'Cargo.toml': '4ef4b6ddfd2ff1e9e96539616d1a1f3c05b717b64fc28ce5c8b061aeee06ecdc',
    'Cargo.lock': '0df8eddb54dda88d6b2e5a63125df7c205309c970d70cd37ef1883d5a3fbfd76',
    'build.rs': '6aeeab41bc35efde4e3c2b644a6248f7fc06d24ae30b75c0d33491cbb0c1fa31',
    'assets/styles.css': 'f55d28320e1dd8fbf040f7896677fc490240cf49a794609d13cb215bb729314a',
    'assets/comgu-logo.jpg': 'f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5',
}

class SafeProjection(HTMLParser):
    tags = set('html head meta title link body div header span img main section h1 h2 p b em'.split())
    attributes = set('lang charset name content rel href class id src alt role aria-label aria-hidden'.split())
    urls = {('link', 'href'): './styles.css', ('img', 'src'): './comgu-logo.jpg'}
    def __init__(self):
        super().__init__()
        self.seen_urls = {}
    def handle_starttag(self, tag, attributes):
        if tag not in self.tags or len({key for key, _ in attributes}) != len(attributes):
            raise ValueError('forbidden element or duplicate attribute')
        for key, value in attributes:
            if key not in self.attributes:
                raise ValueError('forbidden attribute')
            if key in {'href', 'src'}:
                if self.urls.get((tag, key)) != value:
                    raise ValueError('unexpected URL')
                self.seen_urls[(tag, key)] = value
    def handle_startendtag(self, tag, attributes):
        self.handle_starttag(tag, attributes)

class FixtureTest(unittest.TestCase):
    def test_exact_legacy_and_lock_inputs(self):
        for name, pin in PINS.items():
            with self.subTest(name=name):
                self.assertEqual(sha256((CRATE/name).read_bytes()).hexdigest(), pin)

    def test_disconnected_projection_has_only_local_inert_assets(self):
        html = (CRATE/'assets/index.html').read_text()
        parser = SafeProjection()
        parser.feed(html)
        parser.close()
        self.assertEqual(parser.seen_urls, SafeProjection.urls)
        self.assertIn('<title>ComGu Windows Home Preview - No Core</title>', html)
        for content in ('Disconnected', 'Core not running', 'Permissions', 'Folders', 'Health', 'Activity'):
            self.assertIn(content, html)
        self.assertNotRegex((CRATE/'assets/styles.css').read_text(), r'(?i)@import\b|url\s*\(')
        for hostile in ('<script></script>', '<img src="https://example.org/path" />', '<div onclick="x"></div>', '<link rel="stylesheet" href="./styles.css" href="https://example.org">'):
            with self.subTest(hostile=hostile), self.assertRaises(ValueError):
                SafeProjection().feed(hostile)

    def test_no_commands_sideloading_or_installers(self):
        cfg = json.loads((CRATE/'tauri.conf.json').read_text())
        self.assertFalse(cfg['app']['withGlobalTauri'])
        self.assertEqual(cfg['app']['windows'], [])
        sec = cfg['app']['security']
        self.assertEqual(sec['capabilities'], [])
        self.assertEqual(sec['assetProtocol'], {'enable': False, 'scope': []})
        self.assertNotIn('dangerousDisableAssetCspModification', sec)
        csp = {s.split()[0]: s.split()[1:] for s in sec['csp'].split(';') if s.strip()}
        self.assertEqual(csp, {
            **{k: ["'none'"] for k in 'default-src connect-src script-src object-src base-uri form-action frame-ancestors'.split()},
            'style-src': [ORIGIN], 'img-src': [ORIGIN],
        })
        self.assertEqual(cfg['bundle'], {'active': False, 'resources': [], 'externalBin': [], 'icon': ['icons/icon.ico']})
        source = (CRATE/'src/main.rs').read_text()
        self.assertEqual(
            {p.name for p in (CRATE/'src').iterdir()}, {'main.rs','launch_lock.rs'}
        )
        self.assertIn('tauri::generate_context!()', source)
        self.assertIn('black_box(windows_context_for_link_only as ContextFactory)', source)
        self.assertIn('launch_lock::refuse_launch()', source)
        self.assertEqual(source.count('windows_context_for_link_only('), 1)  # Only definition.
        self.assertNotRegex(source, r'WebviewWindowBuilder|data_directory|std::env|env::|\.run\(|\.build\(|\.plugin\(|\.eval\(|invoke_handler|COMGU_WINDOWS_PROOF|--smoke')
        launch = (CRATE/'src/launch_lock.rs').read_text()
        self.assertEqual(launch.count('eprintln!('), 1)
        self.assertIn('COMGU_WINDOWS_HOME_RUNTIME_LOCKED', launch)
        self.assertNotRegex(launch,r'fs::|env::|Path|Command|tauri|Webview')

    def test_ci_profile_basename_is_narrow(self):
        guard = (ROOT/'check-image-inputs.ps1').read_text()
        prefix = re.search(r"USERPROFILE -cnotmatch '([^']+)'", guard).group(1)
        device = re.search(r"profileName -match '([^']+)'", guard).group(1)
        self.assertEqual(prefix, r'\AC:\\Users\\[A-Za-z][A-Za-z0-9_-]{0,63}\z')
        self.assertEqual(device, r'\A(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])\z')
        translated = lambda p: p.replace(r'\z', r'\Z')
        accept = lambda p: re.fullmatch(translated(prefix), p) and not re.fullmatch(translated(device), p.rsplit('\\', 1)[-1], re.I)
        for candidate in (r'C:\Users\runneradmin', r'C:\Users\agent-01'):
            self.assertTrue(accept(candidate), candidate)
        for candidate in (r'C:\Users\.',r'C:\Users\..',r'C:\Users\runner.',r'C:\Users\Nul',r'C:\Users\Com1',r'C:\Users\LPT9',r'C:\Users\CON.txt',r'C:\Users\runner:alt',r'\\server\Users\runner', 'C:\\Users\\runner\n'):
            self.assertFalse(accept(candidate), candidate)

    def test_native_windows_resource_shape(self):
        icon = (CRATE/'icons/icon.ico').read_bytes()
        self.assertEqual(unpack_from('<HHH', icon), (0, 1, 1))
        width, height, palette, rsv, planes, bpp, size, offset = unpack_from('<BBBBHHII', icon, 6)
        self.assertEqual((width, height, palette, rsv, planes, bpp, offset), (16, 16, 0, 0, 1, 32, 22))
        self.assertEqual(unpack_from('<IiiHHIIiiII', icon, offset), (40, 16, 32, 1, 32, 0, 0, 0, 0, 0, 0))
        self.assertEqual((size, len(icon)), (40 + 16*16*4 + 16*4, 22 + size))

if __name__ == '__main__':
    unittest.main()
