"""Filesystem acceptance assertions for a disposable, pluggable test driver."""
from __future__ import annotations

from contextlib import contextmanager
import json
import fcntl
import os
import shlex
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
PIN = "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6"
SETTINGS = (HERE.parent / "fixtures" / "v4-settings.json").read_bytes()
EXPECTED = (HERE.parent / "fixtures" / "v5-inert-settings.json").read_bytes()
ROUTE = b'{"issuer":"https://comgu-staging-fixture.shares.zrok.io","selectedRoot":"gemini-read"}\n'
STOP = b'{"schema":1,"active":false}\n'
EVENTS = b'{"eventId":"only-synthetic-event","result":"interrupted"}\n'
BASE_NAMES = {"config.json": SETTINGS, "activity.jsonl": EVENTS}
ZROK_ROUTE = "gemini-zrok-route.json"
ZROK_RESUME = "gemini-zrok-resume.json"
EXIT_CRASH = 75
EXIT_BLOCKED = 3
EXIT_SHORT = 28
MAX_FILE_BYTES = 512 * 1024
MAX_SNAPSHOT_BYTES = 4 * 1024 * 1024
MAX_ENTRIES = 64
MAX_DIR_DEPTH = 4
KNOWN_STATUS = frozenset({
    "committed", "reconciled", "already-committed", "rolled-back", "already-rolled-back",
    "destination-already-exists", "refusing-nonfixture-root", "unsupported-reference",
    "invalid-journal", "missing-fixture-directory", "unsafe-fixture-directory",
    "missing-existing-settings", "missing-test-event-fixture", "unreadable-route",
    "unreadable-source", "source-or-backup-changed", "invalid-rolled-back-generation",
    "rollback-needs-reconciliation", "invalid-current-generation", "unverified-already-visible-generation",
    "no-committed-generation", "ambiguous-rollback-generation", "write-incomplete",
    "invalid-fixture-or-io", "test-profile-busy", "would-need-config-recovery",
})


def secure_file(path: Path, data: bytes) -> None:
    with path.open("xb") as f:
        os.fchmod(f.fileno(), 0o600)
        f.write(data)


def file_descriptor_id(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_nlink, info.st_mtime_ns, info.st_ctime_ns)


def check_component(component):
    if component in ("", ".", "..") or Path(component).name != component:
        raise ValueError("not a single fixture path component")


def check_private_directory(info):
    if (
        not stat.S_ISDIR(info.st_mode)
        or info.st_uid != os.geteuid()
        or stat.S_IMODE(info.st_mode) != 0o700
    ):
        raise PermissionError("not a same-owner private fixture directory")


@contextmanager
def private_directory(case_root: Path, *components):
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    fd = os.open(case_root, flags)
    try:
        check_private_directory(os.fstat(fd))
        for name in components:
            check_component(name)
            next_fd = os.open(name, flags, dir_fd=fd)
            os.close(fd)
            fd = next_fd
            check_private_directory(os.fstat(fd))
        yield fd
    finally:
        os.close(fd)


def read_private_regular(fd, name, max_bytes=MAX_FILE_BYTES):
    check_component(name)
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    local = os.open(name, flags, dir_fd=fd)
    try:
        metadata = os.fstat(local)
        if (
            not stat.S_ISREG(metadata.st_mode)
            or metadata.st_nlink != 1
            or metadata.st_uid != os.geteuid()
            or stat.S_IMODE(metadata.st_mode) != 0o600
        ):
            raise PermissionError("not a same-owner private single-link fixture file")
        if metadata.st_size > max_bytes:
            raise ValueError("fixture artifact exceeds allowed size")
        with os.fdopen(local, "rb", closefd=False) as handle:
            data = handle.read(max_bytes + 1)
        if len(data) > max_bytes:
            raise ValueError("fixture artifact exceeds allowed size")
        if file_descriptor_id(metadata) != file_descriptor_id(os.fstat(local)):
            raise ValueError("fixture artifact changed while reading")
        return data, metadata
    finally:
        os.close(local)


def list_bounded(fd):
    with os.scandir(fd) as entries:
        names = []
        for entry in entries:
            if len(names) == MAX_ENTRIES:
                raise ValueError("fixture directory has too many entries")
            names.append(entry.name)
        return names


