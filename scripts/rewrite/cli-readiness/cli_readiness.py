"""Linux, disconnected ComGu CLI readiness and idle process-group benchmark."""
import argparse
import errno
import hashlib
import json
import math
import os
import platform
import re
import secrets
import selectors
import signal
import socket
import stat
import statistics
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

CLOCK = time.monotonic_ns
PROC = Path("/proc")
MAX_JSON = COMMAND_STREAM_CAP = 64 * 1024
V4_RELEASE_SHA256 = "3daa5f97f18dd7208887dcda558194ba3714a5f5acc4459d931a62ad3657bcf8"
V4_ENTRY_SHA256 = "77ec1d5bf74e9afc33669c7e7f3a46e50ffdfc1c2e184e5b210d1544266d9399"
V4_ARCHIVE_ENTRY = "ComGu-CLI/bin/comgu.mjs"
P95_MIN_SUCCESS = 20


class SampleError(RuntimeError):
    pass


def distribution(values):
    values = sorted(v for v in values if v is not None)
    n = len(values)
    return {"n": n, "median": statistics.median(values) if n else None,
            "p95": values[math.ceil(.95 * n) - 1] if n >= P95_MIN_SUCCESS else None}


def unix_preflight(root):
    """Return an explicit environment NOT_RUN reason before any product command."""
    if sys.platform != "linux":
        return "native_linux_runner_required"
    ipc = str(root / "p" / ".comgu-control.sock")
    if len(os.fsencode(ipc)) >= 108:
        return "unix_socket_path_too_long_use_short_scratch"
    (root / "p").mkdir(mode=0o700)
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
            listener.settimeout(.25)
            listener.bind(ipc)
            listener.listen(1)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                client.settimeout(.25)
                client.connect(listener.getsockname())
                conn, _ = listener.accept()
                conn.close()
    except OSError as exc:
        return "unix_control_probe_" + errno.errorcode.get(exc.errno, "unavailable")
    return None


def profile_env(root):
    dirs = {k: root / v for k, v in {
        "HOME": "home", "XDG_CONFIG_HOME": "cfg", "XDG_CACHE_HOME": "cache",
        "XDG_DATA_HOME": "data", "XDG_STATE_HOME": "state",
        "XDG_RUNTIME_DIR": "run", "TMPDIR": "tmp"}.items()}
    for directory in dirs.values():
        directory.mkdir(mode=0o700)
    return {**{k: str(v) for k, v in dirs.items()}, "TMP": str(dirs["TMPDIR"]),
            "TEMP": str(dirs["TMPDIR"]), "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8"}


def sha256_arg(raw):
    if not re.fullmatch(r"[a-fA-F0-9]{64}", raw):
        raise argparse.ArgumentTypeError("expected a 64-digit SHA-256")
    return raw.lower()


def v4_release_entry_digest(archive):
    """Read a single regular archive member into the hash, never create archive paths."""
    count = total = 0
    digest = None
    with tarfile.open(fileobj=archive, mode="r|gz") as tar:
        for item in tar:
            count += 1
            total += item.size
            if count > 8192 or total > 512 * 1024 * 1024 or item.size < 0:
                raise SampleError("v4_release_tar_outside_bounds")
            if item.name.removeprefix("./") == V4_ARCHIVE_ENTRY:
                if digest is not None or not item.isreg() or not 1 <= item.size <= 16 * 1024 * 1024:
                    raise SampleError("v4_release_entry_ambiguous_or_invalid")
                stream = tar.extractfile(item)
                with stream:
                    # Extractfile gives a read stream; it does not write to the filesystem.
                    digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if digest is None:
        raise SampleError("v4_entry_absent_from_pinned_release_archive")
    return digest


def pinned_artifact(path, expected, label, archive_entry=False):
    """Require stable canonical regular input on runner-provided read-only filesystems."""
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as source:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise SampleError(label + "_not_a_regular_file")
        if not os.fstatvfs(fd).f_flag & os.ST_RDONLY:
            raise SampleError(label + "_must_be_on_readonly_mount")
        digest = hashlib.file_digest(source, "sha256").hexdigest()
        if digest != expected:
            raise SampleError(label + "_sha256_mismatch")
        if archive_entry:
            source.seek(0)
            if v4_release_entry_digest(source) != V4_ENTRY_SHA256:
                raise SampleError("v4_release_archive_entry_sha256_mismatch")
        return digest


