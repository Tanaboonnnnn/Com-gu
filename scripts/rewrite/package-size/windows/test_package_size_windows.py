import hashlib
import struct
import unittest
import zlib
from pathlib import Path
from unittest.mock import patch

from package_size_windows import MXC, NSIS_SIG, SEVEN_ZIP, analyze, component, stored_app_archive, summarize


def seven_header():
    # Structurally valid boundary fixture; not a real 7-Zip file.
    header = b"fiction"
    start = struct.pack("<QQI", 0, len(header), zlib.crc32(header))
    return SEVEN_ZIP + b"\x00\x04" + struct.pack("<I", zlib.crc32(start)) + start + header


def nsis(*records):
    stub = bytearray(512)
    stub[:2] = b"MZ"
    struct.pack_into("<I", stub, 0x3c, 0x40)
    stub[0x40:0x44] = b"PE\x00\x00"
    data = b"".join(struct.pack("<I",len(r) | (0x80000000 if compressed else 0))+r
                    for r, compressed in records)
    return bytes(stub) + struct.pack("<I16sII", 0, NSIS_SIG, 3, 28 + len(data) + 4) + data + b"xxxx"


class StaticInventoryTests(unittest.TestCase):
    def test_valid_stored_record_with_other_data_ignored(self):
        a = seven_header()
        n = nsis((b"abc", True), (a, False), (b"gh", True))
        self.assertEqual((512, (551, len(a), 1)), stored_app_archive(n))

    def test_header_crc_and_length_and_pe_check(self):
        archive = nsis((seven_header(), False))
        cases = [archive[:-1], b"NZ"+archive[2:], archive[:64]+b"NOPE"+archive[68:],
                 archive[:-5]+b"X"+archive[-4:], nsis((seven_header() + b"x", False))]
        for malformed in cases:
            with self.subTest(case=hashlib.sha256(malformed).hexdigest()), self.assertRaises(ValueError):
                stored_app_archive(malformed)

    def test_not_detected_in_compressed_record_or_ambiguous(self):
        a = seven_header()
        for malformed in (nsis((a, True)), nsis((a, False),(a, False))):
            with self.assertRaises(ValueError):
                stored_app_archive(malformed)

    def test_hash_mismatch_does_not_invoke_native_parser(self):
        p = Path(__file__).resolve()
        with patch("package_size_windows.libarchive_inventory") as parser:
            with self.assertRaisesRegex(ValueError, "mismatch"):
                analyze(p, "0"*64, p)
            parser.assert_not_called()

    def test_classification_and_subtotal(self):
        files = [(MXC + "bin/x64/lxc-exec", 9), (MXC + "bin/x64/wxc.exe", 7),
                 ("resources/tunnel/a.exe", 6), ("resources/tailscale-localapi/a.exe", 6),
                 ("libGLESv2.dll", 6), ("b.MD", 6), ("docs/a.so.6",1)]
        out = summarize(files)
        self.assertEqual(41, out["file_bytes"])
        self.assertEqual(10, out["foreign_os_candidates"]["bytes"])
        self.assertEqual(16, out["components"]["mxc_sdk"]["bytes"])
        self.assertEqual(6, out["components"]["chromium_runtime_resources"]["bytes"])
        self.assertEqual(sorted(r["path"] for r in out["top_30_files"] if r["bytes"] == 6),
                         [r["path"] for r in out["top_30_files"] if r["bytes"] == 6])
        self.assertEqual("libvips_native",
                         component("resources/app.asar.unpacked/node_modules/@img/sharp-win32-x64/lib/libvips-42.dll"))
        self.assertEqual("sharp_excluding_libvips_native",
                         component("resources/THIRD-PARTY-NOTICES-sharp-win32-x64.md"))
        self.assertEqual(sum(r["bytes"] for r in out["components"].values()), out["file_bytes"])

    def test_top_30_limit_and_reject_duplicates(self):
        out = summarize([(f"f{n:02}",1) for n in reversed(range(33))])
        self.assertEqual([f"f{n:02}" for n in range(30)], [r["path"] for r in out["top_30_files"]])
        for bad in ("./A.exe", "/b.exe", "../b.exe", "a:b.exe", "a\\b.exe"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                summarize([("a.exe", 5), (bad, 3)])


if __name__ == "__main__":
    unittest.main()
