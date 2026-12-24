"""Private build-only archive of the Linux x64 native CLI version foundation."""

import argparse
from contextlib import contextmanager
from dataclasses import asdict, dataclass
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import secrets
import stat
import struct
import sys
import tarfile
import zlib

BINARY_NAME = "comgu-v5-cli-foundation"
ARCHIVE_NAME = f"{BINARY_NAME}-linux-x64.internal.tar.gz"
MAX_BINARY_BYTES = 8 * 1024 * 1024
MAX_LICENSE_BYTES = 32 * 1024
MAX_ARCHIVE_BYTES = MAX_BINARY_BYTES + 64 * 1024
MEMBERS = (BINARY_NAME, "LICENSE", "README.txt", "SHA256SUMS")
MODES = (0o755, 0o644, 0o644, 0o644)
INTERPRETER = b"/lib64/ld-linux-x86-64.so.2\0"
README = (
    b"ComGu native CLI foundation: private Linux x64 build evidence.\n"
    b"Version reporting only. Not a release, installer, or replacement.\n"
    b"No Core, status, settings migration, provider tools, or Node runtime is included.\n"
    b"This binary uses system libraries and the GNU ELF interpreter.\n"
)
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
GIT_SHA = re.compile(r"[0-9a-f]{40}\Z")
BLOCK = tarfile.BLOCKSIZE
RECORD = tarfile.RECORDSIZE
GZIP_HEADER = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff"


class ArchiveError(RuntimeError):
    """A fixed, path-free pack or verification error."""


@dataclass(frozen=True)
class Entry:
    name: str
    bytes: int
    sha256: str
    mode: int

    def header(self):
        info = tarfile.TarInfo(self.name)
        info.size, info.mode = self.bytes, self.mode
        info.uid = info.gid = info.mtime = 0
        info.uname = info.gname = ""
        return info


def bytes_entry(name, payload):
    return Entry(name, len(payload), hashlib.sha256(payload).hexdigest(), 0o644)


def read_exact(source, size):
    data = source.read(size)
    if len(data) != size:
        raise ArchiveError("incomplete bounded input")
    return data


def stream_digest(source, remaining):
    digest = hashlib.sha256()
    while remaining:
        part = read_exact(source, min(remaining, 64 * 1024))
        digest.update(part)
        remaining -= len(part)
    return digest.hexdigest()


