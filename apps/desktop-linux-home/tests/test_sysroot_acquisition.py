"""Synthetic regular-file and shape tests. No downloaded bytes or external processes."""
import hashlib
from pathlib import Path
import tempfile
import unittest
import sys

sys.path.insert(0, str(Path(__file__).parent.parent))
from sysroot_acquisition import Refused, verify_archives


class PrivateArchiveTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.archive = Path(temporary.name)
        self.leaves = {"fake-one_1.0_all.deb": b"not a real package",
                       "fake-two_2.0_amd64.deb": b"another inert fixture"}
        self.expected = {name: (len(data), hashlib.sha256(data).hexdigest())
                         for name, data in self.leaves.items()}
        for name, data in self.leaves.items():
            (self.archive / name).write_bytes(data)
        (self.archive / "lock").touch(mode=0o640)
        (self.archive / "partial").mkdir(mode=0o700)

    def test_exact_fresh_regular_set_and_stable_receipt(self):
        verify = lambda: verify_archives(self.archive, self.expected)
        result = verify()
        self.assertEqual(result[:2], (2, sum(len(data) for data in self.leaves.values())))
        self.assertRegex(result[2], r"^[0-9a-f]{64}$")
        self.assertEqual(verify(), result)

    def test_unexpected_package_or_partial_are_refused(self):
        extra = self.archive / "extra_3.0_all.deb"
        extra.write_bytes(b"inert sibling")
        with self.assertRaisesRegex(Refused, "^ARCHIVE_ENTRY_COUNT$"):
            verify_archives(self.archive, self.expected)
        extra.unlink()
        (self.archive / "partial" / "unfinished").write_bytes(b"inert")
        with self.assertRaisesRegex(Refused, "^ARCHIVE_ENTRY_COUNT$"):
            verify_archives(self.archive, self.expected)

    def test_malformed_local_file_never_counts_as_payload(self):
        first = self.archive / next(iter(self.leaves))
        first.write_bytes(b"short")
        with self.assertRaisesRegex(Refused, "^PAYLOAD_PROFILE$"):
            verify_archives(self.archive, self.expected)
        first.write_bytes(b"x" * next(iter(self.expected.values()))[0])
        with self.assertRaisesRegex(Refused, "^PAYLOAD_SHA256$"):
            verify_archives(self.archive, self.expected)
        first.unlink()
        first.symlink_to(next(name for name in self.leaves if name != first.name))
        with self.assertRaisesRegex(Refused, "^PAYLOAD_PROFILE$"):
            verify_archives(self.archive, self.expected)


if __name__ == "__main__":
    unittest.main()
