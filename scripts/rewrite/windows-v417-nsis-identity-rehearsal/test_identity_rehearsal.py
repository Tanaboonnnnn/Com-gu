"""Inert text-only checks. Does not find, launch or download a compiler."""
import hashlib
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).parent

# No pattern fallback. The whole ordered source surface is fixed. Prefix
# filtering alone would not exclude NSIS macros, compile-time commands,
# labels, extra sections, /D-dependent variables or implicit file actions.
EXPECTED_LINES = [
    'Unicode true',
    'Name "ComGu v4 identity rehearsal - NON-INSTALLABLE"',
    'OutFile "ComGu-v4-identity-rehearsal.NON-INSTALLABLE.exe"',
    'RequestExecutionLevel user',
    'SilentInstall silent',
    'CRCCheck force',
    'SetCompressor /FINAL zlib',
    'VIProductVersion "0.0.0.1"',
    'VIAddVersionKey /LANG=1033 "ProductName" "ComGu v4 identity rehearsal - NON-INSTALLABLE"',
    'VIAddVersionKey /LANG=1033 "FileDescription" "Build-only identity metadata. Do not run or distribute."',
    'VIAddVersionKey /LANG=1033 "FileVersion" "0.0.0.1"',
    'VIAddVersionKey /LANG=1033 "ProductVersion" "0.0.0.1"',
    'VIAddVersionKey /LANG=1033 "LegalCopyright" "Internal rehearsal; not for distribution."',
    'VIAddVersionKey /LANG=1033 "ComGuReferenceVersion" "4.1.7"',
    'VIAddVersionKey /LANG=1033 "ComGuReferenceSource" "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6"',
    'VIAddVersionKey /LANG=1033 "ComGuReferenceScope" "HKCU64"',
    'VIAddVersionKey /LANG=1033 "ComGuReferenceGuid" "9015b47f-b2d6-5ad6-97a3-d1b4a5e93850"',
    'VIAddVersionKey /LANG=1033 "ComGuLocationRole" "Software\\9015b47f-b2d6-5ad6-97a3-d1b4a5e93850"',
    'VIAddVersionKey /LANG=1033 "ComGuLocationField" "InstallLocation"',
    'VIAddVersionKey /LANG=1033 "ComGuVersionRole" "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\9015b47f-b2d6-5ad6-97a3-d1b4a5e93850"',
    'VIAddVersionKey /LANG=1033 "ComGuVersionField" "DisplayVersion"',
    'VIAddVersionKey /LANG=1033 "ComGuCompetitorRole" "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\91a49385-f194-54ae-8bf4-449ec245a7d0"',
    '',
    'Function .onInit',
    '  Abort',
    'FunctionEnd',
    '',
    'Section',
    '  Abort',
    'SectionEnd',
]
EXPECTED_SOURCE = ("\n".join(EXPECTED_LINES) + "\n").encode("ascii")


def accepts_frozen_identity_source(candidate):
    return candidate == EXPECTED_SOURCE


class TextOnlyRehearsalTests(unittest.TestCase):
    def test_whole_source_shape_frozen_and_start_and_section_are_abort_only(self):
        source = (ROOT / "rehearsal.nsi.in").read_bytes()
        self.assertTrue(accepts_frozen_identity_source(source))
        self.assertEqual(source.count(b"\n  Abort\n"), 2)
        self.assertEqual(
            hashlib.sha256(source).hexdigest(),
            "2d97e9497a6e7a8994000fb17546632451eac1065b4981a4f8edbf52c219b867",
        )

    def test_drift_in_scope_role_destination_or_abort_refuses_entire_source(self):
        for original, altered in (
            (b'RequestExecutionLevel user', b'RequestExecutionLevel highest'),
            (b'"HKCU64"', b'"HKLM64"'),
            (b'"DisplayVersion"', b'"InstallLocation"'),
            (b'.NON-INSTALLABLE.exe', b'.exe'),
            (b'  Abort', b'  Return'),
            (b'\nSection\n', b'\nSection "unexpected"\n'),
        ):
            with self.subTest(original=original):
                changed = EXPECTED_SOURCE.replace(original, altered, 1)
                self.assertNotEqual(changed, EXPECTED_SOURCE)
                self.assertFalse(accepts_frozen_identity_source(changed))

    def test_portable_release_metadata_does_not_nominate_an_observed_compiler(self):
        source = json.loads((ROOT / "compiler-source.json").read_text(encoding="ascii"))
        portable = source["portable_source"]
        self.assertEqual(source["stock_compiler_presence"], "NOT_OBSERVED")
        self.assertEqual(portable["version"], "3.13")
        self.assertEqual(portable["asset"], "nsis-3.13.zip")
        self.assertEqual(portable["url"], "https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip")
        self.assertEqual(portable["published_sha256"], "ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8")
        self.assertEqual(portable["archive_limit_bytes_if_separately_approved"], 4 * 1024 * 1024)
        self.assertEqual(portable["staged_total_limit_bytes_if_separately_approved"], 64 * 1024 * 1024)
        self.assertIsNone(portable["compiler_executable_sha256"])
        for key in ("download", "archive_bytes_verified", "compiler_signer_verified", "actual_archive_notice_inventory"):
            self.assertEqual(portable[key], "NOT_RUN")
        for key in ("compile", "runtime", "asset_upload"):
            self.assertEqual(source[key], "NOT_RUN")


if __name__ == "__main__":
    unittest.main()
