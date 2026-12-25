"""Synthetic regular-file and shape tests. No downloaded bytes or external processes."""
import hashlib
from unittest.mock import patch
import io
import os
from pathlib import Path
import signal
import tempfile
from types import SimpleNamespace
import unittest
import sys

sys.path.insert(0, str(Path(__file__).parent.parent))
from sysroot_acquisition import (Refused, base_files_expected, verify_archives,
                                 exit_family, stderr_family, bounded_stock_stdout, attest_apt)


class StockProbeTests(unittest.TestCase):
    @patch("sysroot_acquisition.subprocess.Popen")
    def test_failures_are_distinct_and_bounded(self, popen):
        child = popen.return_value.__enter__.return_value
        for status, reason in [(124, "TIMEOUT"), (1, "EXIT_1"), (2, "EXIT_2"),
                               (-15, "SIGNAL_15"), (137, "SIGNAL_9")]:
            with self.subTest(status=status):
                child.stdout = io.BytesIO(b"")
                child.wait.return_value = status
                with self.assertRaisesRegex(Refused, "^QUERY_" + reason + "$"):
                    bounded_stock_stdout("timeout", ["query"], {}, "QUERY")
                self.assertEqual(popen.call_args.args[0][2], "5s")

    @patch("sysroot_acquisition.subprocess.Popen")
    def test_only_owner_search_gets_longer_budget_and_wrong_owner_is_rejected(self, popen):
        child = popen.return_value.__enter__.return_value
        child.wait.return_value = 0
        rows = b"".join(name + b"|2.8.4ubuntu0.1|amd64|ok|installed\n"
                        for name in (b"apt", b"libapt-pkg6.0t64"))
        def probe(*args, **kwargs):
            child.stdout = io.BytesIO(rows if "-W" in args[0] else b"other: /usr/bin/apt-get\n")
            return popen.return_value
        popen.side_effect = probe
        with patch("pathlib.Path.lstat", return_value=Path(__file__).lstat()):
            with self.assertRaisesRegex(Refused, "PACKAGE_OWNER_MISMATCH"):
                attest_apt(Path("/usr/bin/apt-get"), "timeout", lambda path: path, {})
        self.assertEqual([call.args[0][2] for call in popen.call_args_list], ["5s", "20s"])


class PrivateArchiveTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.archive = Path(temporary.name)
        self.leaves = {"fake-one_1.0_all.deb": b"not a real package",
                       "fake-two_2.0_amd64.deb": b"another inert fixture"}
        self.expected = {name: (len(data), hashlib.sha256(data).hexdigest())
                         for name, data in self.leaves.items()}
        for name, data in self.leaves.items():
            (self.archive / name).write_bytes(data)
        (self.archive / "lock").touch(mode=0o640)
        (self.archive / "partial").mkdir(mode=0o700)

    def test_exact_fresh_regular_set_and_stable_receipt(self):
        verify = lambda: verify_archives(self.archive, self.expected)
        result = verify()
        self.assertEqual(result[:2], (2, sum(len(data) for data in self.leaves.values())))
        self.assertRegex(result[2], r"^[0-9a-f]{64}$")
        self.assertEqual(verify(), result)

    def test_unexpected_package_or_partial_are_refused(self):
        extra = self.archive / "extra_3.0_all.deb"
        extra.write_bytes(b"inert sibling")
        with self.assertRaisesRegex(Refused, "^ARCHIVE_ENTRY_COUNT$"):
            verify_archives(self.archive, self.expected)
        extra.unlink()
        (self.archive / "partial" / "unfinished").write_bytes(b"inert")
        with self.assertRaisesRegex(Refused, "^ARCHIVE_ENTRY_COUNT$"):
            verify_archives(self.archive, self.expected)

    def test_malformed_local_file_never_counts_as_payload(self):
        first = self.archive / next(iter(self.leaves))
        first.write_bytes(b"short")
        with self.assertRaisesRegex(Refused, "^PAYLOAD_PROFILE$"):
            verify_archives(self.archive, self.expected)
        first.write_bytes(b"x" * next(iter(self.expected.values()))[0])
        with self.assertRaisesRegex(Refused, "^PAYLOAD_SHA256$"):
            verify_archives(self.archive, self.expected)
        first.unlink()
        first.symlink_to(next(name for name in self.leaves if name != first.name))
        with self.assertRaisesRegex(Refused, "^PAYLOAD_PROFILE$"):
            verify_archives(self.archive, self.expected)


