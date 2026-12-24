import gzip
import hashlib
import io
import os
from pathlib import Path
import struct
import tarfile
import tempfile
import unittest

import preview_archive as archive


def elf(machine=62, interpreter=b"/lib64/ld-linux-x86-64.so.2\0", dynamic=True):
    ident = b"\x7fELF\x02\x01\x01" + bytes(9)
    hdr = struct.pack("<16sHHIQQQIHHHHHH", ident, 3, machine, 1, 64, 64, 0, 0,
                      64, 56, 3, 0, 0, 0)
    elf_size = 64 + 3 * 56 + len(interpreter)
    load = struct.pack("<IIQQQQQQ", 1, 5, 0, 0, 0, elf_size, elf_size, 4096)
    dyn = struct.pack("<IIQQQQQQ", 2 if dynamic else 0, 4, 0, 0, 0, 8, 8, 8)
    interp = struct.pack("<IIQQQQQQ", 3, 4, 64 + 3 * 56, 0, 0,
                         len(interpreter), len(interpreter), 1)
    return hdr + load + dyn + interp + interpreter


def sha(data):
    return hashlib.sha256(data).hexdigest()


def zip_bytes(raw):
    out = io.BytesIO()
    with gzip.GzipFile(fileobj=out, mode="wb", filename="", mtime=0) as zipped:
        zipped.write(raw)
    return out.getvalue()


