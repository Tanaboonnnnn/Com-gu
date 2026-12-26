#!/usr/bin/env python3
"""Stage the pinned upstream OpenAI release payload for native packaging, NEVER run it."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import stat
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener
import zipfile

PINS = Path(__file__).with_name("openai-provider-v0012.json")
ORIGIN = "https://github.com/openai/tunnel-client/releases/download/v0.0.12/"
PLATFORMS = ("linux-amd64", "windows-amd64")
MAX_ZIP = 32 * 1024 * 1024
MAX_MEMBER = 48 * 1024 * 1024


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


class ReleaseRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        dest = urlsplit(newurl)
        require(dest.scheme == "https" and dest.hostname in {
            "release-assets.githubusercontent.com", "objects.githubusercontent.com"
        } and dest.port in (443, None) and not dest.username and not dest.password, "unexpected release redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def checked(data, pin):
    require(len(data) == pin["bytes"] and hashlib.sha256(data).hexdigest() == pin["sha256"], "size or SHA-256 mismatch")
    return data


def collect(raw, target, entry):
    checked(raw, entry)
    base = "tunnel-client-v0.0.12-" + target
    exe = ".exe" if target == "windows-amd64" else ""
    docs = ("LICENSE", "NOTICE", base + "-licenses.txt", base + ".spdx.json")
    programs = ("tunnel-client" + exe, "cloudflared" + exe)
    direct = (*programs, "cloudflared-manifest.json")
    allowed = {*direct, *docs}
    require(entry["archive"] == base + ".zip" and set(entry["members"]) == allowed, "bad checked-in archive inventory")
    members = {}
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        require(len(archive.infolist()) == len(allowed) and set(archive.namelist()) == allowed, "unexpected archive members")
        for info in archive.infolist():
            pin = entry["members"][info.filename]
            kind = stat.S_IFMT(info.external_attr >> 16)
            require(kind in (0, stat.S_IFREG) and not info.is_dir() and not (info.flag_bits & 1)
                    and info.file_size == pin["bytes"] and 0 < info.file_size <= MAX_MEMBER, "unsafe archive member")
            # No extractall or archive-controlled path ever reaches disk.
            with archive.open(info) as stream:
                members[info.filename] = checked(stream.read(info.file_size + 1), pin)
    payload = {name: members[name] for name in direct}
    payload["openai-provider-notices.txt"] = b"".join(
        ("===== " + name + " =====\n").encode() + members[name] + b"\n" for name in docs
    )
    require(set(payload) == set(entry["payloads"]), "incorrect package inventory")
    for name, data in payload.items():
        checked(data, entry["payloads"][name])
    return payload, programs


def stage(target, out, archive):
    pins = json.loads(PINS.read_text(encoding="utf-8"))
    require(target in PLATFORMS and pins["schema"] == 1 and pins["origin"] == ORIGIN and pins["version"] == "v0.0.12", "unexpected provider pins")
    entry = pins["targets"][target]
    require(0 < entry["bytes"] <= MAX_ZIP and entry["archive"] == f"tunnel-client-v0.0.12-{target}.zip", "invalid archive pin")
    require(not os.path.lexists(out) and out.parent.is_dir() and not out.parent.is_symlink(), "stage requires an unused output under the run-owned directory")
    if archive is not None:
        require(archive.is_file() and not archive.is_symlink(), "input must be an ordinary archive")
        with archive.open("rb") as stream:
            data = stream.read(entry["bytes"] + 1)
    else:
        req = Request(ORIGIN + entry["archive"], headers={"User-Agent": "ComGu-package/5", "Accept-Encoding": "identity"})
        with build_opener(ReleaseRedirect()).open(req, timeout=60) as response:
            require(response.status == 200, "upstream release download unavailable")
            data = response.read(entry["bytes"] + 1)
    payload, executables = collect(data, target, entry)
    # Never replace another output, even on error. The parent is CI-owned.
    out.mkdir(mode=0o700)
    try:
        for name, data in payload.items():
            path = out / name
            with path.open("xb") as stream:
                stream.write(data)
            path.chmod(0o755 if name in executables else 0o644)
            checked(path.read_bytes(), entry["payloads"][name])
    except BaseException:
        shutil.rmtree(out)
        raise
    print(f"{target}: {len(payload)} verified provider members; upstream helpers not executed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=PLATFORMS, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--archive", type=Path, help="optional pre-fetched ZIP, subject to the identical pins")
    opts = parser.parse_args()
    stage(opts.platform, opts.out, opts.archive)
