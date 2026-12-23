"""Materialize the verified Noble build-input projection into a private sysroot
and build a private dpkg admindir from the same verified archives.

No sudo, no apt, no package installation, no execution of built or packaged
binaries. Every archive byte is re-verified against the layout receipt before
its control/data tar is read. Refusal is final; nothing falls back to host
headers, host libraries or host dpkg metadata.
"""
import hashlib
import json
import os
from pathlib import Path
import posixpath
import re
import stat
import subprocess
import sys
import tarfile
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import sysroot_layout as layout


class Refused(Exception):
    pass


def need(ok, code):
    if not ok:
        raise Refused(code)


HASH = re.compile(r"[0-9a-f]{64}")
LEAF = re.compile(r"[a-z0-9][a-z0-9A-Z.+%~_-]{0,251}\.deb")
NAME = re.compile(r"[a-z0-9][a-z0-9+.-]{1,63}")
VERSION = re.compile(r"[0-9][0-9A-Za-z.+:~-]{0,127}")
ARCH = ("amd64", "all")
COMPONENT = ("main", "universe")
LOCATIONS = ("archives", "alias-witness")
SCHEMA = "comgu-noble-layout-receipt-v1"
MAX_RECEIPT = 512 * 1024
MAX_CONTROL = 64 * 1024
MAX_CONTROL_TAR = 16 * 1024 * 1024
MAX_SHLIBS = 8 * 1024 * 1024
MAX_LIST = 8 * 1024 * 1024
MAX_STATUS = 8 * 1024 * 1024
MAX_TAR = layout._RAW_TAR_CAP
MAX_MEMBER = layout._MAX_MEMBER_BYTES
MAX_HEADERS = 200000
MAX_PER_PACKAGE_HEADERS = 30000
MAX_INFO_FILES = 4096
BASE_DIRS = (
    "usr",
    "usr/include",
    "usr/lib",
    f"usr/lib/{layout._ARCH}",
    "usr/lib64",
    "usr/share",
    "usr/share/pkgconfig",
    "usr/lib/pkgconfig",
)