class PreviewArchiveTests(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)
        self.binary = self.root / archive.BINARY_NAME
        self.binary.write_bytes(elf())
        self.license = self.root / "LICENSE"
        self.license.write_bytes(b"MIT License\n\nSynthetic fixture only.\n")
        self.out = self.root / "out"
        self.out.mkdir(mode=0o700)

    def build(self, digest=None, out=None):
        if digest is None:
            digest = sha(self.binary.read_bytes())
        return archive.build(self.binary, digest, "a" * 40, self.license, out or self.out)

    def assert_no_extra_output(self):
        self.assertEqual(list(self.out.iterdir()), [])

    def test_deterministic_fixed_archive_and_receipt(self):
        report = self.build()
        alternate = self.root / "alt"
        alternate.mkdir(mode=0o700)
        self.assertEqual(self.build(out=alternate), report)
        pkg = self.out / archive.ARCHIVE_NAME
        self.assertEqual(pkg.read_bytes(), (alternate / archive.ARCHIVE_NAME).read_bytes())
        self.assertEqual(list(self.out.iterdir()), [pkg])
        self.assertEqual(report["archive"]["sha256"], sha(pkg.read_bytes()))
        self.assertEqual(report["archive"]["bytes"], pkg.stat().st_size)
        self.assertEqual(report["source_commit"], "a" * 40)
        self.assertEqual(report["kind"], "private_version_only_foundation")
        with tarfile.open(pkg, "r:gz") as tar:
            infos = tar.getmembers()
            self.assertEqual([i.name for i in infos],
                             [archive.BINARY_NAME, "LICENSE", "README.txt", "SHA256SUMS"])
            self.assertTrue(all(i.isreg() and i.uid == i.gid == i.mtime == 0 for i in infos))
            self.assertEqual([i.mode for i in infos], [0o755, 0o644, 0o644, 0o644])
            payload = {i.name: tar.extractfile(i).read() for i in infos}
        self.assertEqual(payload[archive.BINARY_NAME], self.binary.read_bytes())
        self.assertEqual(payload["LICENSE"], self.license.read_bytes())
        self.assertIn(b"Not a release, installer, or replacement", payload["README.txt"])
        self.assertEqual(
            payload["SHA256SUMS"],
            "".join(f"{sha(payload[name])}  {name}\n" for name in
                    (archive.BINARY_NAME, "LICENSE", "README.txt")).encode()
        )

    def test_rejects_untrusted_digest(self):
        with self.assertRaises(archive.ArchiveError):
            self.build(digest="f" * 64)
        self.assert_no_extra_output()

    def test_rejects_other_elf_machine_or_non_glibc_interpreter(self):
        for bad in (elf(machine=183), elf(interpreter=b"/wrong\0"), elf(dynamic=False),
                    b"\x7fELF", b"not an ELF"):
            with self.subTest(case=len(bad)):
                self.binary.write_bytes(bad)
                with self.assertRaises(archive.ArchiveError):
                    self.build()
                self.assert_no_extra_output()

    def test_rejects_out_of_range_program_header_before_output(self):
        bad = bytearray(elf())
        struct.pack_into("<Q", bad, 32, len(bad) + 16)
        self.binary.write_bytes(bad)
        with self.assertRaises(archive.ArchiveError):
            self.build()
        self.assert_no_extra_output()

    def test_rejects_oversized_input_and_nonregular_input(self):
        with self.binary.open("wb") as out:
            out.truncate(archive.MAX_BINARY_BYTES + 1)
        with self.assertRaises(archive.ArchiveError):
            self.build(digest="f" * 64)
        self.binary.unlink()
        os.mkfifo(self.binary, 0o600)
        with self.assertRaises(archive.ArchiveError):
            self.build(digest="f" * 64)
        self.assert_no_extra_output()

    def test_rejects_symlink_input_and_nonprivate_output(self):
        origin = self.root / "origin"
        self.binary.rename(origin)
        self.binary.symlink_to(origin)
        with self.assertRaises((OSError, archive.ArchiveError)):
            self.build()
        self.binary.unlink()
        origin.rename(self.binary)
        self.out.chmod(0o755)
        with self.assertRaises(archive.ArchiveError):
            self.build()
        self.assert_no_extra_output()

    def test_rejects_non_mit_license_and_license_symlink(self):
        self.license.write_bytes(b"Synthetic non-MIT label")
        with self.assertRaises(archive.ArchiveError):
            self.build()
        target = self.root / "license-target"
        self.license.rename(target)
        self.license.symlink_to(target)
        with self.assertRaises((OSError, archive.ArchiveError)):
            self.build()
        self.assert_no_extra_output()

    def test_output_never_replaces_existing_file_or_symlink(self):
        pkg = self.out / archive.ARCHIVE_NAME
        pkg.write_bytes(b"prior file")
        with self.assertRaises((OSError, archive.ArchiveError)):
            self.build()
        self.assertEqual(pkg.read_bytes(), b"prior file")
        pkg.unlink()
        sentinel = self.root / "sentinel"
        sentinel.write_bytes(b"owned")
        pkg.symlink_to(sentinel)
        with self.assertRaises((OSError, archive.ArchiveError)):
            self.build()
        self.assertTrue(pkg.is_symlink())
        self.assertEqual(sentinel.read_bytes(), b"owned")
        self.assertEqual(list(self.out.iterdir()), [pkg])

    def test_readback_rejects_forged_member_and_late_bytes(self):
        report = self.build()
        original = gzip.decompress((self.out / archive.ARCHIVE_NAME).read_bytes())
        entries = [archive.Entry(**item) for item in report["members"]]
        corrupt_data = bytearray(original)
        corrupt_data[512] ^= 1
        corrupt_header = bytearray(original)
        corrupt_header[0] ^= 1
        for bad in (bytes(corrupt_data), bytes(corrupt_header), original + b"x"):
            with self.subTest(size=len(bad)), self.assertRaises(archive.ArchiveError):
                data = zip_bytes(bad)
                archive.verify_archive(io.BytesIO(data), len(data), entries)
        with self.assertRaises(archive.ArchiveError):
            archive.verify_archive(io.BytesIO(b""), archive.MAX_ARCHIVE_BYTES + 1, entries)
        compressed = zip_bytes(original)
        with self.assertRaises(archive.ArchiveError):
            archive.verify_archive(io.BytesIO(compressed), len(compressed) - 1, entries)


if __name__ == "__main__":
    unittest.main()
