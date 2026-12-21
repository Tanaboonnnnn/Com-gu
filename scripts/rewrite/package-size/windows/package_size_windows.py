"""Inspect only the stored application 7-Zip record of a known ComGu NSIS installer."""
import argparse
import ctypes as C
import hashlib
import json
import mmap
import re
import stat
import struct
import zlib
from collections import Counter
from pathlib import Path, PurePosixPath

NSIS_SIG = bytes.fromhex("efbeadde") + b"NullsoftInst"
SEVEN_ZIP = bytes.fromhex("377abcaf271c")
LAST_HEADER_LIMIT = 1 << 20
MAX_ENTRIES = 4096
ROOT = "resources/"
MOD = ROOT + "app.asar.unpacked/node_modules/"
MXC = MOD + "@microsoft/mxc-sdk/"
RUNTIME = set(("d3dcompiler_47.dll dxcompiler.dll dxil.dll vk_swiftshader.dll libGLESv2.dll "
               "libEGL.dll ffmpeg.dll vulkan-1.dll vk_swiftshader_icd.json icudtl.dat "
               "chrome_100_percent.pak chrome_200_percent.pak resources.pak "
               "v8_context_snapshot.bin snapshot_blob.bin").lower().split())
NOMINAL_LINUX = {"lxc-exec", "unix-test-proxy"}


def stored_app_archive(mm):
    # v4.1.7 electron-builder NSIS: 512-byte aligned first header and non-solid
    # length-prefixed records. Do not try to support other NSIS layouts.
    if len(mm) < 66 or mm[:2] != b"MZ":
        raise ValueError("missing PE installer header")
    pe, = struct.unpack_from("<I", mm, 0x3c)
    if pe < 64 or mm[pe:pe + 4] != b"PE\x00\x00":
        raise ValueError("missing PE installer signature")
    candidates = []
    pos = mm.find(NSIS_SIG)
    while pos != -1:
        start = pos - 4
        if start >= 512 and start % 512 == 0 and start + 28 <= len(mm):
            flags, _, header_size, span = struct.unpack_from("<I16sII", mm, start)
            if flags == 0 and header_size > 0 and span >= 36 and start + span == len(mm):
                candidates.append(start)
        pos = mm.find(NSIS_SIG, pos + 1)
    if len(candidates) != 1:
        raise ValueError("unsupported or ambiguous NSIS envelope")
    nsis = candidates[0]
    at = nsis + 28
    end = len(mm) - 4
    archive = None
    for index in range(129):
        if at == end:
            break
        if index == 128 or at + 4 > end:
            raise ValueError("incomplete NSIS record length")
        encoded_size, = struct.unpack_from("<I", mm, at)
        stored = not encoded_size & 0x80000000
        size = encoded_size & 0x7fffffff
        start = at + 4
        at = start + size
        if not size or at > end:
            raise ValueError("NSIS record outside envelope")
        if stored and size >= 32 and mm[start:start + 6] == SEVEN_ZIP:
            if archive is not None:
                raise ValueError("multiple stored 7-Zip records")
            sig = mm[start:start + 32]
            major, minor, crc, next_offset, next_size, next_crc = struct.unpack_from("<BBIQQI", sig, 6)
            if major != 0 or minor != 4 or not 0 < next_size <= LAST_HEADER_LIMIT or 32 + next_offset + next_size != size:
                raise ValueError("unsupported 7-Zip header or record boundary")
            if zlib.crc32(sig[12:]) != crc or zlib.crc32(mm[at - next_size:at]) != next_crc:
                raise ValueError("7-Zip header CRC mismatch")
            archive = (start, size, index)
    if at != end or archive is None:
        raise ValueError("NSIS record count/boundary or expected 7-Zip record missing")
    return nsis, archive


def libarchive_inventory(mm, start, count, library):
    P, PT = C.c_void_p, C.POINTER
    lib = C.CDLL(str(library))

    def fn(name, returns, *args):
        func = getattr(lib, name)
        func.restype = returns
        func.argtypes = args
        return func

    version = fn("archive_version_string", C.c_char_p)().decode("ascii")
    support = fn("archive_read_support_format_7zip", C.c_int, P)
    opened = fn("archive_read_open_memory", C.c_int, P, P, C.c_size_t)
    next_ = fn("archive_read_next_header", C.c_int, P, PT(P))
    release = fn("archive_read_free", C.c_int, P)
    type_flag = fn("archive_entry_filetype", C.c_uint, P)
    size = fn("archive_entry_size", C.c_int64, P)
    is_size_set = fn("archive_entry_size_is_set", C.c_int, P)
    filename = fn("archive_entry_pathname_utf8", C.c_char_p, P)
    hardlink = fn("archive_entry_hardlink", C.c_char_p, P)
    symlink = fn("archive_entry_symlink", C.c_char_p, P)
    err = fn("archive_error_string", C.c_char_p, P)

    handle = fn("archive_read_new", P)()
    if not handle:
        raise RuntimeError("could not allocate libarchive reader")

    def success(status):
        if status != 0:
            raise ValueError(f"7-Zip metadata reader status {status}: {err(handle)!r}")

    files, skipped = [], Counter()
    entry = P()
    try:
        success(support(handle))
        pointer = C.addressof(C.c_char.from_buffer(mm)) + start
        success(opened(handle, pointer, count))
        for _ in range(MAX_ENTRIES + 1):
            rc = next_(handle, C.byref(entry))
            if rc == 1:
                return version, files, dict(sorted(skipped.items()))
            success(rc)
            mode = type_flag(entry)
            if hardlink(entry):
                skipped["hardlink"] += 1
            elif symlink(entry):
                skipped["symlink"] += 1
            elif stat.S_ISREG(mode):
                path = filename(entry)
                if not path or not is_size_set(entry) or size(entry) < 0:
                    raise ValueError("missing regular archive file path or size")
                files.append((path.decode("utf-8"), size(entry)))
            else:
                skipped["directory" if stat.S_ISDIR(mode) else "other"] += 1
        raise ValueError("too many 7-Zip entries")
    finally:
        release(handle)


