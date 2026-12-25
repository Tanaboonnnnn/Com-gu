"""Synthetic regular-file and shape tests. No downloaded bytes or external processes."""
import ast
import hashlib
from unittest.mock import patch
import io
import os
from pathlib import Path
import signal
import stat
import tempfile
from types import ModuleType, SimpleNamespace
import unittest
import sys

sys.path.insert(0, str(Path(__file__).parent.parent))
from sysroot_acquisition import (Refused, base_files_expected, verify_archives,
                                 exit_family, stderr_family, bounded_stock_stdout, attest_apt)


class ReviewedHelperBoundTests(unittest.TestCase):
    def loader(self):
        # The qualification script has an intentional top-level hosted-only
        # entrypoint. Extract only its actual bounded file loader functions;
        # never import the entry or execute an acquisition helper.
        path = Path(__file__).parent.parent / "sysroot_closure.py"
        tree = ast.parse(path.read_text(encoding="utf-8"))
        names = {"Refused", "need", "stamp", "load_reviewed_helper"}
        nodes = [node for node in tree.body
                 if isinstance(node, (ast.ClassDef, ast.FunctionDef)) and node.name in names]
        self.assertEqual({node.name for node in nodes}, names)
        pins = [node.value for node in tree.body if isinstance(node, ast.Assign)
                and any(isinstance(target, ast.Name) and target.id == "ACQUISITION_SHA"
                        for target in node.targets)]
        self.assertEqual(len(pins), 1)
        module = ModuleType("reviewed_pure_loader_fixture")
        module.ACQUISITION_SHA = ast.literal_eval(pins[0])
        module.__dict__.update(__file__=str(path), hashlib=hashlib, os=os, stat=stat,
                               sys=sys, Path=Path)
        exec(compile(ast.Module(body=nodes, type_ignores=[]), str(path), "exec"), module.__dict__)
        return module

    def test_pinned_acquisition_source_fits_its_own_bound_without_execution(self):
        loader = self.loader()
        # Read the real pinned checkout through the actual no-follow stamp,
        # but never execute helper code or invoke Apt/network.
        with patch.dict(sys.modules), patch.object(loader, "exec", create=True) as execute:
            module = loader.load_reviewed_helper("sysroot_acquisition", loader.ACQUISITION_SHA)
            self.assertEqual(module.__name__, "sysroot_acquisition")
            execute.assert_called_once()

    def test_larger_or_different_helper_still_refuses_before_execution(self):
        loader = self.loader()
        with tempfile.TemporaryDirectory() as root:
            helper = Path(root) / "sysroot_acquisition.py"
            with patch.object(loader, "__file__", str(Path(root) / "sysroot_closure.py")), \
                    patch.object(loader, "exec", create=True) as execute:
                helper.write_bytes(b"#" * 16560)
                with self.assertRaisesRegex(loader.Refused, "^FROZEN_FILE_SHAPE$"):
                    loader.load_reviewed_helper(
                        "sysroot_acquisition", hashlib.sha256(helper.read_bytes()).hexdigest())
                helper.write_bytes(b"# different inert fixture")
                with self.assertRaisesRegex(loader.Refused, "^REVIEWED_HELPER_BYTES$"):
                    loader.load_reviewed_helper("sysroot_acquisition", "00" * 32)
                execute.assert_not_called()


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
