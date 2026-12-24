"""Bounded, archive-only audit of the one published portable NSIS 3.13 ZIP.

Accepts only an already-open regular read-only fd 0; no paths, fetch,
extraction, PE parsing, execution, signing, compiler decision or runner work.
"""
import hashlib
import io
import json
import os
import re
import signal
import stat
import struct
import sys
import zipfile
import zlib

if sys.platform.startswith("linux"):
    import fcntl
    import resource

URI = "https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip"
PIN = "ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8"
FORMAT = "comgu-nsis-3.13-portable-archive-audit-v1"
ROOT = "nsis-3.13/"
MAX_RAW = 4 * 1024 * 1024
MAX_TOTAL = 64 * 1024 * 1024
MAX_COMPONENT = 240
MAX_NAME = 512
MAX_MEMBERS = 1024
MAX_CENTRAL = 512 * 1024
MAX_EXTRA = 4096
MAX_COMMENT = 4096
MAX_OTHER_MEMBER = 16 * 1024 * 1024
BLOCK = 32768
REQUIRED = {
    ROOT + "Bin/makensis.exe": 2 * 1024 * 1024,
    ROOT + "Stubs/zlib-x86-unicode": 256 * 1024,
    ROOT + "COPYING": 128 * 1024,
}
OPTIONAL = {ROOT + "Bin/zlib1.dll": 512 * 1024}
SAFE_COMPONENT = re.compile(r"[A-Za-z0-9 _.@()+,'=!~$&#-]+\Z", re.ASCII)
DOS_NAME = re.compile(r"(?:AUX|CON|PRN|NUL|CONIN\$|CONOUT\$|COM[0-9]|LPT[0-9])\Z")


class Refused(ValueError):
    """Messages herein are fixed diagnostic labels, never archive paths."""


def need(test, label):
    if not test:
        raise Refused(label)


def stable_fd(fd):
    s = os.fstat(fd)
    return s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns


def collect_input():
    fd = 0
    before = stable_fd(fd)
    flags = fcntl.fcntl(fd, fcntl.F_GETFL)
    need(flags & os.O_ACCMODE == os.O_RDONLY and stat.S_ISREG(os.fstat(fd).st_mode),
         "expected_read_only_regular_input")
    size = before[2]
    need(22 <= size <= MAX_RAW, "compressed_input_bound")
    data = bytearray(size)
    offset = 0
    with memoryview(data) as view:
        while offset < size:
            end = min(size, offset + BLOCK)
            count = os.preadv(fd, (view[offset:end],), offset)
            need(0 < count <= end - offset, "short_input")
            offset += count
    need(os.preadv(fd, (bytearray(1),), size) == 0 and stable_fd(fd) == before, "unstable_input")
    return data


def central_bounds(data):
    end = data.rfind(b"PK\x05\x06", max(0, len(data) - MAX_COMMENT - 22))
    need(end >= 0 and end + 22 <= len(data), "missing_eocd")
    disk, start_disk, in_disk, count, length, start, comment = struct.unpack_from("<4H2IH", data, end + 4)
    need(disk == start_disk == 0 and in_disk == count and 0 < count <= MAX_MEMBERS,
         "volume_or_member_count_bound")
    need(comment <= MAX_COMMENT and end + 22 + comment == len(data)
         and 0 < length <= MAX_CENTRAL and start > 0 and start + length == end,
         "central_directory_bounds")
    at = start
    for _ in range(count):
        need(at + 46 <= end and data[at:at + 4] == b"PK\x01\x02", "invalid_central_header")
        name, extra, note = struct.unpack_from("<HHH", data, at + 28)
        need(0 < name <= MAX_NAME and extra <= MAX_EXTRA and note <= MAX_COMMENT,
             "central_field_bounds")
        at += 46 + name + extra + note
        need(at <= end, "central_header_outside")
    need(at == end, "central_record_count_mismatch")
    return start, count


def inspect_extra(raw):
    at = 0
    while at < len(raw):
        need(at + 4 <= len(raw), "invalid_zip_extra")
        tag, length = struct.unpack_from("<HH", raw, at)
        at += 4
        need(at + length <= len(raw), "invalid_zip_extra")
        # ZIP64 or alternate Unicode path/comment metadata is outside the
        # deliberately finite scope. Other extras confer no permissions.
        need(tag not in (0x0001, 0x7075, 0x6375), "unsupported_zip_extra")
        at += length


def path_key(info):
    name = info.orig_filename
    need(name == info.filename and len(name) <= MAX_NAME and name.isascii()
         and name.startswith(ROOT), "unsupported_member_path")
    parts = name.split("/")
    if info.is_dir():
        parts.pop()  # terminal directory marker is not a file-name rewrite
    need(1 <= len(parts) <= 24, "member_depth_bound")
    for part in parts:
        need(0 < len(part) <= MAX_COMPONENT and SAFE_COMPONENT.fullmatch(part)
             and part not in (".", "..") and not part.endswith((".", " ")),
             "unsupported_member_component")
        need(DOS_NAME.fullmatch(part.split(".", 1)[0].upper()) is None, "device_like_member")
    dos = info.external_attr & 0xffff
    unix = stat.S_IFMT((info.external_attr >> 16) & 0xffff)
    need(dos & (0x400 | 0x40 | 0x08) == 0 and unix in (0, stat.S_IFREG, stat.S_IFDIR),
         "link_or_special_member")
    need((unix != stat.S_IFDIR or info.is_dir())
         and (unix != stat.S_IFREG or not info.is_dir())
         and (dos & 0x10 == 0 or info.is_dir()), "member_kind_mismatch")
    return tuple(x.lower() for x in parts)