def verify_inputs(args, paths):
    if args.expected_version == "4.1.7":
        if args.expected_archive_sha256 != V4_RELEASE_SHA256 or args.expected_node_entry_sha256 != V4_ENTRY_SHA256:
            raise SampleError("v4_release_known_sha256_required")
        archive = pinned_artifact(args.release_archive.resolve(strict=True), args.expected_archive_sha256,
                                  "v4_release_archive", archive_entry=True)
        entry = pinned_artifact(paths[1], args.expected_node_entry_sha256, "node_entry")
    elif args.node_entry:
        raise SampleError("only_pinned_v4_1_7_node_mode_supported")
    result = {"executable": pinned_artifact(paths[0], args.expected_cli_sha256, "executable")}
    if args.expected_version == "4.1.7":
        result.update({"release_archive": archive, "node_entry": entry})
    return result


def parse_status(raw, expected):
    """Shipped CLI itself makes the authenticated IPC request."""
    if len(raw) > MAX_JSON:
        raise SampleError("status_output_too_large")
    try:
        data = json.loads(raw)
    except (ValueError, UnicodeError):
        raise SampleError("status_invalid_json") from None
    if not isinstance(data, dict) or data.get("mode") != "cli":
        raise SampleError("status_wrong_mode")
    machine = data.get("machine")
    state = data.get("runtime")
    if not (state == "starting" and machine is None):
        if not isinstance(machine, dict) or (machine.get("name"), machine.get("id")) != expected:
            raise SampleError("status_wrong_owner")
    conn = data.get("connection")
    if (not isinstance(conn, dict) or conn.get("state") != "disconnected"
            or any(key not in conn or conn[key] is not None for key in ("publicUrl", "localUrl"))):
        raise SampleError("not_disconnected_or_unexpected_endpoint")
    if state not in ("starting", "running"):
        raise SampleError("unexpected_runtime_state")
    return state


def process_stats(leader):
    """Group membership: PGID and SID both match our new launch; known Linux procfs scope."""
    t = CLOCK()
    members = {}
    for d in PROC.iterdir():
        if not d.name.isascii() or not d.name.isdigit():
            continue
        try:
            fields = (d / "stat").read_text().rsplit(")", 1)[1].split()
            # stat fields here start at 3, which is process state.
            if int(fields[2]) != leader or int(fields[3]) != leader or fields[0] in ("Z", "X"):
                continue
            members[(int(d.name), int(fields[19]))] = int(fields[11]) + int(fields[12])
        except (OSError, ValueError, IndexError):
            continue
    return t, members


def idle_cpu_percent(before, after):
    a, pre = before
    b, post = after
    if not pre or pre.keys() != post.keys() or b <= a:
        return None
    delta = sum(post.values()) - sum(pre.values())
    return 100 * delta / os.sysconf("SC_CLK_TCK") / ((b - a) / 1e9) if delta >= 0 else None


def group_pss_bytes(leader, snapshot):
    if not snapshot[1]:
        return None
    try:
        values = {}
        for (pid, stamp) in snapshot[1]:
            rolls = (PROC / str(pid) / "smaps_rollup").read_text().splitlines()
            pss, units = next(line for line in rolls if line.startswith("Pss:")).split()[1:]
            if units != "kB":
                return None
            values[(pid, stamp)] = int(pss) * 1024
        if process_stats(leader)[1].keys() != snapshot[1].keys():
            return None
        return sum(values.values())
    except (OSError, ValueError, StopIteration):
        return None


def leader_exited(child):
    # Keep the group leader's PID reserved while inspecting/signalling the owned group.
    return os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None


