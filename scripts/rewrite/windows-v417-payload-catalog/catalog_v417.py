"""Build a static evidence receipt for one exact public Windows v4.1.7 asset.

Only an already-open read-only input file at fd 0 is accepted; command-line
paths, extraction, executable payload actions and network are unsupported.
"""
import ctypes as C
import fcntl
import hashlib
import json
import os
import re
import resource
import signal
import stat
import struct
import sys
import zlib
from pathlib import Path

SOURCE = "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6"
SETUP_SHA = "7e0f1bf95ea6b35314cc9c2cbebe9af7c5b9d88e23d37a029065545c26454188"
SETUP_SIZE = 158_675_697
DECODER_SHA = "9b8d5d966c7544aeaef792c4a3568ee9ae58f807b9d71922754d024a59ff37b9"
DECODER = Path("/usr/lib/x86_64-linux-gnu/libarchive.so.13")
NSIS = 198_656
NSIS_SIGNATURE = bytes.fromhex("efbeadde") + b"NullsoftInst"
ARCHIVE = (317_405, 157_825_228, 7)
ZIP_SIGNATURE = bytes.fromhex("377abcaf271c")
TARGETS = {"ComGu.exe": 235_649_536, "resources/app.asar": 17_609_742}
FILE_COUNT, DIR_COUNT = 231, 45
TOTAL_DECLARED = 528_981_524
BLOCK = 65_536
DOS_NAMES = frozenset(("CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"))
COMPONENT = re.compile(rb"[A-Za-z0-9_.@()+, '=!~$&-]{1,255}\Z")


def require(test, reason):
    if not test:
        raise ValueError(reason)


def pe(header, whole_size, machine, magic):
    require(len(header) >= 64 and header[:2] == b"MZ", "invalid DOS header")
    (offset,) = struct.unpack_from("<I", header, 60)
    require(64 <= offset <= len(header) - 24, "PE header outside bounded prefix")
    require(header[offset:offset + 4] == b"PE\0\0", "invalid PE signature")
    (kind, sections, _, _, _, opt_len, flags) = struct.unpack_from("<HHIIIHH", header, offset + 4)
    opt = offset + 24
    require(kind == machine and 1 <= sections <= 96 and flags & 0x0002 and not flags & 0x2000,
            "unsupported PE executable identity")
    directory = {0x10B: 96, 0x20B: 112}[magic]
    require(directory + 40 <= opt_len <= len(header) - opt, "PE optional header outside prefix")
    require(struct.unpack_from("<H", header, opt)[0] == magic, "unsupported PE format")
    require(struct.unpack_from("<I", header, opt + directory - 4)[0] >= 5, "missing PE security slot")
    offset, size = struct.unpack_from("<II", header, opt + directory + 32)
    if offset or size:
        require(offset >= opt + opt_len and offset % 8 == 0 and size >= 8
                and offset + size <= whole_size, "unsupported certificate-table span")
        return "embedded_certificate_table_present_unverified"
    return "no_embedded_certificate_table"


def archive_span(m):
    require(len(m) == SETUP_SIZE, "unexpected setup length")
    flags, sig, header_size, span = struct.unpack_from("<I16sII", m, NSIS)
    require(NSIS % 512 == 0 and flags == 0 and sig == NSIS_SIGNATURE
            and 0 < header_size <= (1 << 20) and NSIS + span == len(m),
            "unsupported NSIS envelope")
    found = None
    at, end = NSIS + 28, len(m) - 4
    for index in range(128):
        if at == end:
            break
        require(at + 4 <= end, "truncated NSIS record length")
        (marked,) = struct.unpack_from("<I", m, at)
        start, size = at + 4, marked & 0x7fff_ffff
        at = start + size
        require(0 < size and at <= end, "NSIS record outside its envelope")
        if size >= 6 and not marked & 0x8000_0000 and m[start:start + 6] == ZIP_SIGNATURE:
            require(found is None and (start, size, index) == ARCHIVE, "unexpected stored archive")
            require(size >= 32, "truncated 7-Zip signature header")
            h = m[start:start + 32]
            major, minor, crc, next_offset, next_size, next_crc = struct.unpack_from("<BBIQQI", h, 6)
            require((major, minor) == (0, 4) and 0 < next_size <= 1 << 20
                    and 32 + next_offset + next_size == size
                    and zlib.crc32(h[12:]) == crc and zlib.crc32(m[at - next_size:at]) == next_crc,
                    "invalid 7-Zip header")
            found = start, size
    require(at == end and found is not None, "unsupported NSIS record sequence")
    return found


