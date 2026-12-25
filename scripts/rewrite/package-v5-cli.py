"""Package the native CLI and bind both the archive and executable to the platform SBOM."""
import gzip
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import zipfile


def package(platform, binary, out):
    windows = platform == "windows"
    if platform not in ("windows", "linux") or binary.is_symlink() or not binary.is_file():
        raise ValueError("invalid CLI input")
    data = binary.read_bytes()
    if not data.startswith(b"MZ" if windows else b"\x7fELF"):
        raise ValueError("unexpected CLI format")
    version = subprocess.run([binary.resolve(), "version"], capture_output=True, check=True, timeout=10)
    if version.stdout != b"5.0.1\n" or version.stderr:
        raise ValueError("unexpected CLI version")
    name = "comgu.exe" if windows else "comgu"
    archive = out / ("ComGu-CLI-windows-x64.zip" if windows else "ComGu-CLI-linux-x64.tar.gz")
    if windows:
        with zipfile.ZipFile(archive, "x") as z:
            z.writestr(zipfile.ZipInfo(name), data, compress_type=zipfile.ZIP_DEFLATED)
        with zipfile.ZipFile(archive) as z:
            if z.namelist() != [name] or z.read(name) != data:
                raise ValueError("CLI ZIP readback failed")
    else:
        entry = tarfile.TarInfo(name)
        entry.mode = 0o755
        entry.size = len(data)
        with archive.open("xb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w") as tar:
                tar.addfile(entry, io.BytesIO(data))
        with tarfile.open(archive) as tar:
            if tar.getnames() != [name] or tar.getmember(name).mode != 0o755 or tar.extractfile(name).read() != data:
                raise ValueError("CLI tar readback failed")
    sbom = out / f"comgu5-{platform}-x64.cdx.json"
    bom = json.loads(sbom.read_text(encoding="utf-8"))
    packed = archive.read_bytes()
    for filename, content in [(archive.name, packed), (name, data)]:
        bom.setdefault("components", []).append({
            "type": "file", "name": filename, "version": "5.0.1",
            "hashes": [{"alg": "SHA-256", "content": hashlib.sha256(content).hexdigest()}],
        })
    bom["metadata"]["component"]["properties"].extend([
        {"name": "comgu:cli:sha256", "value": hashlib.sha256(packed).hexdigest()},
        {"name": "comgu:cli:bytes", "value": str(len(packed))},
    ])
    sbom.write_text(json.dumps(bom, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    package(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]))
