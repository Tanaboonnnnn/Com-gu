import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import catalog_v417 as catalog


def sample_header(machine=0x8664, magic=0x20B, flags=0x0002, certificate=(0, 0)):
    header = bytearray(512)
    header[:2] = b"MZ"
    struct.pack_into("<I", header, 60, 64)
    header[64:68] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", header, 68, machine, 2, 0, 0, 0, 240, flags)
    opt = 88
    directory = {0x10B: 96, 0x20B: 112}[magic]
    struct.pack_into("<H", header, opt, magic)
    struct.pack_into("<I", header, opt + directory - 4, 16)
    struct.pack_into("<II", header, opt + directory + 32, *certificate)
    return header


class CatalogBoundaryTests(unittest.TestCase):
    def test_literal_file_name_and_directory_marker_without_rewriting(self):
        self.assertEqual(
            catalog.member(b"resources/app.asar", False),
            ("resources/app.asar", ("resources", "app.asar")),
        )
        self.assertEqual(catalog.member(b"Resources/", True), ("Resources/", ("resources",)))
        self.assertEqual(catalog.member(b"resources", True), ("resources", ("resources",)))

    def test_unsafe_names_not_normalized_to_a_target(self):
        for name in (
            b"/ComGu.exe",
            b"./ComGu.exe",
            b"../ComGu.exe",
            b"resources//app.asar",
            b"resources/app.asar/",
            b"resources/app.asar.",
            b"resources/app.asar ",
            b"resources/app.asar:metadata",
            b"resources\\app.asar",
            b"CON",
            b"COM1.txt",
            b"resources/\x7fitem",
            b"resources/\xffitem",
        ):
            with self.subTest(name=name), self.assertRaises(ValueError):
                catalog.member(name, False)
        with self.assertRaises(ValueError):
            catalog.member(b"resources//", True)

    def test_pe_requires_real_bounded_executable_shape_not_name_or_dll(self):
        self.assertEqual(
            catalog.pe(sample_header(), 512, 0x8664, 0x20B), "no_embedded_certificate_table"
        )
        for header in (
            sample_header(magic=0x10B),
            sample_header(machine=0x14C),
            sample_header(flags=0x2002),
            sample_header(flags=0),
            sample_header(certificate=(400, 140)),
        ):
            with self.assertRaises(ValueError):
                catalog.pe(header, 512, 0x8664, 0x20B)

    def test_certificate_metadata_is_not_verified_publisher(self):
        self.assertEqual(
            catalog.pe(sample_header(certificate=(400, 24)), 512, 0x8664, 0x20B),
            "embedded_certificate_table_present_unverified",
        )

    def test_fixed_offsets_fill_one_owned_buffer_without_consuming_file_cursor(self):
        payload = b"not_an_installer"
        with tempfile.TemporaryFile() as file:
            file.write(payload)
            file.flush()
            with patch.object(catalog, "SETUP_SIZE", len(payload)), patch.object(catalog, "BLOCK", 7):
                result = catalog.collect_setup(file)
            self.assertIsInstance(result, bytearray)
            self.assertEqual(result, payload)
            self.assertEqual(file.tell(), len(payload))

    def test_owned_reader_refuses_short_and_overlong_streams(self):
        for data, message in [(b"abc", "short"), (b"12345", "beyond")]:
            with self.subTest(data=data), tempfile.TemporaryFile() as file:
                file.write(data)
                file.flush()
                with patch.object(catalog, "SETUP_SIZE", 4), self.assertRaisesRegex(ValueError, message):
                    catalog.collect_setup(file)

    def test_exact_length_wrong_setup_refuses_before_decoder(self):
        script = Path(catalog.__file__)
        with tempfile.TemporaryFile() as file:
            os.ftruncate(file.fileno(), catalog.SETUP_SIZE)
            # Reopen only this inert, private fixture through a read-only fd.
            with open(f"/proc/self/fd/{file.fileno()}", "rb") as read_only:
                result = subprocess.run(
                    ["/usr/bin/python3", "-I", "-B", "-S", str(script)],
                    stdin=read_only, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                    timeout=5, check=False, env={"PATH":"/usr/bin:/bin", "LC_ALL":"C", "LANG":"C"},
                )
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"published setup SHA-256 mismatch", result.stderr)

    def test_no_caller_supplied_path_argument(self):
        result = subprocess.run(
            ["/usr/bin/python3", "-I", "-B", "-S", str(Path(catalog.__file__)), "fixture-name"],
            input=b"", stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=5, check=False,
            env={"PATH":"/usr/bin:/bin","LC_ALL":"C","LANG":"C"},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"no arguments", result.stderr)


if __name__ == "__main__":
    unittest.main()