def load_receipt(path):
    st = path.lstat()
    need(
        stat.S_ISREG(st.st_mode)
        and st.st_uid == os.geteuid()
        and st.st_nlink == 1
        and 0 < st.st_size <= MAX_RECEIPT
        and stat.S_IMODE(st.st_mode) == 0o600,
        "LAYOUT_RECEIPT_SHAPE",
    )
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        raw = stream.read(MAX_RECEIPT + 1)
    need(len(raw) == st.st_size and len(raw) <= MAX_RECEIPT, "LAYOUT_RECEIPT_BYTES")
    data = json.loads(raw)
    need(
        type(data) is dict
        and set(data)
        == {
            "schema",
            "layout_sha256",
            "raw_tar_bytes",
            "header_blocks",
            "projected",
            "primary_packages",
            "supplemental_root_packages",
            "payload_set_sha256",
            "manifest_sha256",
            "archives",
        },
        "LAYOUT_RECEIPT_FIELDS",
    )
    need(
        data["schema"] == SCHEMA
        and type(data["layout_sha256"]) is str
        and HASH.fullmatch(data["layout_sha256"]) is not None
        and type(data["payload_set_sha256"]) is str
        and HASH.fullmatch(data["payload_set_sha256"]) is not None
        and type(data["manifest_sha256"]) is str
        and HASH.fullmatch(data["manifest_sha256"]) is not None,
        "LAYOUT_RECEIPT_IDENTITY",
    )
    need(
        type(data["raw_tar_bytes"]) is int
        and 0 < data["raw_tar_bytes"] <= 3 * 1024 * 1024 * 1024
        and type(data["header_blocks"]) is int
        and 0 < data["header_blocks"] <= MAX_HEADERS
        and type(data["projected"]) is int
        and 0 < data["projected"] <= 24000,
        "LAYOUT_RECEIPT_COUNTS",
    )
    need(
        data["primary_packages"] == 425
        and data["supplemental_root_packages"] in (0, 1),
        "LAYOUT_RECEIPT_PACKAGES",
    )
    archives = data["archives"]
    need(
        type(archives) is list
        and len(archives) == 425 + data["supplemental_root_packages"],
        "LAYOUT_RECEIPT_ARCHIVES",
    )
    seen = set()
    witness = 0
    for entry in archives:
        need(
            type(entry) is dict
            and set(entry)
            == {
                "package",
                "version",
                "architecture",
                "component",
                "cache_name",
                "size",
                "sha256",
                "location",
            },
            "LAYOUT_RECEIPT_ARCHIVE_FIELDS",
        )
        need(
            type(entry["package"]) is str
            and NAME.fullmatch(entry["package"]) is not None
            and entry["package"] not in seen,
            "LAYOUT_RECEIPT_ARCHIVE_NAME",
        )
        seen.add(entry["package"])
        need(
            type(entry["version"]) is str
            and VERSION.fullmatch(entry["version"]) is not None
            and entry["architecture"] in ARCH
            and entry["component"] in COMPONENT,
            "LAYOUT_RECEIPT_ARCHIVE_VERSION",
        )
        need(
            type(entry["cache_name"]) is str
            and LEAF.fullmatch(entry["cache_name"]) is not None
            and type(entry["size"]) is int
            and 0 < entry["size"] <= 128 * 1024 * 1024
            and type(entry["sha256"]) is str
            and HASH.fullmatch(entry["sha256"]) is not None,
            "LAYOUT_RECEIPT_ARCHIVE_BYTES",
        )
        need(entry["location"] in LOCATIONS, "LAYOUT_RECEIPT_ARCHIVE_LOCATION")
        if entry["location"] == "alias-witness":
            witness += 1
            need(entry["package"] == "base-files", "LAYOUT_RECEIPT_WITNESS")
    need(witness == data["supplemental_root_packages"], "LAYOUT_RECEIPT_WITNESS_COUNT")
    return data


class Stream:
    def __init__(self, stream, cap):
        self.stream = stream
        self.cap = cap
        self.used = 0

    def read(self, count):
        need(0 <= count and self.used + count <= self.cap, "TAR_STREAM_CAP")
        data = self.stream.read(count)
        need(len(data) == count, "TAR_STREAM_SHORT")
        self.used += count
        return data

    def skip(self, count):
        while count:
            chunk = min(count, 1024 * 1024)
            self.read(chunk)
            count -= chunk

    def drain(self):
        while True:
            chunk = self.stream.read(1024 * 1024)
            if not chunk:
                return
            self.used += len(chunk)
            need(self.used <= self.cap, "TAR_STREAM_CAP")


def raw_member_name(raw, directory):
    try:
        return layout.member_name(raw, directory)
    except layout.Refused as error:
        raise Refused(str(error)) from None


def control_member_name(raw, directory):
    if directory and raw in (".", "./"):
        return None
    need(bool(raw) and not raw.startswith("/"), "TAR_MEMBER_NAME")
    name = raw.removeprefix("./")
    if directory:
        name = name.removesuffix("/")
    need(name and not name.startswith(("/", "./")) and len(name) <= 512, "TAR_MEMBER_NAME")
    return name


