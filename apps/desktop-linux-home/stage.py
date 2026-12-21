"""Prepare a private, checked-out source-only build directory; never build or launch."""
import base64
import hashlib
import os
from pathlib import Path
import stat
import sys
import tempfile

APP = Path(__file__).resolve().parent
INPUTS = {
    "Cargo.toml": 2048,
    "build.rs": 1024,
    "tauri.conf.json": 2048,
    "src/main.rs": 4096,
    "src/origin.rs": 2048,
    "assets/index.html": 4096,
}
UPSTREAM = {
    "lock": ("scripts/rewrite/tauri-shell/Cargo.lock",
             "0df8eddb54dda88d6b2e5a63125df7c205309c970d70cd37ef1883d5a3fbfd76", 131072),
    "css": ("apps/desktop-windows-home/assets/styles.css",
            "4dd2a35912b03e4f0e08613008910989a28b632d02fb523ab5699671f6532c4d", 65536),
    "logo": ("artwork/comgu-logo.jpg",
             "f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5", 8192),
    "icon": ("scripts/rewrite/tauri-shell/icons/icon.png.b64",
             "109d2855bca6fa64020a83d91160867bd93dd04d1b8483e34c5968a8d768ec1c", 256),
}
OLD_NAME = b'\nname = "comgu-tauri-shell-proof"\n'
NEW_NAME = b'\nname = "comgu-linux-home-link-dev"\n'


def read_regular(path, limit):
    # Trusted reviewed checkout ancestors; check only a fixed selected leaf.
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > limit:
            raise ValueError("source outside fixed input profile")
        result = stream.read(limit + 1)
        if len(result) != info.st_size or len(result) > limit:
            raise ValueError("source outside fixed input profile")
        return result


def read_pinned(path, expected, limit):
    raw = read_regular(path, limit)
    if hashlib.sha256(raw).hexdigest() != expected:
        raise ValueError("pinned source mismatch")
    return raw


def collect(app):
    checkout = app.parent.parent
    upstream = {name: read_pinned(checkout / file, digest, limit)
                for name, (file, digest, limit) in UPSTREAM.items()}
    if upstream["lock"].count(OLD_NAME) != 1 or NEW_NAME in upstream["lock"]:
        raise ValueError("unexpected locked package identity")
    outputs = {file: read_regular(app / file, limit) for file, limit in INPUTS.items()}
    outputs["Cargo.lock"] = upstream["lock"].replace(OLD_NAME, NEW_NAME, 1)
    outputs["assets/styles.css"] = upstream["css"]
    outputs["assets/comgu-logo.jpg"] = upstream["logo"]
    outputs["icons/icon.png"] = base64.b64decode(upstream["icon"].rstrip(b"\n"), validate=True)
    return outputs


def main():
    if sys.platform != "linux" or len(sys.argv) != 1:
        return 2
    try:
        outputs = collect(APP)
        # Use only a newly created private scratch directory on the
        # authorized build host, not a supplied destination or app profile.
        root = Path(tempfile.mkdtemp(prefix="comgu-linux-home-link-"))
        for rel, payload in outputs.items():
            dst = root / rel
            dst.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with dst.open("xb") as stream:
                stream.write(payload)
    except (OSError, ValueError):
        print("COMGU_LINUX_HOME_SOURCE_STAGE_REFUSED", file=sys.stderr)
        return 1
    print(root)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