def component(path):
    lower = path.lower()
    if lower == "comgu.exe":
        return "electron_executable"
    if lower in ("licenses.chromium.html", "license.electron.txt"):
        return "electron_chromium_licenses"
    if lower in RUNTIME:
        return "chromium_runtime_resources"
    if lower.startswith("locales/"):
        return "chromium_locales"
    for prefix, tag in [
            (MXC, "mxc_sdk"), (ROOT + "tunnel/", "tunnel_resources"),
            (ROOT + "tailscale-localapi/", "tailscale_localapi"),
            (ROOT + "gemini-preview/", "gemini_gateway"),
            (ROOT + "rg/", "ripgrep_resources")]:
        if lower.startswith(prefix):
            return tag
    if re.match(re.escape(MOD) + r"@img/sharp-win32-[^/]+/lib/libvips[^/]*\.dll$", lower):
        return "libvips_native"
    if (re.match(re.escape(MOD) + r"(?:sharp|@img/sharp-[^/]+|@img/colour)/", lower)
            or lower.startswith(ROOT + "third-party-notices-sharp-win32-")):
        return "sharp_excluding_libvips_native"
    if lower == ROOT + "app.asar":
        return "opaque_app_asar"
    if lower.startswith(MOD):
        return "other_unpacked_node_modules"
    return "other_payload"


def summarize(files):
    rows, candidates = [], []
    seen = set()
    sizes, counts = Counter(), Counter()
    for raw_path, size in files:
        p = PurePosixPath(raw_path)
        path = p.as_posix()
        key = path.casefold()
        if (p.is_absolute() or ".." in p.parts or not p.parts or key in seen or not 0 <= size
                or any(ord(ch) < 32 or ch in "\\:" for ch in path)):
            raise ValueError("unsafe, ambiguous or duplicate archive member name or size")
        seen.add(key)
        tag = component(path)
        row = {"path": path, "bytes": size, "component": tag}
        rows.append(row)
        sizes[tag] += size
        counts[tag] += 1
        basename = p.name.lower()
        if (key.startswith(MXC) and basename in NOMINAL_LINUX
                or re.search(r"\.so(?:\.\d+)*$|\.dylib$", basename)):
            candidates.append(row)
    order = lambda row: (-row["bytes"], row["path"])
    rows.sort(key=order)
    return {
        "file_count": len(rows), "file_bytes": sum(sizes.values()),
        "components": {tag: {"file_count": counts[tag], "bytes": sizes[tag]} for tag in sorted(sizes)},
        "top_30_files": rows[:30],
        "foreign_os_candidates": {
            "rule": "MXC lxc-exec/unix-test-proxy or .so[.digits]*/.dylib names, not header or dependency evidence",
            "file_count": len(candidates), "bytes": sum(x["bytes"] for x in candidates),
            "files": sorted(candidates, key=order),
        },
        "regular_files": rows,
    }


def analyze(path, expected, library):
    if not re.fullmatch(r"[a-fA-F0-9]{64}", expected):
        raise ValueError("expected 64 SHA-256 hex digits")
    library = library.resolve(strict=True)
    with path.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_COPY) as mm:
        digest = hashlib.sha256(mm).hexdigest()
        if digest != expected.lower():
            raise ValueError("installer SHA-256 mismatch; no decoding attempted")
        nsis, (start, count, index) = stored_app_archive(mm)
        version, rows, skipped = libarchive_inventory(mm, start, count, library)
        report = summarize(rows)
        if not report["file_count"]:
            raise ValueError("no regular application payload members")
        # Detect changes to the mapped input during this analysis.
        if hashlib.sha256(mm).hexdigest() != digest:
            raise ValueError("installer changed during analysis")
        with library.open("rb") as f:
            decoder_digest = hashlib.file_digest(f, "sha256").hexdigest()
        return {
            "format": "comgu-windows-x64-nsis-app-static-v1",
            "artifact": path.name, "artifact_bytes": len(mm), "sha256": digest,
            "decoder_version": version, "decoder_sha256": decoder_digest,
            "nsis_offset": nsis,
            "application_archive_offset": start, "application_record_index_zero_based": index,
            "application_archive_bytes": count, "other_installer_bytes": len(mm) - count,
            "skipped_nonregular": skipped,
            **report,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installer", type=Path)
    parser.add_argument("--sha256", required=True, help="trusted published installer SHA-256")
    parser.add_argument("--system-libarchive", type=Path, required=True,
                        help="absolute path to trusted host libarchive; never an installer library")
    args = parser.parse_args()
    try:
        if not args.system_libarchive.is_absolute():
            raise ValueError("libarchive path must be absolute")
        report = analyze(args.installer, args.sha256, args.system_libarchive)
    except (OSError, ValueError, RuntimeError) as err:
        parser.exit(1, f"Static Windows size analysis failed: {err}\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