def tar_members(stream, headers_cap, on_member):
    used = 0
    pending = {}
    while True:
        need(used < headers_cap, "TAR_HEADER_COUNT")
        block = stream.read(512)
        used += 1
        if block == layout._ZERO_BLOCK:
            need(not pending, "TAR_TERMINATOR")
            second = stream.read(512)
            used += 1
            need(second == layout._ZERO_BLOCK, "TAR_TERMINATOR")
            stream.drain()
            return used
        need(block[257:265] == tarfile.GNU_MAGIC, "TAR_MAGIC")
        kind = block[156:157]
        need(
            kind
            in layout._DATA_TYPES
            + layout._LINK_TYPES
            + layout._GNU_TYPES
            + (tarfile.DIRTYPE,),
            "TAR_TYPE",
        )
        try:
            item = tarfile.TarInfo.frombuf(block, "utf-8", "surrogateescape")
        except (ValueError, tarfile.HeaderError):
            raise Refused("TAR_HEADER_FORMAT") from None
        need(item.type == kind, "TAR_CANONICAL_TYPE")
        padded = ((item.size + 511) // 512) * 512
        need(0 <= item.size <= MAX_MEMBER, "TAR_MEMBER_SIZE")
        name, link = layout.field(block[:100]), layout.field(block[157:257])
        if kind in layout._GNU_TYPES:
            need(
                name == "././@LongLink"
                and not link
                and kind not in pending
                and 101 < item.size <= 513,
                "TAR_NAME_EXTENSION",
            )
            extension = stream.read(item.size)
            need(
                extension.endswith(b"\0") and b"\0" not in extension[:-1],
                "TAR_NAME_EXTENSION",
            )
            pending[kind] = extension[:-1].decode("utf-8", "surrogateescape")
            stream.skip(padded - item.size)
            continue
        linked = kind in layout._LINK_TYPES
        directory = kind == tarfile.DIRTYPE
        need(kind in layout._DATA_TYPES or item.size == 0, "TAR_NONFILE_SIZE")
        need(
            (linked and link)
            or (not linked and not link and tarfile.GNUTYPE_LONGLINK not in pending),
            "TAR_MEMBER_LINK",
        )
        name = pending.pop(tarfile.GNUTYPE_LONGNAME, name)
        link = pending.pop(tarfile.GNUTYPE_LONGLINK, link)
        on_member(kind, name, link, item.mode & 0o777, item.size, stream)
        stream.skip(padded - item.size)


def parse_control(raw):
    need(0 < len(raw) <= MAX_CONTROL and b"\0" not in raw, "CONTROL_TEXT")
    try:
        text = raw.decode("utf-8")
    except UnicodeError:
        raise Refused("CONTROL_TEXT") from None
    fields = {}
    key = None
    for line in text.split("\n"):
        if not line:
            continue
        if line[0] in " \t":
            need(key is not None, "CONTROL_CONTINUATION")
            continue
        name, sep, value = line.partition(":")
        need(sep == ":" and bool(name) and name not in fields, "CONTROL_FIELD")
        fields[name] = value.strip()
        key = name
    return fields


def materialized_target(sysroot, dst, raw_target):
    try:
        absolute, parts = layout.link_parts(raw_target)
    except layout.Refused as error:
        raise Refused(str(error)) from None
    if not absolute:
        return raw_target
    stack = []
    for part in parts:
        if part == ".":
            continue
        if part == "..":
            need(bool(stack), "LINK_TARGET_ESCAPE")
            stack.pop()
            continue
        stack.append(part)
    need(bool(stack), "LINK_TARGET_ROOT")
    mapped = layout.candidate_location("/".join(stack), layout._BASE_ALIASES)
    rel = dst.relative_to(sysroot).as_posix()
    return posixpath.relpath(mapped, posixpath.dirname(rel) or ".")


def ensure_parent(sysroot, dst):
    rel = dst.relative_to(sysroot)
    current = sysroot
    for part in rel.parts[:-1]:
        current = current / part
        try:
            st = current.lstat()
        except FileNotFoundError:
            os.mkdir(current, 0o755)
            continue
        need(stat.S_ISDIR(st.st_mode) and not stat.S_ISLNK(st.st_mode), "SYSROOT_PARENT")


def make_dir(sysroot, dst):
    ensure_parent(sysroot, dst)
    try:
        st = dst.lstat()
    except FileNotFoundError:
        os.mkdir(dst, 0o755)
        return 1
    need(stat.S_ISDIR(st.st_mode) and not stat.S_ISLNK(st.st_mode), "SYSROOT_COLLISION")
    return 0


def write_member(sysroot, dst, stream, size, mode):
    ensure_parent(sysroot, dst)
    need(not dst.exists() and not dst.is_symlink(), "SYSROOT_COLLISION")
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC
    fd = os.open(dst, flags, 0o755 if mode & 0o111 else 0o644)
    try:
        left = size
        while left:
            chunk = stream.read(min(left, 1024 * 1024))
            left -= len(chunk)
            view = memoryview(chunk)
            while view:
                written = os.write(fd, view)
                need(written > 0, "SYSROOT_WRITE")
                view = view[written:]
    finally:
        os.close(fd)


def make_symlink(sysroot, dst, raw_target):
    ensure_parent(sysroot, dst)
    need(not dst.exists() and not dst.is_symlink(), "SYSROOT_COLLISION")
    os.symlink(materialized_target(sysroot, dst, raw_target), dst)


def make_hardlink(sysroot, dst, src):
    ensure_parent(sysroot, dst)
    need(not dst.exists() and not dst.is_symlink(), "SYSROOT_COLLISION")
    st = src.lstat()
    need(stat.S_ISREG(st.st_mode) and not stat.S_ISLNK(st.st_mode), "SYSROOT_HARDLINK_TARGET")
    os.link(src, dst)


def write_info(admindir, entry, kind, data):
    need(len(data) <= MAX_LIST, "INFO_MEMBER_CAP")
    info = admindir / "info"
    for name in (
        f"{entry['package']}.{kind}",
        f"{entry['package']}:{entry['architecture']}.{kind}",
    ):
        path = info / name
        fd = os.open(
            path,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC,
            0o600,
        )
        try:
            view = memoryview(data)
            while view:
                written = os.write(fd, view)
                need(written > 0, "INFO_WRITE")
                view = view[written:]
        finally:
            os.close(fd)


def list_payload(list_lines):
    if not list_lines:
        return b""
    return ("\n".join(list_lines) + "\n").encode("utf-8")


def status_stanza(entry, fields):
    lines = [
        f"Package: {entry['package']}",
        "Status: install ok installed",
        f"Architecture: {entry['architecture']}",
        f"Version: {entry['version']}",
    ]
    multi = fields.get("Multi-Arch")
    if multi in ("same", "foreign", "allowed", "no"):
        lines.append(f"Multi-Arch: {multi}")
    for name in ("Maintainer", "Description"):
        value = fields.get(name)
        if value:
            lines.append(f"{name}: {value}")
    return "\n".join(lines) + "\n\n"


def run_tool(argv, stdin, stdout, home):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(home)}
    return subprocess.run(
        argv,
        stdin=stdin,
        stdout=stdout,
        stderr=subprocess.DEVNULL,
        env=env,
        check=False,
    ).returncode