@contextmanager
def open_bounded(path, maximum):
    flags = os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW | os.O_CLOEXEC
    with os.fdopen(os.open(path, flags), "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= maximum:
            raise ArchiveError("input is not a bounded regular file")
        yield source, info.st_size


def check_elf(source, size):
    if size < 64:
        raise ArchiveError("ELF64 header absent")
    ident, kind, machine, version, entrypoint, start, _, _, ehsize, phsize, count, *_ = (
        struct.unpack("<16sHHIQQQIHHHHHH", read_exact(source, 64))
    )
    if (
        ident[:7] != b"\x7fELF\x02\x01\x01" or ident[7] not in (0, 3)
        or kind not in (2, 3) or machine != 62 or version != 1
        or not entrypoint or ehsize != 64 or phsize != 56 or not 1 <= count <= 128
        or not 64 <= start <= size - phsize * count
    ):
        raise ArchiveError("not an admissible Linux x64 ELF header")
    interp = []
    dynamic = False
    executable_load = False
    source.seek(start)
    for _ in range(count):
        typ, flags, offset, address, _, extent, memory, _ = struct.unpack(
            "<IIQQQQQQ", read_exact(source, phsize)
        )
        if typ in (1, 2, 3) and (offset > size or extent > size - offset):
            raise ArchiveError("invalid ELF segment extent")
        if typ == 1:
            if extent > memory:
                raise ArchiveError("invalid ELF load segment")
            executable_load |= bool(flags & 1) and address <= entrypoint < address + extent
        elif typ == 2:
            dynamic |= extent > 0
        elif typ == 3:
            interp.append((offset, extent))
    if not executable_load or not dynamic or len(interp) != 1:
        raise ArchiveError("expected a dynamically linked executable")
    offset, extent = interp[0]
    source.seek(offset)
    if extent != len(INTERPRETER) or read_exact(source, extent) != INTERPRETER:
        raise ArchiveError("unexpected GNU ELF interpreter")
    source.seek(0)


def verify_archive(source, archive_size, entries):
    if not 0 < archive_size <= MAX_ARCHIVE_BYTES:
        raise ArchiveError("archive size outside private bounds")
    if tuple(e.name for e in entries) != MEMBERS or tuple(e.mode for e in entries) != MODES:
        raise ArchiveError("unexpected fixed manifest")
    caps = (MAX_BINARY_BYTES, MAX_LICENSE_BYTES, len(README), 1024)
    if any(not 0 < e.bytes <= cap or not SHA256.fullmatch(e.sha256)
           for e, cap in zip(entries, caps)):
        raise ArchiveError("manifest size or digest outside private bounds")
    if source.seek(0, os.SEEK_END) != archive_size:
        raise ArchiveError("archive length differs from verification input")
    source.seek(0)
    if read_exact(source, len(GZIP_HEADER)) != GZIP_HEADER:
        raise ArchiveError("noncanonical gzip header")
    source.seek(0)
    try:
        with gzip.GzipFile(fileobj=source, mode="rb") as raw:
            consumed = 0
            for entry in entries:
                want = entry.header().tobuf(tarfile.USTAR_FORMAT, "ascii")
                if read_exact(raw, BLOCK) != want:
                    raise ArchiveError("unexpected tar member metadata")
                if stream_digest(raw, entry.bytes) != entry.sha256:
                    raise ArchiveError("tar member digest mismatch")
                pad = -entry.bytes % BLOCK
                if read_exact(raw, pad) != bytes(pad):
                    raise ArchiveError("nonzero tar padding")
                consumed += BLOCK + entry.bytes + pad
            end = 2 * BLOCK + (-(consumed + 2 * BLOCK) % RECORD)
            if read_exact(raw, end) != bytes(end) or raw.read(1):
                raise ArchiveError("unexpected tar end or trailing content")
    except (OSError, EOFError, zlib.error) as error:
        raise ArchiveError("archive decompression rejected") from error


def write_verified(staged, binary, entries, license_bytes, sums):
    with gzip.GzipFile(fileobj=staged, filename="", mode="wb", compresslevel=9, mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode="w|", format=tarfile.USTAR_FORMAT) as tar:
            sources = (binary, io.BytesIO(license_bytes), io.BytesIO(README), io.BytesIO(sums))
            for entry, source in zip(entries, sources):
                tar.addfile(entry.header(), source)
    staged.flush()
    os.fsync(staged.fileno())
    length = os.fstat(staged.fileno()).st_size
    verify_archive(staged, length, entries)
    staged.seek(0)
    return {"name": ARCHIVE_NAME, "bytes": length, "sha256": stream_digest(staged, length)}


def publish_private(output_dir, binary, entries, license_bytes, sums):
    dflags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
    fd = os.open(output_dir, dflags)
    try:
        directory = os.fstat(fd)
        if directory.st_uid != os.geteuid() or stat.S_IMODE(directory.st_mode) != 0o700:
            raise ArchiveError("output must be a caller-owned private directory")
        temporary = f".cli-archive-{secrets.token_hex(16)}"
        flags = os.O_CREAT | os.O_EXCL | os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW
        with os.fdopen(os.open(temporary, flags, 0o600, dir_fd=fd), "w+b") as staged:
            identity = os.fstat(staged.fileno())
            try:
                if stat.S_IMODE(identity.st_mode) != 0o600:
                    raise ArchiveError("private staging mode is not 0600")
                report = write_verified(staged, binary, entries, license_bytes, sums)
                if not os.path.samestat(identity, os.stat(temporary, dir_fd=fd, follow_symlinks=False)):
                    raise ArchiveError("private staging identity changed")
                os.link(temporary, ARCHIVE_NAME, src_dir_fd=fd, dst_dir_fd=fd, follow_symlinks=False)
                if not os.path.samestat(identity, os.stat(ARCHIVE_NAME, dir_fd=fd, follow_symlinks=False)):
                    raise ArchiveError("archive identity changed")
                return report
            finally:
                observed = os.stat(temporary, dir_fd=fd, follow_symlinks=False)
                if os.path.samestat(identity, observed):
                    os.unlink(temporary, dir_fd=fd)
    finally:
        os.close(fd)


def build(binary, expected, source_commit, license_path, output_dir):
    if sys.platform != "linux" or os.uname().machine != "x86_64":
        raise ArchiveError("this private proof requires a Linux x64 host")
    if binary.name != BINARY_NAME or not SHA256.fullmatch(expected) or not GIT_SHA.fullmatch(source_commit):
        raise ArchiveError("expected the named private binary and pinned digests")
    with open_bounded(license_path, MAX_LICENSE_BYTES) as (notice, length):
        license_bytes = read_exact(notice, length)
        if not license_bytes.startswith(b"MIT License\n") or notice.read(1):
            raise ArchiveError("expected the checked-out project MIT notice")
    with open_bounded(binary, MAX_BINARY_BYTES) as (source, length):
        if stream_digest(source, length) != expected or source.read(1):
            raise ArchiveError("binary differs from the trusted build digest")
        source.seek(0)
        check_elf(source, length)
        first = [
            Entry(BINARY_NAME, length, expected, 0o755),
            bytes_entry("LICENSE", license_bytes),
            bytes_entry("README.txt", README),
        ]
        sums = "".join(f"{e.sha256}  {e.name}\n" for e in first).encode("ascii")
        entries = [*first, bytes_entry("SHA256SUMS", sums)]
        outer = publish_private(output_dir, source, entries, license_bytes, sums)
    return {
        "schema": 1,
        "kind": "private_version_only_foundation",
        "source_commit": source_commit,
        "target": "x86_64-unknown-linux-gnu",
        "interpreter": INTERPRETER[:-1].decode("ascii"),
        "archive": outer,
        "members": [asdict(e) for e in entries],
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--binary-sha256", required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args(argv)
    notice = Path(__file__).resolve().parents[3] / "LICENSE"
    try:
        report = build(args.binary, args.binary_sha256, args.source_commit, notice, args.output_dir)
    except ArchiveError as error:
        print(str(error), file=sys.stderr)
        return 1
    except OSError:
        print("private archive I/O rejected", file=sys.stderr)
        return 1
    print(json.dumps(report, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
