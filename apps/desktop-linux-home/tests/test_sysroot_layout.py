"""Pure in-memory data layout tests; no package binaries, processes, or filesystem writes."""
import io
from pathlib import Path
import sys
import tarfile
import unittest

sys.path.insert(0, str(Path(__file__).parent.parent))
from sysroot_layout import Refused, amd64, assemble, data_tree_entries, inspect_group_script, pkg_config

LIB = "usr/lib/x86_64-linux-gnu/"


def row(name, kind, target="", package="fixture", prefix=b""):
    return name, kind, target, len(prefix), package, prefix


def aliases():
    return [row("lib", "link", "usr/lib", "base-files"),
            row("lib64", "link", "usr/lib64", "base-files"),
            *[row(path, "dir") for path in ("usr", "usr/lib", "usr/lib64", LIB[:-1])]]


def elf_header():
    ident = bytearray(64)
    ident[:24] = bytes.fromhex("7f454c4602010100000000000000000003003e0001000000")
    ident[52] = 64
    return bytes(ident)


def emit(rows):
    spool = io.BytesIO()
    with tarfile.open(fileobj=spool, mode="w:", format=tarfile.GNU_FORMAT) as writer:
        for path, kind, content, target in rows:
            info = tarfile.TarInfo(path)
            info.type, info.size, info.linkname = kind, len(content), target
            writer.addfile(info, io.BytesIO(content))
    return spool


def scan(spool, records, budget=200000):
    return data_tree_entries(spool, records, "fixture", len(spool.getbuffer()), 0, budget)