def read_control(archive_file, scratch):
    archive_file.seek(0)
    with tempfile.TemporaryFile(dir=scratch) as raw:
        result = run_tool(
            [
                "/usr/bin/timeout",
                "--kill-after=2s",
                "20s",
                "/usr/bin/prlimit",
                f"--fsize={MAX_CONTROL_TAR}:{MAX_CONTROL_TAR}",
                "--as=805306368:805306368",
                "--",
                "/usr/bin/dpkg-deb",
                "--ctrl-tarfile",
                "-",
            ],
            archive_file,
            raw,
            scratch,
        )
        size = raw.tell()
        need(result == 0 and 1024 <= size <= MAX_CONTROL_TAR, "CONTROL_TAR_TOOL_OR_CAP")
        raw.seek(0)
        found = {}

        def on_member(kind, name, link, mode, member_size, stream):
            clean = control_member_name(name, kind == tarfile.DIRTYPE)
            if clean is None:
                stream.skip(member_size)
                return
            if clean in ("control", "shlibs", "symbols") and kind in layout._DATA_TYPES:
                cap = MAX_CONTROL if clean == "control" else MAX_SHLIBS
                need(member_size <= cap, "CONTROL_MEMBER_CAP")
                found[clean] = stream.read(member_size)
            else:
                stream.skip(member_size)

        tar_members(Stream(raw, MAX_CONTROL_TAR), 4096, on_member)
    return found


