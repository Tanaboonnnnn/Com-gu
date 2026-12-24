"""Tiny invented ZIP data and explicit NOT_RUN controls; no release input."""
import hashlib
import io
import json
import stat
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile
from pathlib import Path

import audit_portable_zip as audit


def fixture(entries):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", zipfile.ZIP_DEFLATED) as z:
        for name, value in entries.items():
            z.writestr(name, value)
    return stream.getvalue()


def required():
    return {
        name: ("invented text only: " + name).encode("ascii")
        for name in audit.REQUIRED
    }


class ArchiveOnlyTests(unittest.TestCase):
    def test_fixed_members_hash_only_and_optional_dll_is_not_a_compiler_decision(self):
        files = required()
        files[audit.ROOT + "Bin/zlib1.dll"] = b"invented optional dependency bytes"
        files[audit.ROOT + "Plugins/not-a-tool.dll"] = b"other entry, no output"
        result = audit.inspect_pinned_layout(fixture(files))
        self.assertEqual(result["audited_members"].keys(), audit.REQUIRED.keys() | audit.OPTIONAL.keys())
        for name, row in result["audited_members"].items():
            self.assertEqual(row, {"bytes": len(files[name]), "sha256": hashlib.sha256(files[name]).hexdigest()})
        receipt = audit.outcome("READY_FOR_REVIEW")
        for field in ("compiler_execution", "compiler_platform_or_imports", "license_obligations_review",
                      "signer_authentication", "compiler_closure_and_staging_approval", "file_extraction"):
            self.assertEqual(receipt[field], "NOT_RUN")

    def test_missing_and_selected_case_alias_are_refused(self):
        files = required()
        name = audit.ROOT + "Bin/makensis.exe"
        value = files.pop(name)
        with self.assertRaisesRegex(audit.Refused, "minimum_members_missing"):
            audit.inspect_pinned_layout(fixture(files))
        files[audit.ROOT + "Bin/MAKENSIS.exe"] = value
        with self.assertRaisesRegex(audit.Refused, "selected_name_alias"):
            audit.inspect_pinned_layout(fixture(files))

    def test_duplicate_case_path_components_special_metadata_and_extra_bounds(self):
        files = required()
        files[audit.ROOT + "bin/MAKENSIS.exe"] = b"duplicate role"
        with self.assertRaisesRegex(audit.Refused, "duplicate_or_case_alias"):
            audit.inspect_pinned_layout(fixture(files))
        for candidate in ("../name", "Bin//name", "Bin/name:alias", "Bin/filename.", "Bin/LPT2.txt"):
            with self.subTest(candidate=candidate), self.assertRaises(audit.Refused):
                audit.path_key(zipfile.ZipInfo(audit.ROOT + candidate))
        special = zipfile.ZipInfo(audit.ROOT + "Bin/inert")
        special.external_attr = stat.S_IFLNK << 16
        with self.assertRaisesRegex(audit.Refused, "link_or_special_member"):
            audit.path_key(special)
        with self.assertRaisesRegex(audit.Refused, "unsupported_zip_extra"):
            audit.inspect_extra(struct.pack("<HH", 0x0001, 0))

    def test_measured_central_count_must_match_and_member_caps_apply(self):
        data = bytearray(fixture(required()))
        end = data.rfind(b"PK\x05\x06")
        struct.pack_into("<HH", data, end + 8, 2, 2)
        with self.assertRaisesRegex(audit.Refused, "central_record_count_mismatch"):
            audit.central_bounds(data)
        files = required()
        name = audit.ROOT + "COPYING"
        files[name] = b" " * (audit.REQUIRED[name] + 1)
        with self.assertRaisesRegex(audit.Refused, "selected_member_bound"):
            audit.inspect_pinned_layout(fixture(files))

    def test_local_conflict_and_missing_required_precede_every_selected_read(self):
        files = required()
        wrong_name = bytearray(fixture(files))
        self.assertEqual(wrong_name[:4], b"PK\x03\x04")
        wrong_name[30] = ord("X")
        with patch.object(audit, "hash_member") as reader:
            with self.assertRaisesRegex(audit.Refused, "local_header_conflict"):
                audit.inspect_pinned_layout(wrong_name)
            reader.assert_not_called()
            files.pop(audit.ROOT + "COPYING")
            with self.assertRaisesRegex(audit.Refused, "minimum_members_missing"):
                audit.inspect_pinned_layout(fixture(files))
            reader.assert_not_called()

    def test_descriptor_flag_is_refused_before_selected_reads(self):
        files = required()
        files[audit.ROOT + "inert-unselected.txt"] = b"only metadata control"
        original = fixture(files)
        with zipfile.ZipFile(io.BytesIO(original)) as archive:
            local, central = archive.infolist()[-1].header_offset, archive.start_dir
            for info in archive.infolist()[:-1]:
                _, name_size, extra_size, comment_size = struct.unpack_from("<4H", original, central + 26)
                self.assertEqual(name_size, len(info.orig_filename))
                central += 46 + name_size + extra_size + comment_size
        self.assertEqual(original[central:central + 4], b"PK\x01\x02")
        for local_flag, central_flag, reason in (
            (True, True, "data_descriptor_unsupported"),
            (False, True, "data_descriptor_unsupported"),
            (True, False, "local_header_conflict"),
        ):
            with self.subTest(local_flag=local_flag, central_flag=central_flag):
                data = bytearray(original)
                for enabled, field in ((local_flag, local + 6), (central_flag, central + 8)):
                    if enabled:
                        flag, = struct.unpack_from("<H", data, field)
                        struct.pack_into("<H", data, field, flag | 0x0008)
                with patch.object(audit, "hash_member") as reader:
                    with self.assertRaisesRegex(audit.Refused, reason):
                        audit.inspect_pinned_layout(data)
                    reader.assert_not_called()

    def test_local_crc_and_both_size_fields_must_match_before_selected_reads(self):
        original = fixture(required())
        for field in (14, 18, 22):
            with self.subTest(field=field):
                data = bytearray(original)
                data[field] ^= 1
                with patch.object(audit, "hash_member") as reader:
                    with self.assertRaisesRegex(audit.Refused, "local_size_conflict"):
                        audit.inspect_pinned_layout(data)
                    reader.assert_not_called()

    def test_zip_reader_checks_decoded_crc_even_when_header_fields_agree(self):
        data = bytearray(fixture(required()))
        central, _ = audit.central_bounds(data)
        self.assertEqual(data[:4], b"PK\x03\x04")
        self.assertEqual(data[central:central + 4], b"PK\x01\x02")
        # Inert fixture metadata only: both CRC fields remain identical.
        data[14] ^= 1
        data[central + 16] ^= 1
        with self.assertRaisesRegex(zipfile.BadZipFile, "Bad CRC-32"):
            audit.inspect_pinned_layout(data)

    def test_unapproved_synthetic_archive_cannot_produce_ready_receipt_from_cli(self):
        with tempfile.TemporaryFile() as data:
            data.write(fixture(required()))
            data.flush()
            with open(f"/proc/self/fd/{data.fileno()}", "rb") as read_only:
                r = subprocess.run(
                    ["/usr/bin/python3", "-I", "-B", "-S", str(Path(audit.__file__))],
                    stdin=read_only, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=5,
                    check=False, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C"},
                )
        self.assertEqual(r.returncode, 2)
        self.assertFalse(r.stderr)
        actual = json.loads(r.stdout)
        self.assertEqual(actual["status"], "NOT_RUN")
        self.assertEqual(actual["reason"], "outer_digest_mismatch")
        self.assertNotIn("audited_members", actual)


if __name__ == "__main__":
    unittest.main()
