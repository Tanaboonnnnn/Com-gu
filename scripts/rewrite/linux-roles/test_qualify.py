"""Pure checks for the static Linux role qualifier."""
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
import qualify


class PureChecks(unittest.TestCase):
    def test_needed_libraries_are_parsed_from_readelf_dynamic_output(self):
        dynamic = (
            " 0x0000000000000001 (NEEDED)             Shared library: [libgtk-3.so.0]\n"
            " 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\n"
            " 0x0000000000000001 (NEEDED)             Shared library: [libwebkit2gtk-4.1.so.0]\n"
        )
        self.assertEqual(
            qualify.parse_needed(dynamic),
            ("libgtk-3.so.0", "libc.so.6", "libwebkit2gtk-4.1.so.0"),
        )
        self.assertEqual(qualify.parse_needed(""), ())

    def test_depends_requires_one_exact_bounded_shlibs_line(self):
        self.assertEqual(
            qualify.parse_depends(
                "shlibs:Depends=libc6 (>= 2.38), libgtk-3-0t64 (>= 3.24.41)\n"
            ),
            "libc6 (>= 2.38), libgtk-3-0t64 (>= 3.24.41)",
        )
        self.assertEqual(qualify.parse_depends("shlibs:Depends=libc6\n"), "libc6")
        for bad in (
            "",
            "shlibs:Depends=\n",
            "shlibs:Depends=libc6\nshlibs:Depends=libc6\n",
            "Depends=libc6\n",
            "shlibs:Depends=libc6 (>= 2.38) | libc6.1\n",
            "shlibs:Depends=libc6 (>= )\n",
            "shlibs:Depends=../libc6\n",
        ):
            with self.assertRaises(qualify.Refused):
                qualify.parse_depends(bad)

    def test_qualify_args_require_desktop_cua_driver_sysroot_admindir_scratch(self):
        parsed = qualify.parse_args(
            [
                "--desktop",
                "/d",
                "--cua-driver",
                "/c",
                "--sysroot",
                "/s",
                "--admindir",
                "/a",
                "--scratch",
                "/x",
            ]
        )
        self.assertEqual(parsed["desktop"], Path("/d"))
        self.assertEqual(parsed["cua_driver"], Path("/c"))
        self.assertEqual(parsed["sysroot"], Path("/s"))
        self.assertEqual(parsed["admindir"], Path("/a"))
        self.assertEqual(parsed["scratch"], Path("/x"))
        for bad in (
            [],
            ["--desktop", "/d", "--sysroot", "/s", "--admindir", "/a", "--scratch", "/x"],
            ["--desktop", "/d", "--cua-driver", "/c", "--sysroot", "/s", "--admindir", "/a"],
            [
                "--cua-driver",
                "/c",
                "--desktop",
                "/d",
                "--sysroot",
                "/s",
                "--admindir",
                "/a",
                "--scratch",
                "/x",
            ],
            [
                "--desktop",
                "/d",
                "--cua-driver",
                "/c",
                "--sysroot",
                "/s",
                "--admindir",
                "/a",
                "--scratch",
                "/x",
                "extra",
            ],
        ):
            with self.assertRaises(qualify.Refused):
                qualify.parse_args(bad)

    def test_status_package_names_are_extracted_without_other_fields(self):
        status = (
            "Package: libc6\nStatus: install ok installed\nVersion: 2.39-0ubuntu8\n\n"
            "Package: libgtk-3-0t64\nStatus: install ok installed\nVersion: 3.24.41-4ubuntu1\n\n"
        )
        self.assertEqual(qualify.package_names(status), {"libc6", "libgtk-3-0t64"})
        self.assertEqual(qualify.package_names(""), set())


if __name__ == "__main__":
    unittest.main()