def materialize_archive(entry, archive_file, sysroot, admindir, scratch):
    control = read_control(archive_file, scratch)
    need("control" in control, "CONTROL_MISSING")
    fields = parse_control(control["control"])
    need(
        fields.get("Package") == entry["package"]
        and fields.get("Version") == entry["version"]
        and fields.get("Architecture") == entry["architecture"],
        "CONTROL_IDENTITY",
    )
    for name in ("shlibs", "symbols"):
        if name in control:
            write_info(admindir, entry, name, control[name])

    archive_file.seek(0)
    counts = {"files": 0, "dirs": 0, "links": 0, "bytes": 0}
    list_lines = []
    with tempfile.TemporaryFile(dir=scratch) as raw:
        result = run_tool(
            [
                "/usr/bin/timeout",
                "--kill-after=2s",
                "20s",
                "/usr/bin/prlimit",
                f"--fsize={MAX_TAR}:{MAX_TAR}",
                "--as=805306368:805306368",
                "--",
                "/usr/bin/dpkg-deb",
                "--fsys-tarfile",
                "-",
            ],
            archive_file,
            raw,
            scratch,
        )
        size = raw.tell()
        need(result == 0 and 1024 <= size <= MAX_TAR, "DATA_TAR_TOOL_OR_CAP")
        raw.seek(0)

        def on_member(kind, name, link, mode, member_size, stream):
            clean = raw_member_name(name, kind == tarfile.DIRTYPE)
            if clean is None:
                stream.skip(member_size)
                return
            if clean in layout._BASE_ALIASES:
                stream.skip(member_size)
                return
            resolved = layout.candidate_location(clean, layout._BASE_ALIASES)
            dst = sysroot / resolved
            if kind == tarfile.DIRTYPE:
                counts["dirs"] += make_dir(sysroot, dst)
                return
            if kind in layout._DATA_TYPES:
                write_member(sysroot, dst, stream, member_size, mode)
                counts["files"] += 1
                counts["bytes"] += member_size
                list_lines.append(str(dst))
            elif kind == tarfile.SYMTYPE:
                make_symlink(sysroot, dst, link)
                counts["links"] += 1
                list_lines.append(str(dst))
            elif kind == tarfile.LNKTYPE:
                try:
                    target = layout.hard_member(link)
                except layout.Refused as error:
                    raise Refused(str(error)) from None
                make_hardlink(
                    sysroot,
                    dst,
                    sysroot / layout.candidate_location(target, layout._BASE_ALIASES),
                )
                counts["links"] += 1
                list_lines.append(str(dst))

        tar_members(Stream(raw, MAX_TAR), MAX_PER_PACKAGE_HEADERS, on_member)
    write_info(admindir, entry, "list", list_payload(list_lines))
    return status_stanza(entry, fields), counts


def write_status(admindir, stanzas):
    data = "".join(stanzas).encode("utf-8")
    need(0 < len(data) <= MAX_STATUS, "STATUS_CAP")
    path = admindir / "status"
    fd = os.open(
        path,
        os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC,
        0o600,
    )
    try:
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            need(written > 0, "STATUS_WRITE")
            view = view[written:]
    finally:
        os.close(fd)