def inventory(case_root: Path, *subdirectories):
    """Compare anchored original bytes and metadata without recording read-induced atime."""
    result = {}
    snapshot_bytes = 0

    def collect(directory, name=".", depth=0):
        nonlocal snapshot_bytes
        if depth > MAX_DIR_DEPTH:
            raise ValueError("fixture inventory is too deep")
        info = os.fstat(directory)
        check_private_directory(info)
        result[name] = (*file_descriptor_id(info), None)
        if len(result) > MAX_ENTRIES:
            raise ValueError("fixture inventory has too many entries")
        for item in sorted(list_bounded(directory)):
            key = item if name == "." else f"{name}/{item}"
            entry = os.stat(item, dir_fd=directory, follow_symlinks=False)
            if stat.S_ISDIR(entry.st_mode):
                child = os.open(item, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
                try:
                    collect(child,key,depth + 1)
                finally:
                    os.close(child)
            else:
                if len(result) == MAX_ENTRIES:
                    raise ValueError("fixture inventory has too many entries")
                data, opened = read_private_regular(directory,item,min(MAX_FILE_BYTES,MAX_SNAPSHOT_BYTES-snapshot_bytes))
                snapshot_bytes += len(data)
                result[key] = (*file_descriptor_id(opened),data)

    with private_directory(case_root, *subdirectories) as directory:
        collect(directory)
    return result


def test_driver_argv():
    configured = os.environ.get("COMGU_STAGING_TEST_DRIVER")
    if configured is None:
        return [str(HERE.parents[1] / "target" / "debug" / "comgu-test-staging")]
    if os.environ.get("COMGU_STAGING_TRUST_TEST_DRIVER") != "1":
        raise PermissionError("external driver requires explicit test-only trust")
    try:
        argv = shlex.split(configured)
    except ValueError:
        raise ValueError("invalid test driver argv") from None
    if not argv or not Path(argv[0]).is_absolute():
        raise ValueError("external test driver executable must use an absolute path")
    return argv


def safe_result(stdout, expected_exit):
    if expected_exit == EXIT_CRASH:
        if stdout:
            raise AssertionError("crash driver emitted unexpected stdout")
        return {}
    if len(stdout) > 1024:
        raise AssertionError("test driver emitted too much status output")
    try:
        result = json.loads(stdout)
    except (ValueError, RecursionError):
        raise AssertionError("invalid test driver status envelope") from None
    if (
        not isinstance(result, dict)
        or set(result) != {"status"}
        or not isinstance(result["status"],str)
        or result["status"] not in KNOWN_STATUS
    ):
        raise AssertionError("invalid test driver status envelope")
    return result


@unittest.skipUnless(os.name == "posix", "POSIX host fsync/mode checks; other OS NOT_RUN")
class StagedAcceptance(unittest.TestCase):
    def make_case(self, *, route="normal", version=PIN, settings=True):
        tmp = tempfile.TemporaryDirectory(dir=HERE, prefix=".comgu-acceptance-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.source = self.root / "legacy"
        self.state = self.root / "state"
        self.active = self.state / "current"
        self.backup = self.state / "backup"
        self.stage = self.state / "staging"
        self.retired = self.state / "retired"
        self.source.mkdir(mode=0o700)
        secure_file(self.root / "fixture.json", json.dumps({"kind":"synthetic-only","reference":version}).encode())
        self.inputs = dict(BASE_NAMES)
        if not settings:
            del self.inputs["config.json"]
        if route != "missing":
            self.inputs[ZROK_RESUME] = STOP
        if route == "normal":
            self.inputs[ZROK_ROUTE] = ROUTE
        if route == "unreadable":
            (self.source / ZROK_ROUTE).mkdir(mode=0o700)  # read as file deterministically fails
        for name, content in self.inputs.items():
            secure_file(self.source / name, content)
        self.source_before = inventory(self.root,"legacy")

    def invoke(self, operation="migrate", fault="none", code=0):
        driver = test_driver_argv()
        try:
            result = subprocess.run(
                [*driver, str(self.root), operation, fault],
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                check=False, timeout=10,
            )
        except (OSError, subprocess.TimeoutExpired):
            self.fail("test driver failed to execute or timed out")
        self.assertEqual(result.returncode, code, "unexpected test driver exit status")
        self.assertTrue(inventory(self.root,"legacy") == self.source_before, "legacy source bytes and metadata changed")
        for value in (SETTINGS, ROUTE, STOP, EVENTS):
            self.assertFalse(value.strip() in result.stdout, "fixture body unexpectedly printed")
        return safe_result(result.stdout,code)

    def bytes_in(self, *path):
        with private_directory(self.root,*path[:-1]) as directory:
            return read_private_regular(directory,path[-1])[0]

    def journal(self):
        return json.loads(self.bytes_in("state","journal.json"))

    def verify_backup(self):
        with private_directory(self.root,"legacy") as source, private_directory(self.root,"state","backup") as backup:
            self.assertTrue(set(list_bounded(backup)) == set(self.inputs), "unexpected backup file inventory")
            for name, expected in self.inputs.items():
                data, copied = read_private_regular(backup,name)
                _, original = read_private_regular(source,name)
                self.assertTrue(data == expected, "unexpected backup content")
                self.assertNotEqual((original.st_dev,original.st_ino),(copied.st_dev,copied.st_ino),
                                    "backup must not alias source")

    def verify_active(self, route_label="saved-stop"):
        with private_directory(self.root,"state","current") as current:
            self.assertTrue(set(list_bounded(current)) == {"settings.json","activity.jsonl","route-evidence.json"},
                            "unexpected current file inventory")
            self.assertTrue(read_private_regular(current,"settings.json")[0] == EXPECTED,"unexpected current settings")
            self.assertTrue(read_private_regular(current,"activity.jsonl")[0] == EVENTS,"unexpected current activity")
            evidence = read_private_regular(current,"route-evidence.json")[0]
        self.assertTrue(json.loads(evidence) == {"zrok":route_label,"activation":"none"},"unexpected route evidence")
        self.assertNotIn(b"shares.zrok.io",evidence)
        self.assertNotIn(b"only-synthetic-event",self.bytes_in("state","journal.json"))
        self.verify_backup()

    def test_short_write_keeps_partial_staging_and_cannot_promote(self):
        self.make_case()
        self.assertEqual(self.invoke(fault="short-settings", code=EXIT_SHORT)["status"],"write-incomplete")
        self.assertFalse(self.active.exists())
        self.assertEqual(self.journal()["phase"],"backup-ready")
        short = self.bytes_in("state","staging","settings.json")
        self.assertEqual(short,EXPECTED[:7])
        self.verify_backup()
        backup = inventory(self.root,"state","backup")
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active()
        self.assertEqual(inventory(self.root,"state","backup"),backup)

    def test_crash_immediately_after_backup_reuses_snapshot(self):
        self.make_case()
        self.invoke(fault="after-backup",code=EXIT_CRASH)
        self.assertEqual(self.journal()["phase"],"backup-ready")
        self.verify_backup()
        self.assertFalse(self.active.exists())
        old = inventory(self.root,"state","backup")
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active()
        self.assertEqual(inventory(self.root,"state","backup"),old)

    def test_crash_after_staged_journal_before_promotion(self):
        self.make_case()
        self.invoke(fault="after-stage",code=EXIT_CRASH)
        self.assertEqual(self.journal()["phase"],"staged")
        self.assertFalse(self.active.exists())
        self.assertEqual(self.bytes_in("state","staging","settings.json"),EXPECTED)
        self.assertEqual(self.bytes_in("state","staging","activity.jsonl"),EVENTS)
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active()
        self.assertEqual(self.journal()["phase"],"committed")

    def test_crash_after_atomic_promotion_before_final_journal(self):
        self.make_case()
        self.invoke(fault="after-promotion",code=EXIT_CRASH)
        self.assertEqual(self.journal()["phase"],"staged")
        self.assertFalse(self.stage.exists())
        self.verify_active()
        active = inventory(self.root,"state","current")
        self.assertEqual(self.invoke()["status"],"reconciled")
        self.assertEqual(self.journal()["phase"],"committed")
        self.assertEqual(inventory(self.root,"state","current"),active,"reconciliation should not rewrite the active generation")

    def test_second_run_is_noop_and_rollback_preserves_new_changes(self):
        self.make_case()
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active()
        active = inventory(self.root,"state","current")
        state = inventory(self.root,"state")
        self.assertEqual(self.invoke()["status"],"already-committed")
        self.assertEqual(inventory(self.root,"state","current"),active)
        self.assertEqual(inventory(self.root,"state"),state)
        future = b'{"fixture":"new-user-v5-edit"}\n'
        (self.active / "settings.json").write_bytes(future)
        self.assertEqual(self.invoke("rollback")["status"],"rolled-back")
        self.assertFalse(self.active.exists())
        self.assertEqual(self.bytes_in("state","retired","settings.json"),future)
        self.assertEqual(self.journal()["phase"],"rolled-back")
        self.verify_backup()
        state = inventory(self.root,"state")
        self.assertEqual(self.invoke("rollback")["status"],"already-rolled-back")
        self.assertEqual(inventory(self.root,"state"),state)
        self.assertEqual(self.invoke()["status"],"already-rolled-back","do not silently reimport after rollback")

    def test_crash_during_rollback_keeps_retired_changes_and_reconciles(self):
        self.make_case()
        self.assertEqual(self.invoke()["status"], "committed")
        mock_edit = b'{"fixture":"v5-only-edit-not-overwritten"}\n'
        (self.active / "settings.json").write_bytes(mock_edit)
        self.invoke("rollback", fault="after-retire", code=EXIT_CRASH)
        self.assertFalse(self.active.exists())
        self.assertEqual(self.journal()["phase"],"rolling-back")
        self.assertEqual(self.bytes_in("state","retired","settings.json"),mock_edit)
        old = inventory(self.root,"state","retired")
        self.assertEqual(self.invoke("rollback")["status"],"rolled-back")
        self.assertEqual(self.journal()["phase"],"rolled-back")
        self.assertEqual(inventory(self.root,"state","retired"),old)
        self.verify_backup()

    def test_source_drift_after_snapshot_blocks_promotion(self):
        self.make_case()
        self.invoke(fault="after-backup",code=EXIT_CRASH)
        old_backup = inventory(self.root,"state","backup")
        # Simulate a different owner updating the test source between processes.
        (self.source / "config.json").write_bytes(SETTINGS + b"\n")
        self.source_before = inventory(self.root,"legacy")
        self.assertEqual(self.invoke(code=EXIT_BLOCKED)["status"],"source-or-backup-changed")
        self.assertFalse(self.active.exists())
        self.assertEqual(inventory(self.root,"state","backup"),old_backup)

    def test_inconsistent_visible_generation_is_not_marked_committed(self):
        self.make_case()
        self.invoke(fault="after-promotion",code=EXIT_CRASH)
        (self.active / "settings.json").write_bytes(b"{")
        bad_visible = inventory(self.root,"state","current")
        self.assertEqual(self.invoke(code=EXIT_BLOCKED)["status"],"unverified-already-visible-generation")
        self.assertEqual(self.journal()["phase"],"staged")
        self.assertEqual(inventory(self.root,"state","current"),bad_visible)
        self.verify_backup()

    def test_wrong_source_version_does_not_create_destination(self):
        self.make_case(version="unsupported-synthetic-version")
        self.assertEqual(self.invoke(code=EXIT_BLOCKED)["status"],"unsupported-reference")
        self.assertFalse(self.state.exists())

    def test_half_copied_saved_route_is_not_a_restored_route(self):
        self.make_case()
        self.invoke(fault="half-route",code=EXIT_CRASH)
        self.assertEqual(self.journal()["phase"],"backup-ready")
        self.assertEqual(self.bytes_in("state","staging","route.partial"),ROUTE[:len(ROUTE)//2])
        self.assertFalse(self.active.exists())
        self.verify_backup()
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active()

    def test_missing_optional_route_is_not_unreadable(self):
        self.make_case(route="missing")
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active(route_label="missing")

    def test_unreadable_optional_route_is_not_a_clean_or_missing_route(self):
        self.make_case(route="unreadable")
        self.assertEqual(self.invoke(code=EXIT_BLOCKED)["status"],"unreadable-route")
        self.assertFalse(self.active.exists())
        self.assertFalse(self.backup.exists(),"a partial backup must not be advertised")

    def test_existing_profile_with_missing_settings_does_not_promote(self):
        self.make_case(settings=False)
        self.assertEqual(self.invoke(code=EXIT_BLOCKED)["status"],"missing-existing-settings")
        self.assertFalse(self.active.exists())

    def test_backup_observer_requires_regular_private_single_link_artifact(self):
        self.make_case()
        self.assertEqual(self.invoke()["status"],"committed")
        data = self.backup / "config.json"
        saved = self.backup / "synthetic-saved-settings"
        data.rename(saved)
        data.symlink_to(saved.name)
        with private_directory(self.root,"state","backup") as fd:
            with self.assertRaises(OSError):
                read_private_regular(fd,"config.json")
            data.unlink()
            os.link(saved,data)
            with self.assertRaises(PermissionError):
                read_private_regular(fd,"config.json")

    def test_current_observer_requires_private_dir_and_bounds_file_reads(self):
        self.make_case()
        self.assertEqual(self.invoke()["status"],"committed")
        self.active.chmod(0o755)
        with self.assertRaisesRegex(PermissionError,"private fixture directory"):
            self.verify_active()
        self.active.chmod(0o700)
        with (self.active / "settings.json").open("r+b") as handle:
            handle.truncate(MAX_FILE_BYTES+1)
        with self.assertRaisesRegex(ValueError,"artifact exceeds allowed size"):
            self.verify_active()

    def test_external_driver_requires_separate_opt_in_and_absolute_executable(self):
        with patch.dict(os.environ, {"COMGU_STAGING_TEST_DRIVER":sys.executable,
                                     "COMGU_STAGING_TRUST_TEST_DRIVER":"0"}):
            with self.assertRaisesRegex(PermissionError,"explicit test-only trust"):
                test_driver_argv()
        with patch.dict(os.environ, {"COMGU_STAGING_TEST_DRIVER":"unapproved-relative-driver",
                                     "COMGU_STAGING_TRUST_TEST_DRIVER":"1"}):
            with self.assertRaisesRegex(ValueError,"absolute path"):
                test_driver_argv()

    def test_trusted_external_driver_stderr_is_not_echoed_and_false_green_fails(self):
        self.make_case()
        noise = "synthetic-opaque-stderr-must-not-echo"
        bad_driver_code = 'import sys; print(' + repr(noise) + ',file=sys.stderr); sys.exit(42)'
        bad_driver = shlex.join([sys.executable,"-B","-c",bad_driver_code])
        with patch.dict(os.environ, {"COMGU_STAGING_TEST_DRIVER":bad_driver,
                                     "COMGU_STAGING_TRUST_TEST_DRIVER":"1"}):
            with self.assertRaises(AssertionError) as failure:
                self.invoke()
            self.assertNotIn(noise,str(failure.exception))
        false_driver = shlex.join([sys.executable,"-B","-c",
                                   "import json; print(json.dumps(dict(status='committed')))"])
        with patch.dict(os.environ, {"COMGU_STAGING_TEST_DRIVER":false_driver,
                                     "COMGU_STAGING_TRUST_TEST_DRIVER":"1"}):
            self.assertEqual(self.invoke()["status"],"committed")
            with self.assertRaises(FileNotFoundError):
                self.verify_active()

    def test_rust_refuses_malformed_settings_before_writing_stage(self):
        self.make_case()
        (self.source / "config.json").write_bytes(b'{"roots":[')
        self.source_before = inventory(self.root,"legacy")
        self.assertEqual(self.invoke(code=EXIT_BLOCKED)["status"],"would-need-config-recovery")
        self.assertFalse(self.state.exists())

    def test_rust_fixture_lock_contention_refuses_concurrent_writer(self):
        self.make_case()
        with private_directory(self.root) as lock:
            fcntl.flock(lock,fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.assertEqual(self.invoke(code=EXIT_BLOCKED)["status"],"test-profile-busy")
            self.assertFalse(self.state.exists())
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active()

    def test_rust_does_not_copy_artifact_outside_allowlist(self):
        self.make_case()
        independent = self.source / "mcp-credentials.json"
        secure_file(independent,b"deliberately not a token or genuine credential artifact")
        self.source_before = inventory(self.root,"legacy")
        self.assertEqual(self.invoke()["status"],"committed")
        self.verify_active()
        self.assertTrue(independent.exists())

if __name__ == "__main__":
    unittest.main(verbosity=2)