def member(raw, directory):
    require(raw and len(raw) <= 1024 and raw.isascii(), "unsupported member name")
    parts = raw.split(b"/")
    # Libarchive 3.7.4 emits a terminal directory marker on this exact
    # envelope. Do not rewrite the raw name; the grammar excludes that
    # single marker from the structural tuple used only to refuse aliases.
    if directory and parts[-1] == b"":
        parts.pop()
    require(0 < len(parts) <= 32, "member path depth")
    for part in parts:
        require(COMPONENT.fullmatch(part) and part not in (b".", b"..")
                and not part.endswith((b".", b" ")), "unsafe member path component")
        base = part.decode("ascii").split(".", 1)[0].upper()
        require(base not in DOS_NAMES and not re.fullmatch(r"(COM|LPT)[0-9]", base),
                "disk device-like member name")
    return raw.decode("ascii"), tuple(component.lower().decode("ascii") for component in parts)


def fixed_input():
    fd = 0
    flags = fcntl.fcntl(fd, fcntl.F_GETFL)
    st = os.fstat(fd)
    require(flags & os.O_ACCMODE == os.O_RDONLY and stat.S_ISREG(st.st_mode)
            and st.st_size == SETUP_SIZE, "fd 0 is not the exact-sized regular read-only input")
    return os.fdopen(fd, "rb", buffering=0, closefd=True)


def collect_setup(f):
    # Do not parse an mmap view of an externally mutable file. Read once
    # into the sole full-size, process-owned buffer at fixed offsets. Its
    # mutability is required for fixed-offset reads and the read-only C buffer
    # interface. No subsequent reads from the source fd feed the decoder.
    owned = bytearray(SETUP_SIZE)
    fd = f.fileno()
    offset = 0
    with memoryview(owned) as view:
        while offset < SETUP_SIZE:
            end = min(offset + BLOCK, SETUP_SIZE)
            got = os.preadv(fd, (view[offset:end],), offset)
            require(0 < got <= end - offset, "short or invalid setup stream")
            offset += got
    require(os.preadv(fd, (bytearray(1),), SETUP_SIZE) == 0, "setup stream beyond exact size")
    return owned