def reap_group(child, wait_s):
    """Fix group identity by retaining the owned session leader until after group cleanup."""
    end = time.monotonic() + wait_s
    while wait_s and not leader_exited(child) and time.monotonic() < end:
        time.sleep(.015)
    forced = not leader_exited(child) or bool(process_stats(child.pid)[1])
    if forced:
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    # Check members before reaping the leader so there can be no PGID reuse.
    deadline = time.monotonic() + .7
    alive = process_stats(child.pid)[1]
    while alive and time.monotonic() < deadline:
        time.sleep(.015)
        alive = process_stats(child.pid)[1]
    try:
        code = child.wait(timeout=.7)
    except subprocess.TimeoutExpired:
        raise SampleError("group_leader_not_reaped_after_group_kill") from None
    if alive:
        raise SampleError("owned_process_group_still_alive")
    return code, forced


def clean_owner(child, graceful_s):
    code, forced = reap_group(child, graceful_s)
    return graceful_s > 0 and code == 0 and not forced


def run_cmd(cli, args, cwd, env, timeout):
    if timeout <= 0:
        raise subprocess.TimeoutExpired(args[0], timeout)
    deadline = time.monotonic() + timeout
    ch = subprocess.Popen([*cli, *args], cwd=cwd, env=env, start_new_session=True,
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    caps = {"stdout": 0, "stderr": 0}
    raw = bytearray()
    try:
        with selectors.DefaultSelector() as ready:
            for channel in caps:
                stream = getattr(ch, channel)
                os.set_blocking(stream.fileno(), False)
                ready.register(stream, selectors.EVENT_READ, channel)
            while ready.get_map() or not leader_exited(ch):
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise subprocess.TimeoutExpired(args[0], timeout)
                if leader_exited(ch) and process_stats(ch.pid)[1]:
                    raise SampleError("command_left_live_group_members")
                for key, _ in ready.select(min(remaining, .01)):
                    channel = key.data
                    try:
                        chunk = os.read(key.fd, min(8192, COMMAND_STREAM_CAP - caps[channel] + 1))
                    except BlockingIOError:
                        continue
                    if not chunk:
                        ready.unregister(key.fileobj)
                        continue
                    caps[channel] += len(chunk)
                    if caps[channel] > COMMAND_STREAM_CAP:
                        raise SampleError("command_" + channel + "_limit_exceeded")
                    if channel == "stdout":
                        raw.extend(chunk)
    finally:
        ch.stdout.close()
        ch.stderr.close()
        code, forced = reap_group(ch, 0)
    if forced:
        raise SampleError("command_left_live_group_members")
    return code, bytes(raw)


def setup_identity(raw, name):
    if len(raw) > MAX_JSON:
        raise SampleError("setup_output_too_large")
    try:
        data = json.loads(raw)
        machine = data["machine"]
        if (machine["name"] != name or machine["confirmed"] is not True
                or not isinstance(machine["id"], str) or not machine["id"] or data["roots"] != []):
            raise ValueError
        return (name, machine["id"])
    except (KeyError, TypeError, ValueError, UnicodeError):
        raise SampleError("setup_not_fresh_disconnected_profile") from None


def sample(cli, root, settings):
    env = profile_env(root)
    profile = root / "p"
    profile.mkdir(mode=0o700)
    # Never offer a real profile path, roots or any credentials in benchmark inputs.
    base_args = ["--profile", str(profile)]
    name = "bench-" + secrets.token_hex(6)
    try:
        code, raw = run_cmd(cli, ["setup", *base_args, "--name", name, "--json"], root, env, 5)
    except subprocess.TimeoutExpired:
        raise SampleError("profile_setup_timeout") from None
    if code:
        raise SampleError("profile_setup_failed")
    identity = setup_identity(raw, name)
    config = profile / "config.json"
    if config.exists():
        raw_config = json.loads(config.read_text())
        ui = raw_config.get("ui") if isinstance(raw_config, dict) else None
        if not isinstance(ui, dict) or ui.get("autoConnect") is not False:
            raise SampleError("unexpected_autoconnect_setting")

    start = CLOCK()
    owner = subprocess.Popen([*cli, "start", *base_args], cwd=root, env=env, start_new_session=True,
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    deadline = start + settings.timeout_ms * 1_000_000
    poll_s = settings.poll_ms / 1000
    probes = 0
    first = None
    confirmed = None
    stop_ok = False
    stage = "readiness"
    try:
        while CLOCK() < deadline:
            if leader_exited(owner):
                raise SampleError("owner_exited_before_stable_readiness")
            sent = CLOCK()
            probes += 1
            try:
                code, raw = run_cmd(cli, ["status", *base_args, "--json"], root, env,
                                    min(settings.probe_ms / 1000, (deadline - sent) / 1e9))
            except subprocess.TimeoutExpired:
                code = None
                raw = b""
            received = CLOCK()
            if received >= deadline:
                break
            state = parse_status(raw, identity) if code == 0 else None
            if state == "running":
                if first is not None:
                    confirmed = received
                    break
                first = (received, (received - sent) / 1e6)
            elif first is not None:
                raise SampleError("readiness_regressed_on_confirmation")
            time.sleep(min(poll_s, max(0.0, (deadline - CLOCK()) / 1e9)))
        if first is None or confirmed is None:
            return {"status": "FAIL", "reason": "readiness_timeout", "status_probes": probes}
        stage = "idle"
        pre = process_stats(owner.pid)
        time.sleep(settings.idle_ms / 1000)
        end = process_stats(owner.pid)
        if leader_exited(owner):
            raise SampleError("owner_exited_during_idle")
        stage = "stop"
        pss = group_pss_bytes(owner.pid, end)
        code, _ = run_cmd(cli, ["stop", *base_args], root, env, 2)
        if code:
            raise SampleError("authenticated_stop_failed")
        stop_ok = True
        return {"status": "PASS", "status_probes": probes,
                "spawn_to_first_authenticated_ready_ms": (first[0] - start) / 1e6,
                "spawn_to_stable_auth_ready_confirmation_ms": (confirmed - start) / 1e6,
                "first_success_status_cli_call_ms": first[1],
                "idle_observation_ms": (end[0] - pre[0]) / 1e6,
                "idle_process_group_cpu_percent": idle_cpu_percent(pre, end),
                "idle_process_group_pss_bytes": pss,
                "idle_observed_group_process_count": len(end[1]) if end[1] else None}
    except subprocess.TimeoutExpired:
        raise SampleError(stage + "_call_timeout") from None
    finally:
        clean = clean_owner(owner, 3 if stop_ok else 0)
        if stop_ok and not clean:
            raise SampleError("owner_did_not_stop_cleanly")


def host_info():
    def value(path, key, separator):
        try:
            return next(line.split(separator, 1)[1].strip().strip('"')
                        for line in Path(path).read_text().splitlines() if line.split(separator, 1)[0].strip() == key)
        except (OSError, StopIteration, IndexError):
            return None
    return {"system": platform.system(), "kernel": platform.release(),
            "machine": platform.machine(), "logical_cpus": os.cpu_count(),
            "effective_cpus": len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else None,
            "os_release": value("/etc/os-release", "PRETTY_NAME", "="),
            "cpu_model": value("/proc/cpuinfo", "model name", ":"),
            "memtotal_reported": value("/proc/meminfo", "MemTotal", ":"),
            "python": platform.python_version()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True, help="trusted native CLI or absolute Node executable")
    parser.add_argument("--node-entry", type=Path, help="trusted absolute release bin/comgu.mjs for v4")
    parser.add_argument("--expected-cli-sha256", type=sha256_arg, required=True)
    parser.add_argument("--expected-node-entry-sha256", type=sha256_arg)
    parser.add_argument("--release-archive", type=Path)
    parser.add_argument("--expected-archive-sha256", type=sha256_arg)
    parser.add_argument("--expected-version", required=True)
    parser.add_argument("--scratch", type=Path, required=True, help="existing runner scratch directory, not a profile")
    parser.add_argument("--runs", type=int, default=20)
    parser.add_argument("--poll-ms", type=int, default=100)
    parser.add_argument("--timeout-ms", type=int, default=4000)
    parser.add_argument("--probe-ms", type=int, default=1000)
    parser.add_argument("--idle-ms", type=int, default=1000)
    args = parser.parse_args()
    if not 1 <= args.runs <= 100 or not 20 <= args.poll_ms <= 500 or not 200 <= args.timeout_ms <= 10000:
        parser.error("runs 1..100, poll-ms 20..500, timeout-ms 200..10000")
    if not 100 <= args.idle_ms <= 10000 or not 25 <= args.probe_ms <= args.timeout_ms:
        parser.error("idle-ms 100..10000 and probe-ms 25..timeout-ms")
    v4_options = (args.node_entry, args.expected_node_entry_sha256, args.release_archive, args.expected_archive_sha256)
    if args.expected_version == "4.1.7" and not all(v4_options):
        parser.error("v4.1.7 requires Node entry, release archive, and each trusted SHA-256")
    if args.expected_version != "4.1.7" and any(v4_options):
        parser.error("node/archive mode is only supported for pinned v4.1.7")
    entered_paths = [args.cli] + ([args.node_entry, args.release_archive] if args.node_entry else [])
    if any(not p.is_absolute() or not p.is_file() for p in entered_paths):
        parser.error("absolute existing trusted executable/entrypoint/archive files required")
    paths = [p.resolve(strict=True) for p in entered_paths]
    cli = [str(p) for p in paths[:2]]
    samples = []
    report = {"format": "comgu-cli-disconnected-readiness-v1", "status": "NOT_RUN",
              "expected_version": args.expected_version, "planned_runs": args.runs,
              "host": host_info(),
              "settings": {k: getattr(args, k) for k in ("poll_ms", "timeout_ms", "probe_ms", "idle_ms")},
              "samples": samples}
    with tempfile.TemporaryDirectory(prefix="cg-", dir=args.scratch.resolve(strict=True)) as d:
        root = Path(d)
        skipped = unix_preflight(root)
        if skipped:
            report["reason"] = skipped
        else:
            try:
                report["verified_artifact_sha256"] = verify_inputs(args, paths)
                guard = root / "version"
                guard.mkdir(mode=0o700)
                code, version = run_cmd(cli, ["version", "--profile", str(guard / "p")],
                                        guard, profile_env(guard), 3)
                if code or version.strip() != args.expected_version.encode("utf-8"):
                    raise SampleError("wrong_cli_version")
                report["version"] = args.expected_version
            except (SampleError, OSError, tarfile.TarError, subprocess.TimeoutExpired) as exc:
                report["status"] = "FAIL"
                report["reason"] = str(exc) if isinstance(exc, SampleError) else "version_check_unavailable"
            else:
                for i in range(args.runs):
                    with tempfile.TemporaryDirectory(prefix="cg-", dir=args.scratch.resolve(strict=True)) as sd:
                        try:
                            item = sample(cli, Path(sd), args)
                        except (SampleError, ValueError, OSError, subprocess.TimeoutExpired) as exc:
                            item = {"status": "FAIL", "reason": str(exc) if isinstance(exc, SampleError)
                                    else type(exc).__name__}
                        samples.append(item)
                    # Do not repeat timeout/incorrect configuration or a possible cleanup failure.
                    if item["status"] != "PASS":
                        break
                report["status"] = "PASS" if all(s["status"] == "PASS" for s in samples) else "FAIL"
    report["attempted_runs"] = len(samples)
    report["successful_runs"] = sum(r["status"] == "PASS" for r in samples)
    report["timeout_count"] = sum("timeout" in r.get("reason", "") for r in samples)
    report["unattempted_runs"] = args.runs - len(samples)
    report["statistics"] = {key: distribution(r.get(key) for r in samples if r["status"] == "PASS")
                            for key in ("spawn_to_first_authenticated_ready_ms",
                                        "spawn_to_stable_auth_ready_confirmation_ms",
                                        "first_success_status_cli_call_ms",
                                        "idle_process_group_cpu_percent", "idle_process_group_pss_bytes")}
    print(json.dumps(report, indent=2))
    return 1 if report["status"] == "FAIL" else 0


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: signal.raise_signal(signal.SIGINT))
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
