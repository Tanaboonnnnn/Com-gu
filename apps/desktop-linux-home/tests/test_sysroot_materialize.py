"""Pure and Linux-only checks for the private sysroot materializer."""
import io
import json
import os
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP))
for _name in ("O_DIRECTORY", "O_NOFOLLOW", "O_CLOEXEC", "O_NONBLOCK"):
    if not hasattr(os, _name):
        setattr(os, _name, 0)
import sysroot_materialize as materialize


def synthetic_receipt(count=425, witness=0):
    archives = []
    for index in range(count):
        name = f"pkg{index:03d}"
        archives.append({
            "package": name,
            "version": "1.0",
            "architecture": "amd64",
            "component": "main",
            "cache_name": f"{name}_1.0_amd64.deb",
            "size": 1024,
            "sha256": "0" * 64,
            "location": "archives",
        })
    if witness:
        archives.append({
            "package": "base-files",
            "version": "13ubuntu10",
            "architecture": "amd64",
            "component": "main",
            "cache_name": "base-files_13ubuntu10_amd64.deb",
            "size": 1024,
            "sha256": "1" * 64,
            "location": "alias-witness",
        })
    return {
        "schema": "comgu-noble-layout-receipt-v1",
        "layout_sha256": "2" * 64,
        "raw_tar_bytes": 742963200,
        "header_blocks": 31874,
        "projected": 4449,
        "primary_packages": count,
        "supplemental_root_packages": witness,
        "payload_set_sha256": "3" * 64,
        "manifest_sha256": "4" * 64,
        "archives": archives,
    }


