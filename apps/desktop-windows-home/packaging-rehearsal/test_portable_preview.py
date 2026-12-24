"""In-memory tests for the fixed Windows Home Preview archive."""

import hashlib
import io
from pathlib import Path
import runpy
import struct
import unittest
import warnings
import zipfile


def inert_pe(machine=0x8664, magic=0x20B, flags=2):
    data = bytearray(224)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 64)
    struct.pack_into("<4sHHIIIHH", data, 64,
                     b"PE\0\0", machine, 0, 0, 0, 0, 112, flags)
    struct.pack_into("<H", data, 88, magic)
    return bytes(data)


def digest(data):
    return hashlib.sha256(data).hexdigest()


class PreviewArchiveTests(unittest.TestCase):
    def assemble(self, payload=None, expected_size=None, expected_sha=None):
        data = inert_pe() if payload is None else payload
        output = io.BytesIO()
        TOOL["assemble"](
            io.BytesIO(data), output,
            len(data) if expected_size is None else expected_size,
            digest(data) if expected_sha is None else expected_sha,
        )
        return output.getvalue()

    def verify(self, data):
        payload = inert_pe()
        TOOL["verify_archive"](io.BytesIO(data), len(payload), digest(payload))

    def test_exact_members_fixed_metadata_and_digest(self):
        first = self.assemble()
        self.assertEqual(first[:4], b"PK\x03\x04")
        self.assertEqual(first, self.assemble())
        self.verify(first)
        with zipfile.ZipFile(io.BytesIO(first)) as archive:
            self.assertEqual(archive.namelist(), ["comgu-native-home.exe", "PREVIEW.txt"])
            self.assertEqual(archive.read("comgu-native-home.exe"), inert_pe())
            notice = archive.read("PREVIEW.txt")
            self.assertIn(b"0.1.0", notice)
            self.assertIn(b"not an installer", notice)
            for entry in archive.infolist():
                self.assertEqual(entry.compress_type, zipfile.ZIP_STORED)
                self.assertEqual(entry.date_time, (1980, 1, 1, 0, 0, 0))
                self.assertEqual(entry.extra, b"")
                self.assertFalse(entry.is_dir())

    def test_non_amd64_non_pe32_plus_or_dll_is_refused(self):
        for data in (inert_pe(machine=0xAA64), inert_pe(magic=0x10B),
                     inert_pe(flags=0x2002)):
            with self.subTest(data=data[64:90].hex()):
                with self.assertRaises(TOOL["Refused"]):
                    self.assemble(payload=data)

    def test_invalid_pe_offsets_and_sizes_are_refused(self):
        invalid_offset = bytearray(inert_pe())
        struct.pack_into("<I", invalid_offset, 60, 0xFFFFFFFF)
        for data in (b"not a PE", inert_pe()[:140], bytes(invalid_offset)):
            with self.subTest(size=len(data)):
                with self.assertRaises(TOOL["Refused"]):
                    self.assemble(payload=data)
        with self.assertRaises(TOOL["Refused"]):
            self.assemble(expected_size=128 * 1024 * 1024 + 1)

    def test_wrong_payload_digest_truncation_and_extra_bytes(self):
        payload = inert_pe()
        entries = ((payload, len(payload), "0" * 64),
                   (payload[:-1], len(payload), digest(payload)),
                   (payload + b"x", len(payload), digest(payload)))
        for data, size, expected in entries:
            with self.subTest(size=len(data), expected=expected):
                with self.assertRaises(TOOL["Refused"]):
                    self.assemble(data, size, expected)

    def test_nonempty_archive_target_is_refused(self):
        output = io.BytesIO(b"existing")
        with self.assertRaises(TOOL["Refused"]):
            TOOL["assemble"](io.BytesIO(inert_pe()), output, 224, digest(inert_pe()))
        self.assertEqual(output.getvalue(), b"existing")

    def test_extra_duplicate_and_path_members_refused(self):
        original = self.assemble()
        for name in ("extra.txt", "PREVIEW.txt", "../bad.txt"):
            with self.subTest(name=name), warnings.catch_warnings():
                warnings.simplefilter("ignore", UserWarning)
                altered = io.BytesIO(original)
                with zipfile.ZipFile(altered, "a") as archive:
                    archive.writestr(name, b"text")
                with self.assertRaises(TOOL["Refused"]):
                    self.verify(altered.getvalue())

    def test_same_size_nonallowlisted_member_name_is_refused(self):
        changed = bytearray(self.assemble())
        local_name = 30 + len("comgu-native-home.exe") + 224 + 30
        central_name = changed.index(b"PREVIEW.txt", local_name + len("PREVIEW.txt"))
        changed[local_name] = ord("X")
        changed[central_name] = ord("X")
        with self.assertRaises(TOOL["Refused"]):
            self.verify(bytes(changed))

    def test_corrupt_archive_member_and_local_crc_refused(self):
        original = self.assemble()
        payload_at = 30 + len("comgu-native-home.exe")
        for offset, error in ((payload_at + 96, zipfile.BadZipFile),
                              (14, TOOL["Refused"])):
            with self.subTest(offset=offset):
                changed = bytearray(original)
                changed[offset] ^= 1
                with self.assertRaises(error):
                    self.verify(bytes(changed))

    def test_extra_trailer_or_wrong_sha_refused(self):
        original = self.assemble()
        with self.assertRaises(TOOL["Refused"]):
            self.verify(original + b"x")
        with self.assertRaises(TOOL["Refused"]):
            TOOL["verify_archive"](io.BytesIO(original), 224, "0" * 64)


if __name__ == "__main__":
    TOOL = runpy.run_path(str(Path(__file__).with_name("portable_preview.py")))
    unittest.main()
