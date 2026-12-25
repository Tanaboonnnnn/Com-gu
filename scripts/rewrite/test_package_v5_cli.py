"""Archive and architecture checks. Fixtures are not installed ComGu binaries."""
import hashlib
import importlib.util
import json
import platform
import shutil
import struct
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("packer", Path(__file__).with_name("package-v5-cli.py"))
packer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(packer)


def elf(*, machine=62, bits=2, order=1, kind=3):
    data = bytearray(64)
    data[:7] = bytes([127, 69, 76, 70, bits, order, 1])
    struct.pack_into("<HHI", data, 16, kind, machine, 1)
    return bytes(data)


def pe(*, machine=0x8664, kind=0x20b, flags=0x22):
    data = bytearray(512)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 128)
    data[128:132] = b"PE\0\0"
    struct.pack_into("<HHIIIHHH", data, 132, machine, 3, 0, 0, 0, 240, flags, kind)
    return bytes(data)


def prep(root, target, content):
    binary = root / "build" / "foundation"
    binary.parent.mkdir()
    binary.write_bytes(content)
    out = root / "package"
    out.mkdir()
    bom = out / f"comgu5-{target}-x64.cdx.json"
    bom.write_text('{"metadata":{"component":{"properties":[]}}}', encoding="utf-8")
    return binary, out, bom


class TestPackCli(unittest.TestCase):
    def test_linux_target(self):
        for kind in (2, 3):  # ET_EXEC and PIE
            packer.check_x64("linux", elf(kind=kind))
        for data in (elf(machine=183), elf(machine=3, bits=1), elf(order=2), elf(kind=1),
                     elf()[:50], pe()):
            with self.subTest(data=data[:20]), self.assertRaises(ValueError):
                packer.check_x64("linux", data)

    def test_windows_target(self):
        packer.check_x64("windows", pe())
        for data in (pe(machine=0xaa64), pe(machine=0x14c, kind=0x10b), pe(kind=0x10b),
                     pe(flags=0x2022), pe(flags=0), pe()[:165],
                     pe()[:60] + b"\xff" * 4 + pe()[64:], elf()):
            with self.subTest(data=data[-12:]), self.assertRaises(ValueError):
                packer.check_x64("windows", data)

    def test_wrong_arch_rejected_before_execution_or_writing_archive(self):
        with tempfile.TemporaryDirectory() as root:
            binary, out, bom = prep(Path(root), "linux", elf(machine=183))
            with patch.object(packer, "smoke_archive") as smoke, self.assertRaises(ValueError):
                packer.package("linux", binary, out)
            smoke.assert_not_called()
            self.assertEqual(list(out.iterdir()), [bom])

    def test_windows_zip_and_sbom_bind_correct_payload(self):
        data = pe()
        with tempfile.TemporaryDirectory() as root:
            binary, out, bom = prep(Path(root), "windows", data)
            with patch.object(packer, "smoke_archive") as smoke:
                packer.package("windows", binary, out)
                smoke.assert_called_once_with("comgu.exe", data)
            archive = out / "ComGu-CLI-windows-x64.zip"
            with zipfile.ZipFile(archive) as z:
                self.assertEqual(z.namelist(), ["comgu.exe"])
                self.assertEqual(z.read("comgu.exe"), data)
            hashes = {c["name"]: c["hashes"][0]["content"] for c in json.loads(bom.read_text())["components"]}
            for name, content in [(archive.name, archive.read_bytes()), ("comgu.exe", data)]:
                self.assertEqual(hashes[name], hashlib.sha256(content).hexdigest())

    @unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64"
                         and shutil.which("cc"), "requires Linux x64 and host C compiler")
    def test_linux_round_trip_runs_standalone_bytes(self):
        # This small executable needs neither Rust nor a product build. Make
        # it fail in its original build tree so a misplaced smoke is caught.
        with tempfile.TemporaryDirectory() as root:
            binary, out, bom = prep(Path(root), "linux", b"")
            (binary.parent / "build-only-marker").touch()
            source = r'''
#include <stdio.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
    char path[4096];
    ssize_t count = readlink("/proc/self/exe", path, sizeof(path) - 1);
    if (count < 1 || count >= (ssize_t)sizeof(path) - 1) return 9;
    path[count] = 0;
    char *leaf = strrchr(path, '/');
    if (!leaf || strcmp(leaf + 1, "comgu")) return 9;
    if (!access("build-only-marker", F_OK)) return 9;
    if (argc == 2 && !strcmp(argv[1], "version")) { puts("5.0.1"); return 0; }
    if (argc == 3 && !strcmp(argv[1], "status") && !strcmp(argv[2], "--json")) {
        fputs("Usage: --profile <path>\n", stderr); return 1;
    }
    return 9;
}
'''
            subprocess.run(["cc", "-x", "c", "-", "-o", binary], input=source.encode(), check=True)
            packer.package("linux", binary, out)
            with tarfile.open(out / "ComGu-CLI-linux-x64.tar.gz") as t:
                self.assertEqual(t.getnames(), ["comgu"])
                self.assertEqual(t.getmember("comgu").mode, 0o755)
                with t.extractfile("comgu") as member:
                    self.assertEqual(member.read(), binary.read_bytes())
            self.assertEqual(len(json.loads(bom.read_text())["components"]), 2)


if __name__ == "__main__":
    unittest.main()
