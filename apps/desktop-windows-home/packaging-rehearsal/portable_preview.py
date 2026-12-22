"""Build the internal Windows x64 Home Preview ZIP from a same-job PE.

The reviewed runner supplies the owned empty working directory and PE receipt.
No input paths, external tools, downloads, execution or publication.
"""

import hashlib
import os
from pathlib import Path
import re
import stat
import struct
import sys
import zipfile


PROGRAM = "comgu-native-home.exe"
NOTICE = "PREVIEW.txt"
ARCHIVE = "ComGu-Native-Home-Preview-windows-x64.zip"
PREVIEW = (
    b"ComGu Native Home Preview 0.1.0 (Windows x64)\n"
    b"This is a local preview, not an installer or a ComGu replacement.\n"
    b"Requires system WebView2; launch has not been verified here.\n"
    b"No Core, CLI, MCP, Computer Use, upgrade or profile migration.\n"
)
DATE_TIME = (1980, 1, 1, 0, 0, 0)
ATTRS = (stat.S_IFREG | 0o644) << 16
PE_LIMIT = 128 * 1024 * 1024
CHUNK = 64 * 1024
LOCAL = struct.Struct("<4s5H3I2H")
END = struct.Struct("<4s4H2IH")


class Refused(ValueError):
    pass


def need(ok):
    if not ok:
        raise Refused("Windows Home Preview ZIP refused")


def validate_receipt(size, sha):
    need(type(size) is int and 200 <= size <= PE_LIMIT)
    need(isinstance(sha, str) and re.fullmatch(r"[0-9a-f]{64}", sha))


def validate_pe(source, size):
    source.seek(0)
    dos = source.read(64)
    need(len(dos) == 64 and dos[:2] == b"MZ")
    offset, = struct.unpack_from("<I", dos, 60)
    need(64 <= offset <= size - 24 - 112)
    source.seek(offset)
    header = source.read(24)
    need(len(header) == 24 and header[:4] == b"PE\0\0")
    machine, = struct.unpack_from("<H", header, 4)
    optional_len, flags = struct.unpack_from("<HH", header, 20)
    need(machine == 0x8664 and 112 <= optional_len <= size - offset - 24)
    need(flags & 2 and not flags & 0x2000 and source.read(2) == b"\x0b\x02")
    source.seek(0)


def digest_stream(source, size, target=None):
    digest = hashlib.sha256()
    left = size
    while left:
        block = source.read(min(CHUNK, left))
        need(0 < len(block) <= left)
        left -= len(block)
        digest.update(block)
        if target is not None:
            need(target.write(block) == len(block))
    need(source.read(1) == b"")
    return digest.hexdigest()


def member(name, size):
    info = zipfile.ZipInfo(name, DATE_TIME)
    info.file_size = size
    info.create_system = 3
    info.create_version = 20
    info.extract_version = 20
    info.compress_type = zipfile.ZIP_STORED
    info.external_attr = ATTRS
    return info


def verify_archive(output, size, sha):
    validate_receipt(size, sha)
    entries = ((PROGRAM, size, sha),
               (NOTICE, len(PREVIEW), hashlib.sha256(PREVIEW).hexdigest()))
    central_at = sum(LOCAL.size + len(name) + length for name, length, _ in entries)
    central_size = sum(46 + len(name) for name, _, _ in entries)
    archive_size = central_at + central_size + END.size
    need(output.seek(0, os.SEEK_END) == archive_size)
    output.seek(central_at + central_size)
    end = END.pack(b"PK\x05\x06", 0, 0, 2, 2, central_size, central_at, 0)
    need(output.read(END.size) == end)
    with zipfile.ZipFile(output, "r", allowZip64=False) as reader:
        infos = reader.infolist()
        need(len(infos) == len(entries) and reader.comment == b"")
        position = 0
        for info, (name, length, expected) in zip(infos, entries):
            need(info.filename == info.orig_filename == name and info.header_offset == position)
            need(info.flag_bits == 0 and info.compress_type == zipfile.ZIP_STORED)
            need(info.compress_size == info.file_size == length and info.date_time == DATE_TIME)
            need(info.extra == info.comment == b"" and info.external_attr == ATTRS)
            need(info.create_system == 3 and info.create_version == info.extract_version == 20)
            need(info.internal_attr == info.volume == 0)
            output.seek(position)
            # DOS time is 0 and DOS date is 33 (1980-01-01). No local extras
            # or descriptors; all encoding names are these two ASCII literals.
            local = LOCAL.pack(b"PK\x03\x04", 20, 0, 0, 0, 33, info.CRC,
                               length, length, len(name), 0)
            need(output.read(LOCAL.size) == local and output.read(len(name)) == name.encode("ascii"))
            with reader.open(info, "r") as item:
                # Reading through EOF checks zipfile's CRC as well as exact bytes.
                need(digest_stream(item, length) == expected)
            position += LOCAL.size + len(name) + length
        need(position == central_at)


def assemble(source, output, size, sha):
    validate_receipt(size, sha)
    need(output.seek(0, os.SEEK_END) == 0)
    validate_pe(source, size)
    with zipfile.ZipFile(output, "w", allowZip64=False) as writer:
        with writer.open(member(PROGRAM, size), "w") as item:
            need(digest_stream(source, size, item) == sha)
        writer.writestr(member(NOTICE, len(PREVIEW)), PREVIEW)
    verify_archive(output, size, sha)


def ordinary(observed):
    return stat.S_ISREG(observed.st_mode) and not (
        getattr(observed, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
    )


def main():
    try:
        need(sys.platform == "win32" and len(sys.argv) == 3)
        need(re.fullmatch(r"[1-9][0-9]{0,8}", sys.argv[1]))
        size, sha = int(sys.argv[1]), sys.argv[2]
        validate_receipt(size, sha)
        # Parent PS1 admits every directory in this job-owned path first.
        need(not any(Path.cwd().iterdir()))
        program = Path("..", "link-target", "x86_64-pc-windows-msvc", "release", PROGRAM)
        before = program.lstat()
        need(ordinary(before) and before.st_size == size)
        with program.open("rb") as source:
            held = os.fstat(source.fileno())
            need(ordinary(held) and held.st_size == size)
            need(before.st_ino and held.st_ino and os.path.samestat(before, held))
            with Path(ARCHIVE).open("x+b") as output:
                assemble(source, output, size, sha)
        return 0
    except (OSError, ValueError, RuntimeError, struct.error, zipfile.BadZipFile):
        return 2


if __name__ == "__main__":
    sys.exit(main())
