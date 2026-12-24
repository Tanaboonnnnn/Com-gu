import argparse
import hashlib
import io
import errno
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from cli_readiness import (
    COMMAND_STREAM_CAP, V4_ARCHIVE_ENTRY, SampleError, clean_owner, distribution,
    idle_cpu_percent, main, parse_status, pinned_artifact, process_stats, reap_group, run_cmd,
    sample, unix_preflight, v4_release_entry_digest,
)

HERE = Path(__file__).resolve().parent


def response(state="running", identity=("bench-name", "sample-id")):
    return {"mode": "cli", "machine": dict(zip(("name", "id"), identity)),
            "runtime": state,
            "connection": {"state": "disconnected", "publicUrl": None, "localUrl": None}}


class HarnessTests(unittest.TestCase):
    def test_statistics_include_only_samples_and_p95_needs_20(self):
        self.assertEqual({"n": 0, "median": None, "p95": None}, distribution([None]))
        self.assertEqual({"n": 2, "median": 1.5, "p95": None}, distribution([None, 1, 2]))
        self.assertEqual({"n": 20, "median": 10.5, "p95": 19}, distribution(list(range(1,21))))

    def test_owner_stable_identity_not_any_successful_reply(self):
        expected = ("bench-name", "sample-id")
        data = response("starting")
        data["machine"] = None
        self.assertEqual("starting", parse_status(json.dumps(data), expected))
        self.assertEqual("running", parse_status(json.dumps(response()), expected))
        for invalid in (response(identity=("bench-name", "wrong-id")), response("stopped")):
            with self.assertRaises(SampleError):
                parse_status(json.dumps(invalid), expected)
        data = response()
        data["connection"]["localUrl"] = "http://localhost.invalid"
        with self.assertRaisesRegex(SampleError, "unexpected_endpoint"):
            parse_status(json.dumps(data), expected)

    def test_idle_cpu_proc_identity_or_missing_is_not_zero(self):
        clk = os.sysconf("SC_CLK_TCK")
        self.assertEqual(100.0, idle_cpu_percent((0, {(3, 8): 0}), (10**9, {(3, 8): clk})))
        self.assertIsNone(idle_cpu_percent((0, {}), (10**9, {})))
        self.assertIsNone(idle_cpu_percent((0, {(3, 8): 0}), (10**9, {(3, 9): clk})))

    @unittest.skipUnless(sys.platform == "linux", "Linux Unix-socket preflight")
    def test_af_unix_denial_is_single_preflight_reason(self):
        # This one fixture tests the socket call, not the earlier path cap.
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="comgu-preflight-") as td, patch(
                "cli_readiness.socket.socket", side_effect=OSError(errno.EPERM, "blocked")) as probe:
            self.assertEqual("unix_control_probe_EPERM", unix_preflight(Path(td)))
            probe.assert_called_once()

    @unittest.skipUnless(sys.platform == "linux", "Linux Unix-socket preflight")
    def test_overlong_socket_path_stops_before_fixture_directory_or_socket(self):
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="comgu-preflight-") as td, patch(
                "cli_readiness.socket.socket") as probe:
            long_root = Path(td) / ("x" * 110)
            self.assertEqual("unix_socket_path_too_long_use_short_scratch", unix_preflight(long_root))
            self.assertFalse(long_root.exists())
            probe.assert_not_called()

    def test_v4_entry_fingerprint_duplicate_missing_and_nonfile(self):
        data = b"fake JS entrypoint"
        def pack(names):
            raw = io.BytesIO()
            with tarfile.open(fileobj=raw, mode="w:gz") as tar:
                for name, mode in names:
                    item = tarfile.TarInfo(name)
                    item.type = mode
                    if mode == tarfile.REGTYPE:
                        item.size = len(data)
                    tar.addfile(item, io.BytesIO(data))
            raw.seek(0)
            return raw
        regular = (V4_ARCHIVE_ENTRY, tarfile.REGTYPE)
        self.assertEqual(hashlib.sha256(data).hexdigest(), v4_release_entry_digest(pack([regular])))
        for invalid in ([], [regular, regular], [(V4_ARCHIVE_ENTRY, tarfile.SYMTYPE)]):
            with self.subTest(invalid=invalid), self.assertRaises(SampleError):
                v4_release_entry_digest(pack(invalid))

    def test_writable_artifact_refused_and_pinned_input_hash(self):
        with tempfile.TemporaryDirectory(dir=HERE, prefix="a-") as td:
            p = Path(td) / "fixture"
            p.write_bytes(b"trusted supplied fixture")
            want = hashlib.sha256(b"trusted supplied fixture").hexdigest()
            with self.assertRaisesRegex(SampleError, "readonly_mount"):
                pinned_artifact(p, want, "fixture")
            with patch("cli_readiness.os.fstatvfs", return_value=SimpleNamespace(f_flag=os.ST_RDONLY)):
                self.assertEqual(want, pinned_artifact(p, want, "fixture"))
                with self.assertRaisesRegex(SampleError, "sha256_mismatch"):
                    pinned_artifact(p, "0"*64, "fixture")

    def test_main_failed_hash_never_invokes_version_or_setup(self):
        argv = ["bench", "--cli", str((HERE/"fixture_cli.py").resolve()), "--expected-cli-sha256", "0"*64,
                "--expected-version", "5.0.1", "--scratch", str(HERE)]
        with patch.object(sys, "argv", argv), patch("sys.stdout", new_callable=io.StringIO) as raw, patch(
                "cli_readiness.unix_preflight", return_value=None), patch(
                "cli_readiness.os.fstatvfs", return_value=SimpleNamespace(f_flag=os.ST_RDONLY)), patch(
                "cli_readiness.run_cmd") as product:
            self.assertEqual(1, main())
            self.assertEqual("executable_sha256_mismatch", json.loads(raw.getvalue())["reason"])
            product.assert_not_called()

    def test_pinned_inputs_ephemeral_ipc_block_never_invokes_product(self):
        argv = ["bench", "--cli", str((HERE/"fixture_cli.py").resolve()), "--expected-cli-sha256", "0"*64,
                "--expected-version", "5.0.1", "--scratch", str(HERE)]
        with patch.object(sys, "argv", argv), patch("sys.stdout", new_callable=io.StringIO) as raw, patch(
                "cli_readiness.unix_preflight", return_value="unix_control_probe_EPERM"), patch(
                "cli_readiness.run_cmd") as product:
            self.assertEqual(0, main())
            result = json.loads(raw.getvalue())
            self.assertEqual(("NOT_RUN", 0), (result["status"], result["attempted_runs"]))
            product.assert_not_called()

    @unittest.skipUnless(sys.platform == "linux", "native Linux bounded helpers")
    def test_command_streams_enforce_exact_cap(self):
        with tempfile.TemporaryDirectory(dir=HERE, prefix="t-") as td:
            env = {"PATH": "/usr/bin:/bin"}
            cli = [sys.executable]
            code, output = run_cmd(cli, ["-c", f"print('x'*{COMMAND_STREAM_CAP},end='')"], Path(td), env, 1)
            self.assertEqual((0, COMMAND_STREAM_CAP), (code, len(output)))
            for chan, flag in (("stdout", "1"), ("stderr", "2")):
                with self.subTest(channel=chan), self.assertRaisesRegex(SampleError, chan + "_limit"):
                    run_cmd(cli, ["-c", f"import os; os.write({flag},b'x'*({COMMAND_STREAM_CAP}+1))"],
                            Path(td), env, 1)

    @unittest.skipUnless(sys.platform == "linux", "native Linux private group cleanup")
    def test_helper_exit_zero_with_live_group_member_is_rejected_and_cleaned(self):
        env = {"PATH": "/usr/bin:/bin"}
        sleeper = "import time; time.sleep(15)"
        unrelated = subprocess.Popen([sys.executable, "-c", sleeper], start_new_session=True)
        try:
            helper = ("import subprocess,sys; subprocess.Popen([sys.executable,'-c'," +
                      repr(sleeper) + "],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)")
            with tempfile.TemporaryDirectory(dir=HERE, prefix="t-") as td, patch(
                    "cli_readiness.reap_group", wraps=reap_group) as reap:
                with self.assertRaisesRegex(SampleError, "command_left_live_group_members"):
                    run_cmd([sys.executable], ["-c", helper], Path(td), env, 1)
                own = reap.call_args.args[0].pid
                self.assertEqual({}, process_stats(own)[1])
                self.assertIsNone(unrelated.poll())
        finally:
            unrelated.terminate()
            unrelated.wait(timeout=1)

    @unittest.skipUnless(sys.platform == "linux", "native Linux process groups")
    def test_synthetic_process_stable_then_auth_stop(self):
        settings = argparse.Namespace(timeout_ms=1500, probe_ms=300, poll_ms=25, idle_ms=100)
        with tempfile.TemporaryDirectory(dir=HERE, prefix="t-") as td, patch.dict(
                os.environ, {"OPENAI_API_KEY": "synthetic-secret-not-inherited"}):
            result = sample([sys.executable, str(HERE / "fixture_cli.py")], Path(td), settings)
        self.assertEqual("PASS", result["status"])
        self.assertGreaterEqual(result["status_probes"], 2)
        self.assertGreater(result["spawn_to_stable_auth_ready_confirmation_ms"],
                           result["spawn_to_first_authenticated_ready_ms"])


    @unittest.skipUnless(sys.platform == "linux", "native Linux process groups")
    def test_timeout_does_not_report_success_and_reaps_group(self):
        settings = argparse.Namespace(timeout_ms=150, probe_ms=60, poll_ms=20, idle_ms=100)
        with tempfile.TemporaryDirectory(dir=HERE, prefix="t-") as td, patch(
                "cli_readiness.parse_status", return_value="starting"), patch(
                "cli_readiness.clean_owner", wraps=clean_owner) as cleanup:
            result = sample([sys.executable, str(HERE / "fixture_cli.py")], Path(td), settings)
        self.assertEqual("FAIL", result["status"])
        self.assertEqual("readiness_timeout", result["reason"])
        self.assertIsNotNone(cleanup.call_args.args[0].returncode)
        self.assertEqual(0, cleanup.call_args.args[1])


if __name__ == "__main__":
    unittest.main()