class PureWitnessSlotTests(unittest.TestCase):
    def test_retained_witness_allows_bookkeeping_and_dependency_payloads(self):
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as other:
            path = Path(root)
            name = "base-files_13ubuntu10_amd64.deb"
            fixture = b"inert bytes, not a package"
            expected = {name: (len(fixture), hashlib.sha256(fixture).hexdigest())}
            (path / name).write_bytes(fixture)
            (Path(other) / name).write_bytes(fixture)
            fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            try:
                self.assertEqual(verify_archives(path, expected, supplement_fd=fd)[:2], (1, len(fixture)))
                (path / "lock").touch(mode=0o600)
                (path / "partial").mkdir(mode=0o700)
                dependency = path / "mawk_1.3.4.20240109-1_amd64.deb"
                dependency.write_bytes(b"inert dependency")
                self.assertEqual(verify_archives(path, expected, supplement_fd=fd)[:2], (1, len(fixture)))
                for extra in (path / "notes.txt", path / "nested"):
                    if extra.name == "nested":
                        extra.mkdir(mode=0o700)
                    else:
                        extra.write_bytes(b"inert")
                    with self.assertRaisesRegex(Refused, "^ROOT_WITNESS_FILE_SET$"):
                        verify_archives(path, expected, supplement_fd=fd)
                    extra.rmdir() if extra.name == "nested" else extra.unlink()
                dependency.chmod(0o666)
                with self.assertRaisesRegex(Refused, "^ROOT_WITNESS_DEPENDENCY_PROFILE$"):
                    verify_archives(path, expected, supplement_fd=fd)
                with self.assertRaisesRegex(Refused, "^ARCHIVE_DIRECTORY_DRIFT$"):
                    verify_archives(Path(other), expected, supplement_fd=fd)
            finally:
                os.close(fd)


class BaseFilesInputTests(unittest.TestCase):
    def fixture(self, **replace):
        fields = dict(name="base-files", version="13ubuntu10", architecture="amd64",
                      suite="noble", component="main")
        fields.update(replace.pop("choice", {}))
        file_name = "base-files_13ubuntu10_amd64.deb"
        data = dict(choice=SimpleNamespace(**fields), cache_name=file_name,
                    uri="https://archive.ubuntu.com/ubuntu/pool/main/b/base-files/" + file_name,
                    size=72000, sha256="ab" * 32)
        data.update(replace)
        return SimpleNamespace(**data)

    def test_exact_supplement_identity_yields_one_file_expectation(self):
        fixture = self.fixture()
        self.assertEqual(base_files_expected(fixture), {fixture.cache_name: (72000, "ab" * 32)})

    def test_unqualified_supplement_never_yields_a_file_expectation(self):
        for fixture in (self.fixture(choice={"version": "13ubuntu10.1"}),
                        self.fixture(choice={"architecture": "all"}),
                        self.fixture(choice={"component": "universe"}),
                        self.fixture(size=128 * 1024 + 1),
                        self.fixture(cache_name="unrelated_1_amd64.deb"),
                        self.fixture(sha256="none")):
            with self.assertRaisesRegex(Refused, "^ROOT_WITNESS_PAYLOAD_EXPECTED$"):
                base_files_expected(fixture)


class PureWitnessDiagnosticTests(unittest.TestCase):
    def test_exit_status_has_a_fixed_output_family(self):
        self.assertEqual(exit_family(100), "EXIT_100")
        self.assertEqual(exit_family(-signal.SIGXFSZ), "SIGNAL_XFSZ")
        self.assertEqual(exit_family(-signal.SIGTERM), "OTHER_SIGNAL")
        self.assertEqual(exit_family(106), "OTHER_EXIT")

    def test_stderr_bucket_never_contains_input_bytes(self):
        for raw, overflow, family in [
            (b"E: 404 Not Found", False, "HTTP_404"),
            (b"Permission denied", False, "ACCESS"),
            (b"Permission denied\nTemporary failure resolving", False, "MULTIPLE"),
            (b"unexpected stdout fixture identity", False, "UNCLASSIFIED"),
            (b"", False, "EMPTY"),
            (b"E: 404 Not Found", True, "CAPTURE_LIMIT"),
        ]:
            self.assertEqual(stderr_family(raw, overflow), family)


if __name__ == "__main__":
    unittest.main()
