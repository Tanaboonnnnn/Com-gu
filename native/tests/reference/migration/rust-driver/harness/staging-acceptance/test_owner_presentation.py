"""Exact self-exec owner + staging-lock read-only presentation, Linux synthetic only."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import subprocess
import time
import unittest

from test_profile_readback import DEFAULTS, DRIVER, case, label

OPT = "COMGU_DEV_MIGRATION_VIEW_FIXTURE"
OWNER_OPT = {"COMGU_DEV_HEADLESS_FIXTURE": "1"}
READY = b"ready:owner-view\n"

def owner_args(*args):
    return [DRIVER, "_owner", *args]

def configure_owner():
    out = subprocess.run(owner_args("configure"), env=OWNER_OPT, capture_output=True,
                         check=True, timeout=3)
    identity = out.stdout.decode().strip().removeprefix("configured:")
    assert len(identity) == 20 and identity.startswith("dev-")
    return identity

def start_args(root: Path, identity: str):
    return [DRIVER, root, "owner-view", identity]

@contextmanager
def controlled(args, env):
    child = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, env=env, bufsize=0)
    try:
        yield child
    finally:
        if child.stdin and not child.stdin.closed:
            child.stdin.close()
        try:
            child.wait(timeout=3)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=3)
        child.stdout.close()

def line(child, end_in=4):
    return pipe_line(child.stdout, end_in)

def pipe_line(pipe, end_in=4):
    deadline = time.monotonic() + end_in
    data = bytearray()
    while len(data) < 512:
        left = deadline - time.monotonic()
        assert left > 0 and select.select([pipe], [], [], left)[0], "no fixture result"
        byte = os.read(pipe.fileno(), 1)
        assert byte, "unexpected end of fixture protocol"
        data.extend(byte)
        if byte == b'\n':
            return bytes(data)
    raise AssertionError("fixture protocol exceeds bound")

def send(child, data):
    assert child.stdin.write(data) == len(data)
    child.stdin.flush()

def reject(root, identity, expected, env=None):
    out = subprocess.run(start_args(root, identity), input=b"", env={OPT: "1"} if env is None else env,
                         capture_output=True, timeout=5)
    assert out.returncode == 3 and json.loads(out.stdout) == {"status": expected}

def view(root, identity, expected):
    with controlled(start_args(root, identity), {OPT: "1"}) as child:
        assert line(child) == READY
        send(child, b"read\n")
        assert json.loads(line(child)) == {"status": "verified-owner-view", "presentation": expected}
        assert child.wait(timeout=3) == 0
        assert child.stdout.read() == b""

def no_view_authority_remaining(root, identity):
    # Both scopes independently usable after success or cancellation.
    label(root, "migrate", "already-committed")
    with controlled(owner_args("start-pair", identity), OWNER_OPT) as owner:
        assert line(owner) == b"ready:pair\n"
        send(owner, b"probe\nstop\n")
        assert line(owner) == b"status:verified\n"
        assert line(owner) == b"stopped\n"
        assert owner.wait(timeout=3) == 0

def fill_owned_pipe(writer):
    chunk = b"#" * 512
    total = 0
    while True:
        try:
            total += os.write(writer, chunk)
        except BlockingIOError:
            assert total >= len(chunk)
            return total

def consume_padding(reader, total):
    while total:
        data = os.read(reader, total)
        assert data and data == b"#" * len(data)
        total -= len(data)

class OwnerPresentation(unittest.TestCase):
    def test_exact_profile_is_viewed_by_separate_owned_process_and_only_ui_fields_escape(self):
        uid = configure_owner()
        with case() as (root, _):
            label(root, "migrate", "committed")
            (root / "legacy").rename(root / "offline-legacy")
            view(root, uid, {"theme": "light", "locale": "th", "minimizeToTray": False})
            no_view_authority_remaining(root, uid)
        with case(DEFAULTS) as (root, _):
            label(root, "migrate", "committed")
            view(root, uid, {"theme": "dark", "locale": "en", "minimizeToTray": True})
            no_view_authority_remaining(root, uid)

    def test_both_independent_locks_hold_until_exchange_is_consumed(self):
        uid = configure_owner()
        with case() as (root, _):
            label(root, "migrate", "committed")
            with controlled(start_args(root, uid), {OPT: "1"}) as child:
                self.assertEqual(line(child), READY)
                label(root, "rollback", "test-profile-busy", code=3)
                owner = subprocess.run(owner_args("start-pair", uid), input=b"",
                                       env=OWNER_OPT, capture_output=True, timeout=3)
                self.assertEqual((owner.returncode, owner.stdout), (3, b"busy\n"))
                send(child, b"read\n")
                self.assertEqual(json.loads(line(child))["status"], "verified-owner-view")
                self.assertEqual(child.wait(timeout=3), 0)
            label(root, "rollback", "rolled-back")
            reject(root, uid, "no-committed-profile")

    def test_owner_already_busy_does_not_consume_backup_or_take_control(self):
        uid = configure_owner()
        with case() as (root, _):
            label(root, "migrate", "committed")
            with controlled(owner_args("start-pair", uid), OWNER_OPT) as owner:
                self.assertEqual(line(owner), b"ready:pair\n")
                reject(root, uid, "view-owner-busy")
                label(root, "migrate", "already-committed")
                send(owner, b"probe\nstop\n")
                self.assertEqual(line(owner), b"status:verified\n")
                self.assertEqual(line(owner), b"stopped\n")
                self.assertEqual(owner.wait(timeout=3), 0)

    def test_closing_live_control_before_read_revokes_view_and_reaps_owner(self):
        uid = configure_owner()
        with case() as (root, _):
            label(root, "migrate", "committed")
            with controlled(start_args(root, uid), {OPT: "1"}) as child:
                self.assertEqual(line(child), READY)
                child.stdin.close()
                self.assertEqual(json.loads(line(child)), {"status": "view-pipe-closed"})
                self.assertEqual(child.wait(timeout=3), 3)
            no_view_authority_remaining(root, uid)

    def test_opt_in_uncommitted_and_invalid_backup_refuse_without_owner_ready(self):
        uid = configure_owner()
        with case() as (root, _):
            reject(root, uid, "view-opt-in-required", env={})
            reject(root, "../not-an-owner", "invalid-view-owner")
            opted_out = subprocess.run(owner_args("start-presentation", uid), input=b"",
                                       env=OWNER_OPT, capture_output=True, timeout=3)
            self.assertEqual((opted_out.returncode, opted_out.stdout), (3, b"view-opt-in-required\n"))
            label(root, "migrate", "write-incomplete", fault="short-settings", code=28)
            reject(root, uid, "no-committed-profile")
            label(root, "migrate", "committed")
            (root / "state" / "backup" / "config.json").write_bytes(b"{}")
            reject(root, uid, "invalid-current-generation")

    def test_bound_timeout_never_publishes_an_unconsumed_view(self):
        uid = configure_owner()
        with case() as (root, _):
            label(root, "migrate", "committed")
            with controlled(start_args(root, uid), {OPT: "1"}) as child:
                self.assertEqual(line(child), READY)
                self.assertEqual(json.loads(line(child, end_in=13)), {"status": "view-timeout"})
                self.assertEqual(child.wait(timeout=3), 3)
            no_view_authority_remaining(root, uid)

    def test_owner_display_protocol_rejects_out_of_range_bytes_not_new_policy(self):
        uid = configure_owner()
        with controlled(owner_args("start-presentation", uid), {**OWNER_OPT, OPT: "1"}) as owner:
            self.assertEqual(line(owner), b"ready:pair\n")
            send(owner, b"probe\n")
            self.assertEqual(line(owner), b"status:verified\n")
            send(owner, bytes([1, 2, 0, 0]))
            self.assertEqual(line(owner), b"view-invalid-frame\n")
            self.assertEqual(owner.wait(timeout=3), 3)

    def test_staging_stays_locked_until_backpressured_final_line_is_published(self):
        uid = configure_owner()
        with case() as (root, _):
            label(root, "migrate", "committed")
            result_r, result_w = os.pipe2(os.O_CLOEXEC | os.O_NONBLOCK)
            try:
                with os.fdopen(result_r, "rb", buffering=0) as reader:
                    result_r = -1
                    with subprocess.Popen(start_args(root, uid), stdin=subprocess.PIPE,
                                          stdout=result_w, stderr=subprocess.DEVNULL,
                                          env={OPT: "1"}, bufsize=0) as supervisor:
                        self.assertEqual(pipe_line(reader), READY)
                        queued = fill_owned_pipe(result_w)
                        send(supervisor, b"read\n")
                        # Real lease reacquisition witnesses that the subordinate
                        # settled before we check publication. Nothing can fit
                        # in the result pipe until this launcher drains its own padding.
                        owner_released = False
                        end = time.monotonic() + 4
                        while time.monotonic() < end:
                            with controlled(owner_args("start-pair", uid), OWNER_OPT) as observer:
                                status = line(observer)
                                if status == b"busy\n":
                                    self.assertEqual(observer.wait(timeout=3), 3)
                                    continue
                                self.assertEqual(status, b"ready:pair\n")
                                send(observer, b"probe\nstop\n")
                                self.assertEqual(line(observer), b"status:verified\n")
                                self.assertEqual(line(observer), b"stopped\n")
                                self.assertEqual(observer.wait(timeout=3), 0)
                                owner_released = True
                                break
                        try:
                            self.assertTrue(owner_released)
                            label(root, "rollback", "test-profile-busy", code=3)
                        finally:
                            consume_padding(reader.fileno(), queued)
                        self.assertEqual(json.loads(pipe_line(reader)), {
                            "status": "verified-owner-view",
                            "presentation": {"theme": "light", "locale": "th", "minimizeToTray": False},
                        })
                        self.assertEqual(supervisor.wait(timeout=3), 0)
                    label(root, "rollback", "rolled-back")
                    reject(root, uid, "no-committed-profile")
            finally:
                if result_r >= 0:
                    os.close(result_r)
                os.close(result_w)

    def test_backpressured_readiness_expires_with_no_partial_result_or_held_lease(self):
        uid = configure_owner()
        with case() as (root, _):
            label(root, "migrate", "committed")
            result_r, result_w = os.pipe2(os.O_CLOEXEC | os.O_NONBLOCK)
            try:
                queued = fill_owned_pipe(result_w)
                with subprocess.Popen(start_args(root, uid), stdin=subprocess.PIPE,
                                      stdout=result_w, stderr=subprocess.DEVNULL,
                                      env={OPT: "1"}, bufsize=0) as supervisor:
                    try:
                        self.assertEqual(supervisor.wait(timeout=13), 3)
                    finally:
                        # Allow cleanup after an assertion failure, including when
                        # checking an earlier binary whose stream could block.
                        consume_padding(result_r, queued)
                        if supervisor.poll() is None:
                            supervisor.stdin.close()
                            supervisor.wait(timeout=4)
                os.close(result_w)
                result_w = -1
                self.assertEqual(os.read(result_r, 512), b"")
            finally:
                os.close(result_r)
                if result_w >= 0:
                    os.close(result_w)
            no_view_authority_remaining(root, uid)

    def test_partial_display_frame_eof_never_emits_values_or_migration_proof(self):
        uid = configure_owner()
        with controlled(owner_args("start-presentation", uid), {**OWNER_OPT, OPT: "1"}) as owner:
            self.assertEqual(line(owner), b"ready:pair\n")
            send(owner, b"probe\n")
            self.assertEqual(line(owner), b"status:verified\n")
            send(owner, bytes([1, 0]))
            owner.stdin.close()
            self.assertEqual(line(owner), b"view-pipe-closed\n")
            self.assertEqual(owner.wait(timeout=3), 3)
            self.assertEqual(owner.stdout.read(), b"")

if __name__ == "__main__":
    unittest.main(verbosity=2)