class PureChecks(unittest.TestCase):
    def test_control_parser_reads_exact_fields_and_refuses_malformed_input(self):
        fields = materialize.parse_control(
            b"Package: libgtk-3-0t64\nVersion: 3.24.41-4ubuntu1\n"
            b"Architecture: amd64\nMulti-Arch: same\nDescription: x\n continuation\n"
        )
        self.assertEqual(fields["Package"], "libgtk-3-0t64")
        self.assertEqual(fields["Version"], "3.24.41-4ubuntu1")
        self.assertEqual(fields["Architecture"], "amd64")
        self.assertEqual(fields["Multi-Arch"], "same")
        for bad in (b"", b"Package: a\0b\n", b"Package: a\nPackage: b\n",
                    b" continuation\n", b"NoColon\n"):
            with self.assertRaises(materialize.Refused):
                materialize.parse_control(bad)

    def test_status_stanza_carries_identity_and_package_metadata(self):
        entry = {
            "package": "libgtk-3-0t64",
            "version": "3.24.41-4ubuntu1",
            "architecture": "amd64",
        }
        fields = {
            "Multi-Arch": "same",
            "Maintainer": "Ubuntu Developers <ubuntu-devel-discuss@lists.ubuntu.com>",
            "Description": "GTK graphical user interface library",
        }
        self.assertEqual(
            materialize.status_stanza(entry, fields),
            "Package: libgtk-3-0t64\n"
            "Status: install ok installed\n"
            "Architecture: amd64\n"
            "Version: 3.24.41-4ubuntu1\n"
            "Multi-Arch: same\n"
            "Maintainer: Ubuntu Developers <ubuntu-devel-discuss@lists.ubuntu.com>\n"
            "Description: GTK graphical user interface library\n\n",
        )
        self.assertEqual(
            materialize.status_stanza(entry, {"Multi-Arch": "bogus"}),
            "Package: libgtk-3-0t64\n"
            "Status: install ok installed\n"
            "Architecture: amd64\n"
            "Version: 3.24.41-4ubuntu1\n\n",
        )

    def test_empty_file_list_is_zero_bytes_not_a_blank_line(self):
        self.assertEqual(materialize.list_payload([]), b"")
        self.assertEqual(
            materialize.list_payload(["/sysroot/usr/lib/x86_64-linux-gnu/libx.so.1"]),
            b"/sysroot/usr/lib/x86_64-linux-gnu/libx.so.1\n",
        )

    def test_member_names_are_relative_canonical_and_bounded(self):
        self.assertEqual(
            materialize.raw_member_name("./usr/lib/x86_64-linux-gnu/libx.so", False),
            "usr/lib/x86_64-linux-gnu/libx.so",
        )
        self.assertEqual(materialize.raw_member_name("./usr/", True), "usr")
        self.assertIsNone(materialize.raw_member_name(".", True))
        self.assertIsNone(materialize.raw_member_name("./usr/share/doc/foo", False))
        self.assertIsNone(materialize.raw_member_name("usr//x", False))
        self.assertIsNone(materialize.raw_member_name("../x", False))
        self.assertIsNone(materialize.raw_member_name("usr/../x", False))
        for bad, directory in (("/usr/lib/x", False), ("././x", False), ("", False)):
            with self.assertRaises(materialize.Refused):
                materialize.raw_member_name(bad, directory)

    def test_absolute_link_targets_are_rewritten_inside_the_sysroot(self):
        sysroot = Path("/tmp/comgu-noble-sysroot")
        cases = [
            ("usr/lib/x86_64-linux-gnu/libc.so", "/lib/x86_64-linux-gnu/libc.so.6", "libc.so.6"),
            ("usr/lib/x86_64-linux-gnu/libfoo.so", "/usr/lib/x86_64-linux-gnu/libfoo.so.1", "libfoo.so.1"),
            ("usr/lib64/ld-linux-x86-64.so.2", "/lib64/ld-linux-x86-64.so.2", "ld-linux-x86-64.so.2"),
            ("usr/lib/x86_64-linux-gnu/libfoo.so", "/usr/lib/x86_64-linux-gnu/sub/libfoo.so", "sub/libfoo.so"),
            ("usr/lib/x86_64-linux-gnu/libfoo.so", "libfoo.so.1", "libfoo.so.1"),
        ]
        for rel, target, expected in cases:
            self.assertEqual(
                materialize.materialized_target(sysroot, sysroot / rel, target),
                expected,
                rel,
            )
        with self.assertRaises(materialize.Refused):
            materialize.materialized_target(sysroot, sysroot / "usr/lib/x", "/../x")

    def test_tar_reader_handles_dirs_files_links_and_gnu_long_names(self):
        long_name = "usr/lib/x86_64-linux-gnu/" + "a" * 120 + ".so"
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w", format=tarfile.GNU_FORMAT) as archive:
            directory = tarfile.TarInfo("usr/lib/x86_64-linux-gnu")
            directory.type = tarfile.DIRTYPE
            directory.mode = 0o755
            archive.addfile(directory)
            regular = tarfile.TarInfo("usr/lib/x86_64-linux-gnu/libfoo.so.1")
            regular.size = 5
            regular.mode = 0o644
            archive.addfile(regular, io.BytesIO(b"hello"))
            link = tarfile.TarInfo("usr/lib/x86_64-linux-gnu/libfoo.so")
            link.type = tarfile.SYMTYPE
            link.linkname = "libfoo.so.1"
            archive.addfile(link)
            hard = tarfile.TarInfo("usr/lib/x86_64-linux-gnu/libfoo.so.1.dup")
            hard.type = tarfile.LNKTYPE
            hard.linkname = "usr/lib/x86_64-linux-gnu/libfoo.so.1"
            archive.addfile(hard)
            long_file = tarfile.TarInfo(long_name)
            long_file.size = 3
            archive.addfile(long_file, io.BytesIO(b"abc"))
        data = buffer.getvalue()
        seen = []

        def on_member(kind, name, link, mode, size, stream):
            clean = materialize.raw_member_name(name, kind == tarfile.DIRTYPE)
            if kind in materialize.layout._DATA_TYPES:
                seen.append((clean, kind, stream.read(size)))
            else:
                seen.append((clean, kind, link))

        used = materialize.tar_members(
            materialize.Stream(io.BytesIO(data), len(data) + 1024), 100, on_member
        )
        self.assertGreater(used, 0)
        self.assertEqual(seen[0], ("usr/lib/x86_64-linux-gnu", tarfile.DIRTYPE, ""))
        self.assertEqual(seen[1], ("usr/lib/x86_64-linux-gnu/libfoo.so.1", tarfile.REGTYPE, b"hello"))
        self.assertEqual(seen[2], ("usr/lib/x86_64-linux-gnu/libfoo.so", tarfile.SYMTYPE, "libfoo.so.1"))
        self.assertEqual(
            seen[3],
            ("usr/lib/x86_64-linux-gnu/libfoo.so.1.dup", tarfile.LNKTYPE,
             "usr/lib/x86_64-linux-gnu/libfoo.so.1"),
        )
        self.assertEqual(seen[4], (long_name, tarfile.REGTYPE, b"abc"))

    @unittest.skipUnless(hasattr(os, "geteuid"), "requires Unix ownership checks")
    def test_receipt_requires_exact_private_shape_and_verified_archive_set(self):
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch) / "receipt.json"
            payload = synthetic_receipt(425, 1)
            path.write_text(json.dumps(payload))
            os.chmod(path, 0o600)
            self.assertEqual(materialize.load_receipt(path)["archives"][-1]["location"], "alias-witness")
            os.chmod(path, 0o644)
            with self.assertRaises(materialize.Refused):
                materialize.load_receipt(path)
            os.chmod(path, 0o600)
            for mutate in (
                lambda data: data.update(primary_packages=424),
                lambda data: data.update(supplemental_root_packages=0),
                lambda data: data["archives"].pop(),
                lambda data: data["archives"][0].update(package="pkg001"),
                lambda data: data["archives"][-1].update(package="other"),
                lambda data: data["archives"][0].update(location="elsewhere"),
                lambda data: data.update(schema="other"),
            ):
                broken = synthetic_receipt(425, 1)
                mutate(broken)
                path.write_text(json.dumps(broken))
                with self.assertRaises(materialize.Refused):
                    materialize.load_receipt(path)


if __name__ == "__main__":
    unittest.main()
