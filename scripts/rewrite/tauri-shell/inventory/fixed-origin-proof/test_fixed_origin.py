"""Mocked HTTPS only and a local synthetic watchdog child. No real sockets or Cargo."""
import contextlib
import copy
import http.client
from email.message import Message
import hashlib
import io
import json
import os
from pathlib import Path
import ssl
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import fixed_origin as f


def own(name='fixture', body=b'not a tar; verify archive bytes only'):
    return f.Crate(name, '1.0.0', hashlib.sha256(body).hexdigest())


class FakeResponse(io.BytesIO):
    def __init__(self, body=b'abc', status=200, headers=()):
        super().__init__(body)
        self.status = status
        self.headers = Message()
        for key, value in headers:
            self.headers[key] = value


class OfflineVerification(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.scratch = Path(folder.name)

    def assert_clean(self):
        self.assertEqual(list(self.scratch.iterdir()), [])

    def test_synthetic_lock_pin_and_path_grammar(self):
        raw = ('version=4\n[[package]]\nname="comgu-tauri-shell-proof"\nversion="0.1.0"\n'
               '[[package]]\nname="fixture"\nversion="1.0.0"\n'
               f'source="{f.REGISTRY}"\nchecksum="{own().digest}"\n').encode()
        pin = hashlib.sha256(raw).hexdigest()
        self.assertEqual(f.identities(raw, expected_sha=pin, expected_count=1), [own()])
        with self.assertRaisesRegex(f.Failure, 'SHA-256'):
            f.identities(raw + b'\n', expected_sha=pin, expected_count=1)

    def test_exact_reviewed_lock_when_caller_supplies_approved_path(self):
        approved = os.environ.get('COMGU_REVIEW_LOCK')
        if not approved:
            self.skipTest('set COMGU_REVIEW_LOCK to the approved pinned lock to check all official paths')
        raw = f.read_lock(Path(approved))
        ids = f.identities(raw)
        self.assertEqual((len(ids), len({p.path() for p in ids})), (367, 367))
        for p in ids:
            self.assertEqual(p.path(), f'/crates/{p.name}/{p.name}-{p.version}.crate')
            self.assertNotIn('%', p.path())
        with self.assertRaisesRegex(f.Failure, 'SHA-256'):
            f.identities(raw + b'\n')

    def test_unsafe_paths_do_not_construct_connection(self):
        bad = [('bad/name', '1.0.0'), ('..', '1.0.0'), ('bad%2f', '1.0.0'), ('bad?foo', '1.0.0'),
               ('bad@evil', '1.0.0'), ('bad\r\nHost:', '1.0.0'), ('hello', '1.0.0/2'), ('hello', '1.0.0%2f')]
        with patch('fixed_origin.os.environ', {}), patch.object(http.client, 'HTTPSConnection') as tls:
            for name, version in bad:
                with self.subTest(name=name, version=version), self.assertRaisesRegex(f.Failure, 'identity'):
                    with f.official_get(f.Crate(name, version, own().digest), time.monotonic() + 1):
                        self.fail('unexpected connection')
            tls.assert_not_called()

    def test_only_https_constant_host_and_checked_context(self):
        body = b'abc'
        with patch('fixed_origin.os.environ', {}), patch.object(http.client, 'HTTPSConnection') as tls:
            conn = tls.return_value
            conn.getresponse.return_value = FakeResponse(body, headers=[('Content-Length', '3')])
            result = f.verify_all([own(body=body)], self.scratch)
            tls.assert_called_once()
            self.assertEqual(tls.call_args.args, ('static.crates.io', 443))
            ctx = tls.call_args.kwargs['context']
            self.assertIs(ctx.verify_mode, ssl.CERT_REQUIRED)
            self.assertTrue(ctx.check_hostname)
            self.assertEqual(ctx.minimum_version, ssl.TLSVersion.TLSv1_2)
            conn.set_tunnel.assert_not_called()
            conn.request.assert_called_once_with('GET', '/crates/fixture/fixture-1.0.0.crate',
                                                headers={'Accept-Encoding': 'identity', 'Connection': 'close'})
            conn.close.assert_called_once()
        self.assertEqual((result['verified_count'], result['verified_archive_bytes']), (1, 3))
        self.assertEqual((result['target_graph'], result['archive_inspection'], result['compile']), ('NOT_RUN',) * 3)
        self.assert_clean()

    def test_redirect_auth_range_and_bad_headers_never_read_body(self):
        cases = [(302, [('Location', 'https://example.invalid/off')]), (401, []), (407, []), (206, []),
                 (200, [('Location', 'https://example.invalid/off')]), (200, [('Content-Range', 'bytes 0-2/3')]),
                 (200, [('WWW-Authenticate', 'test')]), (200, [('Content-Encoding', 'gzip')]),
                 (200, [('Content-Length', '3'), ('Content-Length', '3')]),
                 (200, [('Content-Length', '3'), ('Transfer-Encoding', 'chunked')]),
                 (200, [('Content-Length', '101')])]
        for status, headers in cases:
            with self.subTest(status=status, headers=headers):
                with patch('fixed_origin.os.environ', {}), patch.object(http.client, 'HTTPSConnection') as tls:
                    response = FakeResponse(status=status, headers=headers)
                    with patch.object(response, 'read1', side_effect=AssertionError('body should not be read')):
                        tls.return_value.getresponse.return_value = response
                        with self.assertRaises(f.Failure):
                            f.verify_all([own(body=b'abc')], self.scratch, per_archive=64)
                    tls.assert_called_once()
                    tls.return_value.request.assert_called_once()
                self.assert_clean()

    def test_byte_cap_even_without_a_declared_length(self):
        data = b'0123456'
        response = FakeResponse(data)
        with patch.object(response, 'read1', wraps=response.read1) as read:
            with self.assertRaisesRegex(f.Failure, 'stream or aggregate'):
                with patch.object(f, 'official_get', return_value=response):
                    f.verify_all([own(body=data)], self.scratch, per_archive=5)
            read.assert_called_once_with(6)  # 5 accepted bytes plus one nonpersisted sentinel
        self.assert_clean()

    def test_aggregate_caps_spanning_packages_and_preflight_count(self):
        requests = []

        @contextlib.contextmanager
        def opener(crate, timeout):
            requests.append(crate.name)
            with FakeResponse(b'abc') as response:
                yield response

        with self.assertRaisesRegex(f.Failure, 'stream or aggregate'):
            with patch.object(f, 'official_get', opener):
                f.verify_all([own('one', b'abc'), own('two', b'abc'), own('three', b'abc')], self.scratch,
                             per_archive=4, total_limit=5)
        self.assertEqual(requests, ['one', 'two'])
        with self.assertRaisesRegex(f.Failure, 'count'):
            with patch.object(f, 'official_get', opener):
                f.verify_all([own()] * 368, self.scratch)
        self.assertEqual(requests, ['one', 'two'])
        self.assert_clean()

    def test_short_or_wrong_sha_is_not_evidence_and_temp_is_closed(self):
        options = [(own(body=b'xy'), FakeResponse(b'x', headers=[('Content-Length', '2')]), 'length mismatch'),
                   (own(body=b'xy'), FakeResponse(b'xz'), 'SHA-256 mismatch')]
        for crate, response, reason in options:
            with self.subTest(reason=reason), self.assertRaisesRegex(f.Failure, reason):
                with patch.object(f, 'official_get', return_value=response):
                    f.verify_all([crate], self.scratch)
            self.assertTrue(response.closed)
            self.assert_clean()

    def test_proxy_ca_and_auth_override_env_rejected(self):
        for name in ('HTTPS_PROXY', 'http_proxy', 'No_Proxy', 'SSLKEYLOGFILE', 'SSL_CERT_FILE',
                     'CARGO_HTTP_PROXY', 'CARGO_REGISTRY_TOKEN', 'NETRC', 'OPENSSL_CONF', 'openssl_modules',
                     'OPENSSL_CONF_INCLUDE', 'OPENSSL_ENGINES', 'LD_PRELOAD'):
            with self.subTest(name=name), self.assertRaisesRegex(f.Failure, 'direct approved runner'):
                f.reject_environment({name: 'synthetic'})
        f.reject_environment({'GITHUB_TOKEN': 'not-forwarded', 'https_proxy': ''})
        with patch('fixed_origin.os.environ', {'HTTPS_PROXY': 'fixture'}), \
                patch.object(ssl, 'create_default_context') as tls:
            with self.assertRaisesRegex(f.Failure, 'direct approved runner'):
                with f.official_get(own(), time.monotonic() + 1):
                    self.fail('unexpected transport')
            tls.assert_not_called()

    def test_expired_request_never_opened(self):
        def opener(*_):
            self.fail('expired worker must not open connection')
        with self.assertRaisesRegex(f.Failure, 'deadline'):
            with patch.object(f, 'official_get', opener):
                f.verify_all([own()], self.scratch, end=time.monotonic() - 1)
        self.assert_clean()

    def test_fixed_bootstrap_executes_only_in_private_supervised_mode(self):
        # Invalid test lock deliberately fails pinning before reaching TLS. No injected argv.
        result = f.supervise(b'fixture', self.scratch, [own()])
        self.assertEqual(result, {'result': 'FAIL', 'reason': 'archive verification failed'})
        self.assert_clean()

    def test_worker_timeout_kills_reaps_and_cleanup(self):
        child = [sys.executable, '-I', '-B', '-S', '-c',
                 'import os,pathlib,time; pathlib.Path("pid").write_text(str(os.getpid())); time.sleep(4)']
        started = time.monotonic()
        with tempfile.TemporaryDirectory(dir=self.scratch) as folder:
            with (Path(folder)/'out').open('w+b') as output, self.assertRaises(subprocess.TimeoutExpired):
                f._wait_process(child, folder, {'LANG': 'C'}, output, wall=0.30)
            pid = int((Path(folder)/'pid').read_text())
            with self.assertRaises(ChildProcessError):
                os.waitpid(pid, os.WNOHANG)  # no waitable zombie remains
        self.assertLess(time.monotonic() - started, 3.0)
        self.assert_clean()

    def test_independent_kernel_worker_alarm_with_synthetic_block(self):
        # Isolated interpreter, real private guard and signal; test substitutes CPU sleep for any transport.
        code = f._PRIVATE_BOOTSTRAP.replace(
            'raise SystemExit(module._private_worker(sys.argv[2], int(sys.argv[3])))',
            "assert 'ssl' not in sys.modules and '_hashlib' not in sys.modules\n"
            'import time\nmodule.WATCHDOG_SECONDS = 0.15\n'
            'module.identities = lambda data: []\nmodule.read_lock = lambda path: b"fixture"\n'
            'module.verify_all = lambda package, scratch: time.sleep(4)\n'
            'raise SystemExit(module._private_worker(sys.argv[2], int(sys.argv[3])))')
        with tempfile.TemporaryDirectory(dir=self.scratch) as folder:
            root = Path(folder)
            args = [sys.executable, '-I', '-B', '-S', '-c', code, str(Path(f.__file__).resolve()),
                    str(root/'Cargo.lock'), str(os.getpid())]
            with (root/'out').open('w+b') as output:
                status = f._wait_process(args, root, {'LANG': 'C'}, output, wall=2.0)
            self.assertEqual(status, -signal.SIGALRM)
        self.assert_clean()

    def test_fixed_isolated_child_layout_and_sanitized_environment(self):
        def worker(argv, root, config, output, wall):
            self.assertEqual(argv[:5], [sys.executable, '-I', '-B', '-S', '-c'])
            self.assertEqual(argv[5], f._PRIVATE_BOOTSTRAP)
            self.assertEqual(argv[6], str(Path(f.__file__).resolve()))
            self.assertEqual((argv[7], argv[8]), (str(root / 'Cargo.lock'), str(os.getpid())))
            self.assertEqual((root/'Cargo.lock').read_bytes(), b'fixture')
            self.assertEqual((root.stat().st_mode & 0o077), 0)
            self.assertEqual(config, {'HOME': str(root), 'TMPDIR': str(root), 'LANG': 'C'})
            self.assertEqual(wall, 425.0)
            output.write(b'{"result":"FAIL","reason":"archive verification failed"}')
            return 1
        with patch.dict(os.environ, {'HIDDEN_FIXTURE_TOKEN': 'secret-test-fixture'}):
            with patch.object(f, '_wait_process', worker):
                result = f.supervise(b'fixture', self.scratch, [own()])
        self.assertEqual(result['result'], 'FAIL')
        self.assert_clean()

    def test_public_cli_rejects_worker_and_unknown_values_without_echo(self):
        script = str(Path(f.__file__).resolve())
        for bad in ('--worker', '--custom-host'):
            proc = subprocess.run([sys.executable, '-I', '-B', '-S', script, bad, 'SYNTHETIC-DO-NOT-ECHO'],
                                  env={'LANG': 'C'}, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  timeout=3, check=False)
            self.assertEqual(proc.returncode, 1)
            self.assertEqual(proc.stderr, b'')
            self.assertEqual(json.loads(proc.stdout), {'result': 'FAIL', 'reason': 'unsupported request arguments'})
            self.assertNotIn(b'SYNTHETIC-DO-NOT-ECHO', proc.stdout)
        proc = subprocess.run([sys.executable, '-B', script, '--lock', 'not-used',
                               '--scratch-parent', str(self.scratch)], env={'LANG': 'C'},
                              capture_output=True, timeout=3, check=False)
        self.assertEqual(json.loads(proc.stdout)['reason'], 'isolated Python invocation -I -B -S is required')

    def test_strict_receipt_rejects_abuse_and_status_mismatch(self):
        pkg = own(body=b'abc')
        with patch.object(f, 'official_get', return_value=FakeResponse(b'abc')):
            valid = f.verify_all([pkg], self.scratch)
        self.assertEqual(f.validate_receipt(f.receipt(valid), 0, [pkg]), valid)
        for key, value in [('origin', 'https://example.invalid'), ('verified_count', True),
                           ('verified_archive_bytes', 4), ('target_graph', 'PASS'), ('extra', 'leak')]:
            with self.subTest(key=key), self.assertRaises(f.Failure):
                f.validate_receipt(f.receipt(dict(valid, **{key:value})), 0, [pkg])
        for key, value in [('name', 'other'), ('version', '2.0.0'), ('sha256', '0'*64), ('bytes', True)]:
            forged = copy.deepcopy(valid)
            forged['packages'][0][key] = value
            with self.subTest(key=key), self.assertRaises(f.Failure):
                f.validate_receipt(f.receipt(forged), 0, [pkg])
        trials = [(f.receipt(valid), 1), (f.receipt(valid), -9), (b'[]', 0),
                  (b'{"result":"FAIL","reason":"do not echo me"}', 1),
                  (b'{"result":"FAIL","reason":"archive verification failed","reason":"archive verification failed"}', 1)]
        for body, code in trials:
            with self.assertRaises(f.Failure):
                f.validate_receipt(body, code, [pkg])
        self.assert_clean()

    def test_receipt_cap_fails_without_returning_text(self):
        with self.assertRaisesRegex(f.Failure, 'safe output cap'):
            f.receipt({'oversized': 'x' * (f.MAX_RECEIPT + 1)})


if __name__ == '__main__':
    unittest.main()
