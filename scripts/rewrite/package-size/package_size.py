"""Read the Linux ComGu Debian data archive; never extract or execute its files."""
import argparse
import hashlib
import json
import os
import re
import subprocess
import tarfile
from collections import Counter
from pathlib import Path, PurePosixPath

RES = "opt/ComGu/resources/"
MOD = RES + "app.asar.unpacked/node_modules/"
LIBVIPS = re.compile(r"^" + re.escape(MOD) + r"@img/sharp-libvips-[^/]+/")
SHARP = re.compile(r"^" + re.escape(MOD) + r"(?:sharp|@img/sharp-[^/]+|@img/colour)/")
CHROMIUM_NAMES = set(("icudtl.dat resources.pak libGLESv2.so libvk_swiftshader.so "
                      "libffmpeg.so libvulkan.so.1 libEGL.so chrome_crashpad_handler "
                      "chrome-sandbox v8_context_snapshot.bin snapshot_blob.bin "
                      "chrome_100_percent.pak chrome_200_percent.pak vk_swiftshader_icd.json").split())


def component(path):
    if path == "opt/ComGu/comgu":
        return "electron_executable"
    if path in ("opt/ComGu/LICENSES.chromium.html", "opt/ComGu/LICENSE.electron.txt"):
        return "electron_chromium_licenses"
    if path.startswith("opt/ComGu/locales/"):
        return "chromium_locales"
    if path.removeprefix("opt/ComGu/") in CHROMIUM_NAMES and path.startswith("opt/ComGu/"):
        return "chromium_runtime_resources"
    if path.startswith(RES + "tunnel/"):
        return "tunnel_resources"
    if path.startswith(MOD + "@microsoft/mxc-sdk/"):
        return "mxc_sdk"
    if LIBVIPS.match(path) or path == RES + "THIRD-PARTY-NOTICES-sharp-libvips-linux-x64.md":
        return "libvips_and_notices"
    if SHARP.match(path):
        return "sharp_excluding_libvips"
    if path == RES + "app.asar":
        return "opaque_app_asar"
    if path.startswith(RES + "rg/"):
        return "ripgrep_resources"
    if path.startswith(MOD):
        return "other_unpacked_node_modules"
    return "other_payload"


def summarize(stream):
    files, suspects, seen = [], [], set()
    sizes, counts = Counter(), Counter()
    skipped = 0
    with tarfile.open(fileobj=stream, mode="r|") as tar:
        for member in tar:
            if not member.isreg():
                skipped += 1
                continue
            p = PurePosixPath(member.name)
            path = p.as_posix()
            if p.is_absolute() or ".." in p.parts or not p.parts or path in seen:
                raise ValueError("absolute, ambiguous, or duplicate regular-file name")
            seen.add(path)
            tag = component(path)
            row = {"path": path, "bytes": member.size, "component": tag}
            files.append(row)
            counts[tag] += 1
            sizes[tag] += member.size
            if p.suffix.lower() in (".exe", ".dll", ".dylib"):
                suspects.append(row)
    order = lambda r: (-r["bytes"], r["path"])
    return {
        "format": "comgu-linux-deb-static-v1",
        "file_count": len(files), "file_bytes": sum(sizes.values()),
        "skipped_nonregular": skipped,
        "components": {tag: {"file_count": counts[tag], "bytes": sizes[tag]} for tag in sorted(sizes)},
        "top_30_files": sorted(files, key=order)[:30],
        "foreign_os_candidates": {
            "rule": "Linux payload: regular file basename ends in .exe, .dll or .dylib (case-insensitive); filename indication only",
            "file_count": len(suspects), "bytes": sum(x["bytes"] for x in suspects),
            "files": sorted(suspects,key=order)
        }
    }


def analyze_deb(path, expected):
    if not re.fullmatch(r"[a-fA-F0-9]{64}", expected):
        raise ValueError("expected exactly 64 SHA-256 hex digits")
    with path.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
        if digest != expected.lower():
            raise ValueError("SHA-256 mismatch; decoder was not started")
        length = os.fstat(f.fileno()).st_size
        f.seek(0)
        with subprocess.Popen(["dpkg-deb", "--fsys-tarfile", "-"], stdin=f, stdout=subprocess.PIPE) as proc:
            try:
                result = summarize(proc.stdout)
                # tar stops at its end markers. Drain remaining tar padding before waiting.
                while proc.stdout.read(1 << 20):
                    pass
                if proc.wait() != 0:
                    raise RuntimeError("dpkg-deb failed; discard report")
            finally:
                proc.stdout.close()
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
    return {**result, "artifact": path.name, "sha256": digest, "artifact_bytes": length}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("deb", type=Path)
    parser.add_argument("--sha256", required=True, help="trusted expected release digest")
    args = parser.parse_args()
    try:
        report = analyze_deb(args.deb, args.sha256)
    except (ValueError, OSError, tarfile.TarError, RuntimeError) as err:
        parser.exit(1, f"Static size analysis failed: {err}\n")
    print(json.dumps(report, ensure_ascii=True, indent=2))

if __name__ == "__main__":
    main()