class LayoutTests(unittest.TestCase):
    def test_stream_projects_only_signed_shape_metadata_and_selected_data(self):
        spool = emit([("./usr/include/fixture.h", tarfile.REGTYPE, b"header", ""),
                      ("./usr/share/doc/fixture/readme", tarfile.REGTYPE, b"ignored", "")])
        records = []
        self.assertEqual(scan(spool, records), (4, 0))
        self.assertEqual(records[0][:2], ("usr/include/fixture.h", "file"))
        self.assertEqual(len(records), 1)
        self.assertEqual(records[0][3:], (6, "fixture", b"header"))

    def test_long_name_and_long_target_describe_one_physical_member(self):
        name = "./usr/include/" + "n" * 110 + ".h"
        target = "/" + "usr/include/" + "t" * 110 + ".h"
        spool = emit([(name, tarfile.SYMTYPE, b"", target)])
        records = []
        self.assertEqual(scan(spool, records), (5, 0))
        self.assertEqual(records, [row(name[2:], "link", target)])

    def test_physical_header_credit_includes_terminator_before_read(self):
        spool = emit([("./usr/share/doc/fixture/readme", tarfile.REGTYPE, b"ignored", "")])
        with self.assertRaisesRegex(Refused, "^TAR_HEADER_COUNT$"):
            scan(spool, [], budget=2)
        self.assertEqual(spool.tell(), 3 * 512)

    def test_ignored_directory_still_requires_a_zero_body(self):
        spool = emit([("./usr/share/doc/fixture/", tarfile.DIRTYPE, b"nonempty metadata", "")])
        with self.assertRaisesRegex(Refused, "^TAR_NONFILE_SIZE$"):
            scan(spool, [])

    def test_merge_alias_resolves_selected_library_and_same_owner_hardlink(self):
        _, nodes, follow, _ = assemble(aliases() + [
            row(LIB + "libfixture.so.1", "file"),
            row(LIB + "libfixture.so", "link", "libfixture.so.1"),
            row(LIB + "libfixture.a", "hard", LIB + "libfixture.so.1")])
        self.assertIn(LIB + "libfixture.so.1", nodes)
        self.assertEqual(follow("lib/x86_64-linux-gnu/libfixture.so")[0], LIB + "libfixture.so.1")
        self.assertEqual(follow(LIB + "libfixture.a")[0], LIB + "libfixture.so.1")

    def test_legacy_members_require_signed_aliases_and_use_the_physical_parent(self):
        loader = "ld-linux-x86-64.so.2"
        legacy = [
            row("lib", "dir"), row("lib/x86_64-linux-gnu", "dir"),
            row("lib/x86_64-linux-gnu/" + loader, "file"),
            row("lib/x86_64-linux-gnu/legacy.a", "hard", "lib/x86_64-linux-gnu/" + loader),
            row("lib64", "dir"),
            row("lib64/" + loader, "link", "../lib/x86_64-linux-gnu/" + loader)]
        roots, nodes, follow, adapted = assemble(legacy + aliases())
        self.assertEqual(roots, {"lib": "usr/lib", "lib64": "usr/lib64"})
        self.assertEqual(adapted, (3, 1))
        self.assertNotIn("lib64/" + loader, nodes)
        self.assertEqual(follow("lib64/" + loader)[0], LIB + loader)
        self.assertEqual(follow(LIB + "legacy.a")[0], LIB + loader)

    def test_a_legacy_member_needs_the_own_archive_directory_chain(self):
        spelling = "lib/x86_64-linux-gnu/libfixture.so"
        with self.assertRaisesRegex(Refused, "^USR_MERGE_ARCHIVE_PARENT$"):
            assemble(aliases() + [row("lib", "dir"), row(spelling, "file")])

    def test_same_member_under_legacy_and_canonical_spelling_cannot_overwrite(self):
        with self.assertRaisesRegex(Refused, "^PROJECTED_COLLISION$"):
            assemble(aliases() + [row("lib", "dir"), row("lib/x86_64-linux-gnu", "dir"),
                                  row("lib/x86_64-linux-gnu/libfixture.so", "file"),
                                  row(LIB + "libfixture.so", "file")])

    def test_alias_does_not_substitute_for_a_hardlink_original_member(self):
        with self.assertRaisesRegex(Refused, "^PROJECTED_HARDLINK_OWNER$"):
            assemble(aliases() + [row(LIB + "old-target.so", "file"),
                                  row(LIB + "witness.a", "hard", "lib/x86_64-linux-gnu/old-target.so")])

    def test_symlink_component_is_resolved_before_its_parent_step(self):
        base = "usr/include/"
        _, _, follow, _ = assemble(aliases() + [
            row(base[:-1], "dir"), row(base + "sdk", "dir"), row(base + "sdk/nested", "dir"),
            row(base + "stage", "link", "/usr/include/sdk/nested"),
            row(base + "public.h", "link", "./stage/../public.h"),
            row(base + "sdk/public.h", "file")])
        self.assertEqual(follow(base + "public.h")[0], base + "sdk/public.h")

    def test_unsigned_projected_parent_is_not_invented(self):
        with self.assertRaisesRegex(Refused, "^PROJECTED_PARENT$"):
            assemble(aliases() + [row("usr/include/a.h", "file")])

    def test_missing_alias_and_duplicate_projected_leaf_stay_explicit(self):
        with self.assertRaisesRegex(Refused, "^USR_MERGE_ALIAS_MISSING$"):
            assemble([row("usr/include/fixture.h", "file")])
        with self.assertRaisesRegex(Refused, "^PROJECTED_COLLISION$"):
            assemble(aliases() + [row("usr/include", "dir"), row("usr/include/fixture.h", "file"),
                                  row("usr/include/fixture.h", "file", package="also-fixture")])

    def test_known_glibc_group_grammar_and_missing_member(self):
        ident = elf_header()
        _, _, follow, _ = assemble(aliases() + [row(LIB + "libfixture.so.1", "file", prefix=ident)])
        script = (b"/* fixture */ OUTPUT_FORMAT(elf64-x86-64) "
                  b"GROUP ( /lib/x86_64-linux-gnu/libfixture.so.1 )")
        inspect_group_script(script, follow)
        with self.assertRaisesRegex(Refused, "^LINK_SCRIPT_MEMBER_ABSENT$"):
            inspect_group_script(script.replace(b"fixture.so.1", b"absent.so.1"), follow)

    def test_elf_requires_all_of_the_fixed_header(self):
        ident = elf_header()
        self.assertTrue(amd64(ident))
        self.assertFalse(amd64(ident[:63]))
        self.assertFalse(amd64(ident[:52] + b"\0\0" + ident[54:]))

    def test_pc_exact_root_and_one_anchored_nonempty_version(self):
        path = LIB + "pkgconfig/glib-2.0.pc"
        prefix = aliases() + [row(LIB + "pkgconfig", "dir")]
        for text in (b"Notes: Version: 3.2\n", b"Version: \t\n", b"Version: 3.2\nVersion: 3.3\n"):
            _, nodes, follow, _ = assemble(prefix + [row(path, "file", prefix=text)])
            with self.assertRaisesRegex(Refused, "^EXPECTED_PKG_CONFIG_VERSION$"):
                pkg_config(nodes, follow, "glib-2.0")
        _, nodes, follow, _ = assemble(prefix + [row(path, "file", prefix=b"Version: 3.2\n")])
        pkg_config(nodes, follow, "glib-2.0")
        qualified = dict(nodes)
        qualified[path.replace("pkgconfig/", "extra/pkgconfig/")] = qualified.pop(path)
        with self.assertRaisesRegex(Refused, "^EXPECTED_PKG_CONFIG_PATH$"):
            pkg_config(qualified, follow, "glib-2.0")

    def test_empty_group_is_not_link_qualification(self):
        _, _, follow, _ = assemble(aliases())
        with self.assertRaisesRegex(Refused, "^LINK_SCRIPT_MEMBER$"):
            inspect_group_script(b"GROUP ()", follow)


if __name__ == "__main__":
    unittest.main()