def main():
    args = sys.argv[1:]
    need(
        len(args) == 8
        and args[0] == "--root"
        and args[2] == "--sysroot"
        and args[4] == "--admindir"
        and args[6] == "--receipt",
        "MATERIALIZE_ARGS",
    )
    root, sysroot, admindir, receipt_path = map(Path, (args[1], args[3], args[5], args[7]))
    scratch = Path("/home/runner/work/_temp")
    need(
        os.geteuid() != 0
        and sys.executable == "/usr/bin/python3.12"
        and os.environ.get("RUNNER_TEMP") == str(scratch)
        and scratch.resolve(strict=True) == scratch,
        "MATERIALIZE_RUNNER",
    )
    need(
        root == scratch / "comgu-noble-private-closure"
        and root.resolve(strict=True) == root
        and stat.S_IMODE(root.lstat().st_mode) == 0o700,
        "MATERIALIZE_ROOT",
    )
    need(receipt_path == scratch / "comgu-noble-layout-receipt.json", "MATERIALIZE_RECEIPT_PATH")
    need(
        sysroot == scratch / "comgu-noble-sysroot"
        and admindir == scratch / "comgu-noble-dpkg",
        "MATERIALIZE_OUTPUT_PATH",
    )
    for path in (sysroot, admindir):
        need(not path.exists() and not path.is_symlink(), "MATERIALIZE_OUTPUT_EXISTS")
    receipt = load_receipt(receipt_path)
    os.mkdir(sysroot, 0o700)
    os.chmod(sysroot, 0o700)
    os.mkdir(admindir, 0o700)
    os.chmod(admindir, 0o700)
    os.mkdir(admindir / "info", 0o700)
    os.chmod(admindir / "info", 0o700)
    for rel in BASE_DIRS:
        os.makedirs(sysroot / rel, mode=0o755, exist_ok=True)
    os.symlink("usr/lib", sysroot / "lib")
    os.symlink("usr/lib64", sysroot / "lib64")

    stanzas = []
    totals = {"files": 0, "dirs": 0, "links": 0, "bytes": 0}
    for entry in receipt["archives"]:
        location = root / entry["location"]
        st = location.lstat()
        need(
            stat.S_ISDIR(st.st_mode)
            and st.st_uid == os.geteuid()
            and stat.S_IMODE(st.st_mode) == 0o700,
            "MATERIALIZE_ARCHIVE_DIR",
        )
        archive_path = location / entry["cache_name"]
        fd = os.open(archive_path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as archive_file:
            before = os.fstat(archive_file.fileno())
            need(
                stat.S_ISREG(before.st_mode)
                and before.st_uid == os.geteuid()
                and before.st_nlink == 1
                and before.st_size == entry["size"],
                "MATERIALIZE_ARCHIVE_SHAPE",
            )
            digest = hashlib.sha256()
            total = 0
            while chunk := archive_file.read(min(1024 * 1024, entry["size"] + 1 - total)):
                total += len(chunk)
                need(total <= entry["size"], "MATERIALIZE_ARCHIVE_BYTES")
                digest.update(chunk)
            need(
                total == entry["size"] and digest.hexdigest() == entry["sha256"],
                "MATERIALIZE_ARCHIVE_DIGEST",
            )
            archive_file.seek(0)
            stanza, counts = materialize_archive(
                entry, archive_file, sysroot, admindir, scratch
            )
            after = os.fstat(archive_file.fileno())
            need(
                (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns)
                == (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns, after.st_ctime_ns),
                "MATERIALIZE_ARCHIVE_DRIFT",
            )
            stanzas.append(stanza)
            for key in totals:
                totals[key] += counts[key]
    write_status(admindir, stanzas)
    need(len(os.listdir(admindir / "info")) <= MAX_INFO_FILES, "INFO_FILE_CAP")
    print(
        f"NOBLE_BASE_SYSROOT_MATERIALIZED packages={len(receipt['archives'])} "
        f"files={totals['files']} dirs={totals['dirs']} links={totals['links']} "
        f"bytes={totals['bytes']} layout_sha256={receipt['layout_sha256']} "
        "link=NOT_RUN deploy=NOT_RUN",
        flush=True,
    )
    print(
        f"NOBLE_BASE_DPKG_ADMINDIR packages={len(receipt['archives'])} "
        f"status_bytes={os.stat(admindir / 'status').st_size} "
        f"info_files={len(os.listdir(admindir / 'info'))} install=NOT_RUN",
        flush=True,
    )


if __name__ == "__main__":
    try:
        main()
    except Refused as error:
        print(f"NOBLE_BASE_MATERIALIZE_UNQUALIFIED::{error}")
        raise SystemExit(77) from None
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, tarfile.TarError):
        print("NOBLE_BASE_MATERIALIZE_UNQUALIFIED::STOCK_API_OR_LOCAL_INPUT")
        raise SystemExit(77) from None