def local_span(data, central, info):
    a = info.header_offset
    need(0 <= a <= central - 30 and data[a:a + 4] == b"PK\x03\x04", "invalid_local_header")
    (_, flags, method, _, _, crc, packed, raw, n, ex) = struct.unpack_from("<5H3I2H", data, a + 4)
    p = a + 30 + n + ex
    need(0 < n <= MAX_NAME and ex <= MAX_EXTRA and p <= central
         and 0 <= info.compress_size <= MAX_RAW and p + info.compress_size <= central
         and flags == info.flag_bits and method == info.compress_type
         and data[a + 30:a + 30 + n] == info.orig_filename.encode("ascii"), "local_header_conflict")
    inspect_extra(data[a + 30 + n:p])
    need((crc, packed, raw) == (info.CRC, info.compress_size, info.file_size), "local_size_conflict")
    return a, p + info.compress_size


def hash_member(z, info, maximum):
    need(not info.is_dir() and 0 < info.file_size <= maximum, "selected_member_bound")
    h = hashlib.sha256()
    remaining = info.file_size
    with z.open(info, "r") as stream:
        while remaining:
            take = min(remaining, BLOCK)
            block = stream.read(take)
            need(0 < len(block) <= take, "invalid_member_stream")
            h.update(block)
            remaining -= len(block)
        # This only checks returned decoded bytes; ZipExtFile is not used
        # as proof of exact compressed-stream termination or no trailer.
        need(stream.read(1) == b"", "invalid_member_end")
    return {"bytes": info.file_size, "sha256": h.hexdigest()}


def inspect_pinned_layout(data):
    # Called by the public path only after the exact outer digest match;
    # inert recognition tests exercise this helper on invented ZIP bytes.
    central, count = central_bounds(data)
    wanted = REQUIRED | OPTIONAL
    wanted_keys = {tuple(name.lower().split("/")) for name in wanted}
    total = 0
    extents = []
    kinds = {}
    selected = {}
    with zipfile.ZipFile(io.BytesIO(data), "r") as z:
        members = z.infolist()
        need(len(members) == count, "decoder_inventory_count")
        for info in members:
            # This fixed archive profile does not interpret trailing descriptors.
            need(info.flag_bits & 0x0008 == 0, "data_descriptor_unsupported")
            need(info.flag_bits & ~0x0806 == 0
                 and info.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                 and info.volume == 0 and 0 <= info.file_size <= MAX_OTHER_MEMBER,
                 "unsupported_member_flags_or_size")
            key = path_key(info)
            need(key not in kinds, "duplicate_or_case_alias")
            kinds[key] = info.is_dir()
            inspect_extra(info.extra)
            extents.append(local_span(data, central, info))
            total += info.file_size
            need(total <= MAX_TOTAL, "declared_total_bound")
            name = info.orig_filename
            if info.is_dir():
                need(info.file_size == 0 and key not in wanted_keys, "unexpected_directory_shape")
            if key in wanted_keys:
                need(name in wanted and not info.is_dir(), "selected_name_alias")
                selected[name] = info

        spans = sorted(extents)
        for a, b in zip(spans, spans[1:]):
            need(a[1] <= b[0], "overlapping_member_spans")
        for key in kinds:
            for i in range(1, len(key)):
                need(kinds.get(key[:i], True), "file_used_as_parent")
        need(REQUIRED.keys() <= selected.keys(), "minimum_members_missing")
        output = {name: hash_member(z, info, wanted[name]) for name, info in selected.items()}
    return {"entry_count": count, "declared_uncompressed_bytes": total, "audited_members": output}


def outcome(status, reason=None):
    r = {
        "format": FORMAT,
        "status": status,
        "published_origin": URI,
        "published_outer_sha256": PIN,
        "compiler_execution": "NOT_RUN",
        "compiler_platform_or_imports": "NOT_RUN",
        "signer_authentication": "NOT_RUN",
        "license_obligations_review": "NOT_RUN",
        "compiler_closure_and_staging_approval": "NOT_RUN",
        "stock_compiler_qualification": "NOT_RUN",
        "installer_execution": "NOT_RUN",
        "file_extraction": "NOT_RUN",
    }
    if reason is not None:
        r["reason"] = reason
    return r


def main():
    try:
        need(len(sys.argv) == 1 and sys.platform.startswith("linux"), "no_arguments_linux_audit_only")
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        resource.setrlimit(resource.RLIMIT_FSIZE, (0, 0))
        resource.setrlimit(resource.RLIMIT_CPU, (10, 11))
        resource.setrlimit(resource.RLIMIT_AS, (256 << 20, 256 << 20))
        signal.signal(signal.SIGALRM, signal.SIG_DFL)
        signal.alarm(15)
        data = collect_input()
        os.close(0)
        actual = hashlib.sha256(data).hexdigest()
        need(actual == PIN, "outer_digest_mismatch")
        evidence = inspect_pinned_layout(data)
        need(hashlib.sha256(data).hexdigest() == PIN, "retained_digest_changed")
    except Refused as e:
        print(json.dumps(outcome("NOT_RUN", str(e)), ensure_ascii=True, sort_keys=True))
        return 2
    except (OSError, ValueError, RuntimeError, EOFError, struct.error, zlib.error,
            zipfile.BadZipFile, zipfile.LargeZipFile):
        print(json.dumps(outcome("NOT_RUN", "archive_or_reader_unavailable"), ensure_ascii=True, sort_keys=True))
        return 2
    print(json.dumps({
        **outcome("READY_FOR_REVIEW"), "verified_outer_bytes": len(data),
        "observed_outer_sha256": actual, **evidence,
    }, ensure_ascii=True, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
