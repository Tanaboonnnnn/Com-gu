"""Acquire and verify the exact previously witnessed private Noble build package set.

This compile prerequisite uses only official stock download-only, never dpkg or
archive extraction. Its downloaded files remain in disposable runner scratch.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import select
import signal
import stat
import subprocess


class Refused(ValueError):
    """Fixed diagnostic; never print a package URI or local filename."""


_EXPECTED_PLAN = "c41d33eb4a3ea11d828a3db7c3b9275c25cd6eeaf80af1b5a8b9224e38bbeca1"
_COUNT = 425
_TOTAL_BYTES = 180552624
_PACKAGE_CAP = 128 * 1024 * 1024
_WITNESS_EXTRA_CAP = 16
_MIN_SCRATCH_FREE = 1024 * 1024 * 1024
_APT_BANNER = b"apt 2.8.4 (amd64)"
_APT_DPKG_VERSION = b"2.8.4ubuntu0.1"
_ERR_FAMILIES = ((b" 404 ", "HTTP_404"), (b" 403 ", "HTTP_403"),
                 (b"permission denied", "ACCESS"), (b"file size limit exceeded", "FSIZE"),
                 (b"could not be authenticated", "AUTH"), (b"hash sum mismatch", "HASH"),
                 (b"temporary failure resolving", "DNS"))
_NAME = re.compile(r"[a-z0-9][a-z0-9A-Z.+%~_-]{0,251}\.deb")
_HEX = re.compile(r"[0-9a-f]{64}")
_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC
_DIR_FLAGS = _FLAGS | os.O_DIRECTORY
_SEEDS = ("libwebkit2gtk-4.1-dev", "libjavascriptcoregtk-4.1-dev", "libgtk-3-dev",
          "libcairo2-dev", "libglib2.0-dev", "libsoup-3.0-dev")


def need(ok, why):
    if not ok:
        raise Refused(why)


def identity(st):
    return (st.st_dev, st.st_ino, st.st_mode, st.st_nlink, st.st_uid, st.st_gid, st.st_size,
            st.st_mtime_ns, st.st_ctime_ns)


def read_entries(fd, cap, overflow="ARCHIVE_ENTRY_COUNT"):
    entries = {}
    with os.scandir(fd) as stream:
        for item in stream:
            need(len(entries) < cap, overflow)
            entries[item.name] = item.stat(follow_symlinks=False)
    return entries


def verify_archives(path, expected, *, supplement_fd=None):
    """Verify primary package bookkeeping or the retained base-files witness."""
    supplemental = supplement_fd is not None
    need((len(expected) == 1 if supplemental else 0 < len(expected) <= _COUNT), "EXPECTED_SET")
    before = path.lstat()
    uid = os.geteuid()
    need(stat.S_ISDIR(before.st_mode) and before.st_uid == uid and
         stat.S_IMODE(before.st_mode) == 0o700, "ARCHIVE_DIRECTORY")
    directory = os.dup(supplement_fd) if supplemental else os.open(path, _DIR_FLAGS)
    try:
        need(identity(before) == identity(os.fstat(directory)), "ARCHIVE_DIRECTORY_DRIFT")
        if supplemental:
            entries = read_entries(directory, len(expected) + _WITNESS_EXTRA_CAP + 2,
                                   "ROOT_WITNESS_FILE_COUNT")
            extra = set(entries) - expected.keys() - {"lock", "partial"}
            need(all(_NAME.fullmatch(name) is not None for name in extra), "ROOT_WITNESS_FILE_SET")
            for name in extra:
                entry = entries[name]
                need(stat.S_ISREG(entry.st_mode) and entry.st_uid == uid and entry.st_nlink == 1 and
                     not entry.st_mode & 0o022 and 0 < entry.st_size <= _PACKAGE_CAP,
                     "ROOT_WITNESS_DEPENDENCY_PROFILE")
        else:
            entries = read_entries(directory, len(expected) + 2)
            need(set(entries) - {"lock", "partial"} == expected.keys(), "ARCHIVE_SET")
        if "lock" in entries:
            locked = entries["lock"]
            need(stat.S_ISREG(locked.st_mode) and locked.st_uid == uid and locked.st_nlink == 1 and
                 locked.st_size == 0 and stat.S_IMODE(locked.st_mode) in (0o600, 0o640), "ARCHIVE_LOCK")
        partial = entries.get("partial")
        if partial is not None:
            need(stat.S_ISDIR(partial.st_mode) and partial.st_uid == uid and
                 stat.S_IMODE(partial.st_mode) == 0o700, "ARCHIVE_PARTIAL_DIRECTORY")
            child = os.open("partial", _DIR_FLAGS, dir_fd=directory)
            try:
                need(identity(partial) == identity(os.fstat(child)) and not read_entries(child, 0),
                     "ARCHIVE_PARTIAL_NOT_EMPTY")
            finally:
                os.close(child)

        observed = []
        for name, (size, digest) in sorted(expected.items()):
            need(_NAME.fullmatch(name) is not None and type(size) is int and 0 < size <= _PACKAGE_CAP and
                 _HEX.fullmatch(digest) is not None, "EXPECTED_PAYLOAD")
            entry = entries[name]
            need(stat.S_ISREG(entry.st_mode) and entry.st_uid == uid and entry.st_nlink == 1 and
                 not entry.st_mode & 0o022 and entry.st_size == size, "PAYLOAD_PROFILE")
            fd = os.open(name, _FLAGS | os.O_NONBLOCK, dir_fd=directory)
            with os.fdopen(fd, "rb") as stream:
                need(identity(entry) == identity(os.fstat(stream.fileno())), "PAYLOAD_IDENTITY")
                count = 0
                actual = hashlib.sha256()
                while chunk := stream.read(min(1024 * 1024, size + 1 - count)):
                    count += len(chunk)
                    need(count <= size, "PAYLOAD_SIZE")
                    actual.update(chunk)
                need(count == size and actual.hexdigest() == digest, "PAYLOAD_SHA256")
                need(identity(entry) == identity(os.fstat(stream.fileno())) ==
                     identity(os.stat(name, dir_fd=directory, follow_symlinks=False)), "PAYLOAD_DRIFT")
            observed.append([name, count, actual.hexdigest()])

        if partial is not None:
            need(identity(partial) == identity(os.stat("partial", dir_fd=directory, follow_symlinks=False)),
                 "ARCHIVE_PARTIAL_DRIFT")
        if "lock" in entries:
            need(identity(entries["lock"]) == identity(os.stat("lock", dir_fd=directory, follow_symlinks=False)),
                 "ARCHIVE_LOCK_DRIFT")
        need(identity(before) == identity(os.fstat(directory)) == identity(path.lstat()),
             "ARCHIVE_DIRECTORY_DRIFT")
    finally:
        os.close(directory)
    encoded = json.dumps(observed, separators=(",", ":")).encode("ascii")
    return len(observed), sum(row[1] for row in observed), hashlib.sha256(encoded).hexdigest()


def check_private_locks(root, *, absent=False):
    # With no Print-URIs stock Apt locks the directory containing Dir::State::status.
    for name in ("lock", "lock-frontend"):
        try:
            item = (root / name).lstat()
        except FileNotFoundError:
            continue
        need(not absent and stat.S_ISREG(item.st_mode) and item.st_uid == os.geteuid() and
             item.st_nlink == 1 and item.st_size == 0 and stat.S_IMODE(item.st_mode) in (0o600, 0o640),
             "ACQUISITION_PRIVATE_LOCK_PROFILE")


def bounded_stock_stdout(timeout, command, env, why, *, budget="5s"):
    with subprocess.Popen([timeout, "--kill-after=2s", budget, *command], env=env,
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as probe:
        data = probe.stdout.read(4097)
        if len(data) > 4096:
            probe.kill()
            raise Refused(why + "_OUTPUT_CAP")
        status = probe.wait()
        # GNU timeout uses 124 for expiry and 128 + signal for a signalled child.
        if status == 124:
            raise Refused(why + "_TIMEOUT")
        if status < 0 or 128 < status < 128 + signal.NSIG:
            raise Refused(f"{why}_SIGNAL_{-status if status < 0 else status - 128}")
        need(status == 0, f"{why}_EXIT_{status}")
        return data


def attest_apt(apt, timeout, protected, env):
    need(apt == Path("/usr/bin/apt-get"), "ACQUISITION_APT_CANONICAL_FILE")
    dpkg_query = protected(Path("/usr/bin/dpkg-query"))
    admin_status = Path("/var/lib/dpkg/status")
    need(protected(admin_status) == admin_status, "ACQUISITION_APT_PACKAGE_STATUS_PATH")
    before = identity(apt.lstat())
    fmt = r"${Package}|${Version}|${Architecture}|${db:Status-Eflag}|${db:Status-Status}\n"
    query = [dpkg_query, "--admindir=/var/lib/dpkg", "--no-pager"]
    packages = bounded_stock_stdout(timeout, [*query, "-W", "-f=" + fmt, "apt:amd64", "libapt-pkg6.0t64:amd64"],
                                    env, "ACQUISITION_APT_PACKAGE_TUPLE")
    expected = {name + b"|" + _APT_DPKG_VERSION + b"|amd64|ok|installed"
                for name in (b"apt", b"libapt-pkg6.0t64")}
    rows = packages.splitlines()
    need(len(rows) == 2 and set(rows) == expected, "ACQUISITION_APT_PACKAGE_TUPLE_MISMATCH")
    # -S scans installed package file lists. A cold hosted runner can spend
    # the entire five-second budget here even when the status query is fast.
    owner = bounded_stock_stdout(timeout, [*query, "-S", "--", str(apt)], env,
                                 "ACQUISITION_APT_PACKAGE_OWNER", budget="20s")
    need(owner in (b"apt: /usr/bin/apt-get\n", b"apt:amd64: /usr/bin/apt-get\n"),
         "ACQUISITION_APT_PACKAGE_OWNER_MISMATCH")
    banner = bounded_stock_stdout(timeout, [apt, "--version"], env, "ACQUISITION_APT_BINARY_BANNER")
    need(banner.splitlines()[:1] == [_APT_BANNER], "ACQUISITION_APT_BINARY_BANNER_MISMATCH")
    need(before == identity(apt.lstat()), "ACQUISITION_APT_IDENTITY")
    print("NOBLE_BASE_ACQUISITION_APT_ATTESTED package_version=2.8.4ubuntu0.1 "
          "banner_version=2.8.4 architecture=amd64 owner=apt payload=NOT_RUN", flush=True)
    return before


def acquire(root, env, admitted, plan_sha, freeze, signed_receipt, check_empty, protected):
    """Run one stock no-install transfer, only after rechecking the signed proof."""
    need(plan_sha == _EXPECTED_PLAN and len(admitted.archives) == _COUNT and
         sum(record.size for record in admitted.archives) == _TOTAL_BYTES, "PINNED_ACQUISITION_PLAN")
    expected = {a.cache_name: (a.size, a.sha256) for a in admitted.archives}
    need(len(expected) == _COUNT, "PINNED_ACQUISITION_CACHE_NAMES")
    space = os.statvfs(root)
    need(space.f_bavail * space.f_frsize >= _MIN_SCRATCH_FREE, "ACQUISITION_SCRATCH_SPACE")
    apt = protected(Path("/usr/bin/apt-get"))
    timeout = protected(Path("/usr/bin/timeout"))
    prlimit = protected(Path("/usr/bin/prlimit"))
    need(env == {"APT_CONFIG": str(root / "apt.conf"), "HOME": str(root),
                 "PATH": "/usr/bin:/bin", "LC_ALL": "C"} and os.geteuid() != 0, "ACQUISITION_ENV")
    apt_file = attest_apt(apt, timeout, protected, env)

    archive_limit = max(size for size, _ in expected.values())
    need(type(archive_limit) is int and 0 < archive_limit <= _PACKAGE_CAP, "EXPECTED_PAYLOAD_LIMIT")
    check_empty(root / "archives")
    check_private_locks(root, absent=True)
    need(freeze(root) == signed_receipt, "ACQUISITION_FREEZE_BEFORE")
    need(apt_file == identity(apt.lstat()), "ACQUISITION_APT_IDENTITY")
    # Only stock Apt interprets its own approved target metadata. No package files
    # are opened by a dpkg or decompressor command in this acquisition-only phase.
    result = subprocess.run(
        [timeout, "--kill-after=3s", "420s", prlimit, f"--fsize={archive_limit}:{archive_limit}",
         "--", apt, "--download-only", "--no-remove", "--no-install-recommends",
         "--assume-yes", "install", *_SEEDS],
        env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    need(result.returncode == 0, "ACQUISITION_STOCK_DOWNLOAD_ONLY")
    check_private_locks(root)
    need(freeze(root) == signed_receipt, "ACQUISITION_FREEZE_AFTER_DOWNLOAD")
    count, total, fingerprint = verify_archives(root / "archives", expected)
    need(count == _COUNT and total == _TOTAL_BYTES and freeze(root) == signed_receipt,
         "ACQUISITION_FINAL_PROOF")
    return count, total, fingerprint


def base_files_expected(archive):
    name = "base-files_13ubuntu10_amd64.deb"
    uri = "https://archive.ubuntu.com/ubuntu/pool/main/b/base-files/" + name
    choice = archive.choice
    need((choice.name, choice.version, choice.architecture, choice.suite, choice.component) ==
         ("base-files", "13ubuntu10", "amd64", "noble", "main") and archive.cache_name == name and
         archive.uri == uri and type(archive.size) is int and 0 < archive.size <= 128 * 1024 and
         type(archive.sha256) is str and _HEX.fullmatch(archive.sha256) is not None, "ROOT_WITNESS_PAYLOAD_EXPECTED")
    return {name: (archive.size, archive.sha256)}


def exit_family(code):
    if code in (100, 124, 125, 137):
        return f"EXIT_{code}"
    return "SIGNAL_XFSZ" if code == -signal.SIGXFSZ else ("OTHER_SIGNAL" if code < 0 else "OTHER_EXIT")


def stderr_family(data, overflow):
    if overflow:
        return "CAPTURE_LIMIT"
    lowered = data.lower()
    found = [family for phrase, family in _ERR_FAMILIES if phrase in lowered]
    if found:
        return found[0] if len(found) == 1 else "MULTIPLE"
    return "UNCLASSIFIED" if data.strip() else "EMPTY"


def run_witness(argv, env):
    data, overflow = bytearray(), False
    with subprocess.Popen(argv, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as child:
        pipe = child.stderr.fileno()
        os.set_blocking(pipe, False)
        io = select.poll()
        io.register(pipe, select.POLLIN)
        while True:
            active = child.poll() is None
            if not active:
                if overflow or not io.poll(0):
                    break
            elif not io.poll(200):
                continue
            try:
                block = os.read(pipe, 4096)
            except BlockingIOError:
                continue
            if not block:
                break
            room = 8192 - len(data)
            data.extend(block[:room])
            overflow |= len(block) > room
        return child.wait(), stderr_family(data, overflow)


def acquire_base_files(root, env, archive, freeze, signed_receipt, protected):
    """Get one frozen Noble base-files data witness, separate from the 425."""
    expected = base_files_expected(archive)
    need(env == {"APT_CONFIG": str(root / "apt.conf"), "HOME": str(root),
                 "PATH": "/usr/bin:/bin", "LC_ALL": "C"} and os.geteuid() != 0, "ROOT_WITNESS_ENV")
    apt = protected(Path("/usr/bin/apt-get"))
    timeout = protected(Path("/usr/bin/timeout"))
    prlimit = protected(Path("/usr/bin/prlimit"))
    apt_file = attest_apt(apt, timeout, protected, env)
    witness = root / "alias-witness"
    witness.mkdir(mode=0o700)
    st = witness.lstat()
    need(witness.resolve(strict=True) == witness and stat.S_ISDIR(st.st_mode) and
         stat.S_IMODE(st.st_mode) == 0o700 and st.st_uid == os.geteuid(), "ROOT_WITNESS_DIRECTORY")
    witness_fd = os.open(witness, _DIR_FLAGS)
    try:
        need(identity(st) == identity(os.fstat(witness_fd)) and not read_entries(witness_fd, 0) and
             freeze(root) == signed_receipt and apt_file == identity(apt.lstat()),
             "ROOT_WITNESS_BEFORE_DOWNLOAD")
        # Same stock download-only transfer as the primary set, redirected to the
        # private witness directory; dependency payloads stay unused scratch.
        code, family = run_witness(
            [timeout, "--kill-after=3s", "120s", prlimit, f"--fsize={_PACKAGE_CAP}:{_PACKAGE_CAP}",
             "--", apt, "-o", f"Dir::Cache::archives={witness}", "--download-only", "--no-remove",
             "--no-install-recommends", "--assume-yes", "install", "base-files:amd64=13ubuntu10"], env)
        if code:
            print(f"NOBLE_BASE_FILES_DOWNLOAD_REFUSED {exit_family(code)} {family}", flush=True)
        need(code == 0, "ROOT_WITNESS_STOCK_DOWNLOAD")
        after = os.fstat(witness_fd)
        need((st.st_dev, st.st_ino, st.st_mode, st.st_uid) ==
             (after.st_dev, after.st_ino, after.st_mode, after.st_uid) and
             identity(after) == identity(witness.lstat()) and freeze(root) == signed_receipt and
             apt_file == identity(apt.lstat()), "ROOT_WITNESS_AFTER_DOWNLOAD")
        count, size, _ = verify_archives(witness, expected, supplement_fd=witness_fd)
        need(count == 1 and size == archive.size and
             identity(after) == identity(os.fstat(witness_fd)) == identity(witness.lstat()) and
             freeze(root) == signed_receipt and apt_file == identity(apt.lstat()), "ROOT_WITNESS_PAYLOAD_FINAL")
        print(f"NOBLE_BASE_FILES_WITNESS supplemental_packages=1 bytes={size} "
              f"sha256={archive.sha256} source=noble-main-amd64 install=NOT_RUN", flush=True)
    finally:
        os.close(witness_fd)