def load_decoder():
    real = DECODER.resolve(strict=True)
    require(real.parent == DECODER.parent, "unexpected host decoder resolution")
    fd = os.open(real, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as lib_file:
        st = os.fstat(lib_file.fileno())
        require(stat.S_ISREG(st.st_mode) and 0 < st.st_size <= 4 << 20, "invalid decoder file")
        require(hashlib.file_digest(lib_file, "sha256").hexdigest() == DECODER_SHA,
                "system decoder digest mismatch")
        lib = C.CDLL(f"/proc/self/fd/{lib_file.fileno()}")
    return lib


def decode(m, start, length):
    lib = load_decoder()
    P, PT = C.c_void_p, C.POINTER

    def bind(name, result, *params):
        fn = getattr(lib, name)
        fn.restype, fn.argtypes = result, params
        return fn

    version = bind("archive_version_string", C.c_char_p)()
    require(version == b"libarchive 3.7.4", "unsupported system decoder version")
    handle = bind("archive_read_new", P)()
    require(handle, "could not create bounded archive reader")
    support = bind("archive_read_support_format_7zip", C.c_int, P)
    opened = bind("archive_read_open_memory", C.c_int, P, P, C.c_size_t)
    next_header = bind("archive_read_next_header", C.c_int, P, PT(P))
    data = bind("archive_read_data", C.c_ssize_t, P, P, C.c_size_t)
    skip = bind("archive_read_data_skip", C.c_int, P)
    release = bind("archive_read_free", C.c_int, P)
    filetype = bind("archive_entry_filetype", C.c_uint, P)
    size = bind("archive_entry_size", C.c_int64, P)
    size_set = bind("archive_entry_size_is_set", C.c_int, P)
    name = bind("archive_entry_pathname_utf8", C.c_char_p, P)
    hardlink = bind("archive_entry_hardlink", C.c_char_p, P)
    symlink = bind("archive_entry_symlink", C.c_char_p, P)
    encrypted = bind("archive_entry_is_encrypted", C.c_int, P)

    retired, folded, directory_names = {}, set(), set()
    regular_names = set()
    target_keys = {tuple(path.lower().split("/")) for path in TARGETS}
    buffer = C.create_string_buffer(BLOCK)
    entry = P()
    seen_files = seen_dirs = total = streamed = 0
    try:
        require(support(handle) == 0, "7-Zip support unavailable")
        address = C.addressof(C.c_char.from_buffer(m)) + start
        require(opened(handle, address, length) == 0, "invalid archive stream")
        for index in range(FILE_COUNT + DIR_COUNT + 1):
            code = next_header(handle, C.byref(entry))
            if code == 1:
                break
            require(code == 0 and index < FILE_COUNT + DIR_COUNT and bool(entry), "archive entry bound")
            mode = filetype(entry)
            is_dir = stat.S_ISDIR(mode)
            require((is_dir or stat.S_ISREG(mode)) and hardlink(entry) is None and symlink(entry) is None
                    and encrypted(entry) == 0, "unsupported special, linked or encrypted member")
            path, folded_path = member(name(entry), is_dir)
            require(folded_path not in folded, "duplicate or case-aliased member")
            folded.add(folded_path)
            if is_dir:
                require(size(entry) == 0 and folded_path not in target_keys, "unexpected directory record")
                directory_names.add(folded_path)
                seen_dirs += 1
                require(seen_dirs <= DIR_COUNT and skip(handle) == 0, "directory count/skip")
                continue
            regular_names.add(folded_path)
            require(size_set(entry) and 0 <= size(entry) <= max(TARGETS.values()), "oversized/unknown member")
            n = size(entry)
            total += n
            seen_files += 1
            require(total <= TOTAL_DECLARED and seen_files <= FILE_COUNT, "archive totals exceeded")
            if path not in TARGETS:
                require(folded_path not in target_keys, "case alias for target")
                require(skip(handle) == 0, "bounded member skip failed")
                continue
            require(n == TARGETS[path], "target member length mismatch")
            hasher = hashlib.sha256()
            remaining, prefix = n, b""
            while remaining:
                requested = min(remaining, BLOCK)
                got = data(handle, buffer, requested)
                require(0 < got <= requested, "target member stream incomplete or invalid")
                block = buffer.raw[:got]
                if path == "ComGu.exe" and len(prefix) < BLOCK:
                    prefix += block[:BLOCK - len(prefix)]
                hasher.update(block)
                streamed += got
                require(streamed <= sum(TARGETS.values()), "target stream budget exceeded")
                remaining -= got
            require(data(handle, buffer, 1) == 0, "target member extra data or bad end")
            row = {"bytes": n, "sha256": hasher.hexdigest()}
            if path == "ComGu.exe":
                row["format"] = "AMD64 PE32+"
                row["embedded_certificate_state"] = pe(prefix, n, 0x8664, 0x20B)
            retired[path] = row
        else:
            raise ValueError("end of archive not verified")
        require((seen_files, seen_dirs, total, streamed)
                == (FILE_COUNT, DIR_COUNT, TOTAL_DECLARED, sum(TARGETS.values()))
                and retired.keys() == TARGETS.keys(), "incomplete or unexpected archive inventory")
        for parts in regular_names | directory_names:
            require(all(parts[:i] not in regular_names for i in range(1, len(parts))),
                    "non-directory member used as a parent")
        return retired
    finally:
        release(handle)


def snapshot(f):
    s = os.fstat(f.fileno())
    return s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns


def main():
    require(len(sys.argv) == 1 and sys.platform.startswith("linux"), "no arguments; Linux only")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    resource.setrlimit(resource.RLIMIT_FSIZE, (0, 0))
    resource.setrlimit(resource.RLIMIT_CPU, (30, 31))
    resource.setrlimit(resource.RLIMIT_AS, (1 << 30, 1 << 30))
    signal.signal(signal.SIGALRM, signal.SIG_DFL)
    signal.alarm(45)
    with fixed_input() as f:
        prior = snapshot(f)
        m = collect_setup(f)
        require(snapshot(f) == prior, "input metadata changed during collection")
    require(hashlib.sha256(m).hexdigest() == SETUP_SHA, "published setup SHA-256 mismatch")
    setup_certificate = pe(m[:BLOCK], len(m), 0x14C, 0x10B)
    require(setup_certificate == "no_embedded_certificate_table", "unexpected setup certificate")
    start, length = archive_span(m)
    catalog = decode(m, start, length)
    require(hashlib.sha256(m).hexdigest() == SETUP_SHA, "retained setup bytes changed during decode")
    print(json.dumps({
        "format": "comgu-v417-public-windows-x64-payload-static-v1",
        "release": "v4.1.7",
        "source_commit": SOURCE,
        "public_setup": {
            "file": "ComGu-Setup-x64.exe", "bytes": SETUP_SIZE, "sha256": SETUP_SHA,
            "format": "x86 PE32 NSIS bootstrap", "embedded_certificate_state": setup_certificate,
        },
        "decoder": {"version": "libarchive 3.7.4", "sha256": DECODER_SHA},
        "stored_application_archive": {
            "offset": ARCHIVE[0], "bytes": ARCHIVE[1], "record_index": ARCHIVE[2],
            "declared_regular_file_count": FILE_COUNT,
            "declared_directory_count": DIR_COUNT,
            "declared_uncompressed_file_bytes": TOTAL_DECLARED,
        },
        "payload": catalog,
        "limitations": {
            "publisher_authentication": "NOT_RUN",
            "installed_payload": "NOT_RUN",
            "asar_metadata_version": "NOT_RUN",
            "installer_execution": "NOT_RUN",
            "current_binding_or_install_authority": "NOT_RUN",
        },
    }, sort_keys=True, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, struct.error) as err:
        raise SystemExit(f"Reference catalog refused: {err}") from None
