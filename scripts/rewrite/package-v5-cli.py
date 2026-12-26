"""Package the native CLI and bind both the archive and executable to the platform SBOM."""
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile


def check_x64(platform, data):
    # x64 runners can also execute 32-bit programs. Version output alone does
    # not prove that a binary matches the architecture in the release filename.
    if platform == "linux":
        if (len(data) >= 64 and data[:7] == b"\x7fELF\x02\x01\x01"
                and struct.unpack_from("<HHI", data, 16) in ((2, 62, 1), (3, 62, 1))):
            return
    elif platform == "windows" and len(data) >= 64 and data[:2] == b"MZ":
        pe = int.from_bytes(data[60:64], "little")
        if pe >= 64 and pe + 26 <= len(data) and data[pe:pe + 4] == b"PE\0\0":
            machine, _, _, _, _, optional_size, flags = struct.unpack_from("<HHIIIHH", data, pe + 4)
            if (machine == 0x8664 and 2 <= optional_size <= len(data) - pe - 24
                    and flags & 0x2 and not flags & 0x2000
                    and data[pe + 24:pe + 26] == b"\x0b\x02"):
                return
    raise ValueError("expected a native x64 CLI executable for " + platform)


def smoke_archive(name, data):
    # Use only the read-back bytes, in an empty directory, after validating
    # the target. Never resolve dependencies from the build tree or a user profile.
    with tempfile.TemporaryDirectory(prefix="comgu-cli-readback-") as scratch:
        exe = Path(scratch).resolve() / name
        exe.write_bytes(data)
        exe.chmod(0o755)
        env = {"NO_COLOR": "1", "HOME": scratch, "USERPROFILE": scratch}
        if os.name == "nt":
            env["SystemRoot"] = os.environ["SystemRoot"]
            env["PATH"] = str(Path(env["SystemRoot"]) / "System32")
        else:
            env["PATH"] = os.defpath
        for args, code, stdout, stderr in (
            (["version"], 0, b"5.0.3\n", b""),
            (["status", "--json"], 1, b"", b"Usage: --profile <path>\n"),
        ):
            result = subprocess.run([exe, *args], cwd=scratch, env=env, stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=10)
            if (result.returncode, result.stdout, result.stderr) != (code, stdout, stderr):
                raise ValueError("archived CLI failed its " + args[0] + " check")


def package(platform, binary, out):
    windows = platform == "windows"
    if platform not in ("windows", "linux") or binary.is_symlink() or not binary.is_file():
        raise ValueError("invalid CLI input")
    data = binary.read_bytes()
    check_x64(platform, data)
    name = "comgu.exe" if windows else "comgu"
    archive = out / ("ComGu-CLI-windows-x64.zip" if windows else "ComGu-CLI-linux-x64.tar.gz")
    if windows:
        with zipfile.ZipFile(archive, "x") as z:
            z.writestr(zipfile.ZipInfo(name), data, compress_type=zipfile.ZIP_DEFLATED)
        with zipfile.ZipFile(archive) as z:
            if z.namelist() != [name]:
                raise ValueError("CLI ZIP readback failed")
            readback = z.read(name)
    else:
        entry = tarfile.TarInfo(name)
        entry.mode = 0o755
        entry.size = len(data)
        with archive.open("xb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w") as tar:
                tar.addfile(entry, io.BytesIO(data))
        with tarfile.open(archive) as tar:
            if (tar.getnames() != [name] or not tar.getmember(name).isfile()
                    or tar.getmember(name).mode != 0o755):
                raise ValueError("CLI tar readback failed")
            with tar.extractfile(name) as member:
                readback = member.read()
    if readback != data:
        raise ValueError("CLI archive payload differs from the supplied binary")
    smoke_archive(name, readback)
    sbom = out / f"comgu5-{platform}-x64.cdx.json"
    bom = json.loads(sbom.read_text(encoding="utf-8"))
    packed = archive.read_bytes()
    for filename, content in [(archive.name, packed), (name, data)]:
        bom.setdefault("components", []).append({
            "type": "file", "name": filename, "version": "5.0.3",
            "hashes": [{"alg": "SHA-256", "content": hashlib.sha256(content).hexdigest()}],
        })
    bom["metadata"]["component"]["properties"].extend([
        {"name": "comgu:cli:sha256", "value": hashlib.sha256(packed).hexdigest()},
        {"name": "comgu:cli:bytes", "value": str(len(packed))},
    ])
    sbom.write_text(json.dumps(bom, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    package(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]))
