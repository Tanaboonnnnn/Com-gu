"""Offline fixtures only: package integrity, not an OpenAI integration."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import stat
import tempfile
import unittest
import warnings
import zipfile

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("stage_openai_provider", HERE / "stage-openai-provider.py")
STAGER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(STAGER)


def pin(value):
    return {"bytes": len(value), "sha256": hashlib.sha256(value).hexdigest()}


def fixture(target="linux-amd64", extra=None, change=None):
    suffix = ".exe" if target == "windows-amd64" else ""
    base = "tunnel-client-v0.0.12-" + target
    direct = ["tunnel-client" + suffix, "cloudflared" + suffix, "cloudflared-manifest.json"]
    docs = ["LICENSE", "NOTICE", base + "-licenses.txt", base + ".spdx.json"]
    members = {name: ("example:" + name).encode() for name in direct + docs}
    payloads = {name: pin(members[name]) for name in direct}
    notices = b"".join(("===== " + name + " =====\n").encode() + members[name] + b"\n" for name in docs)
    payloads["openai-provider-notices.txt"] = pin(notices)
    buf = io.BytesIO()
    with warnings.catch_warnings(), zipfile.ZipFile(buf, "w") as archive:
        warnings.simplefilter("ignore", UserWarning)
        for name, value in members.items():
            info = zipfile.ZipInfo(name)
            info.external_attr = ((stat.S_IFLNK if change == ("link", name) else stat.S_IFREG) | 0o644) << 16
            archive.writestr(info, b"x" * len(value) if change == ("bytes", name) else value)
        if extra is not None:
            archive.writestr(extra, b"unexpected")
    raw = buf.getvalue()
    return raw, {**pin(raw), "archive": base + ".zip", "members": {k: pin(v) for k, v in members.items()}, "payloads": payloads}, notices


class ProviderStaging(unittest.TestCase):
    def test_exact_cross_platform_fixture_includes_all_notice_bytes(self):
        for target in STAGER.PLATFORMS:
            with self.subTest(target=target):
                raw, entry, notices = fixture(target)
                output, executables = STAGER.collect(raw, target, entry)
                self.assertEqual(output["openai-provider-notices.txt"], notices)
                self.assertEqual(set(output), set(entry["payloads"]))
                self.assertEqual(len(executables), 2)

    def test_archive_digest_and_trailing_bytes_rejected(self):
        raw, entry, _ = fixture()
        for data in (raw[:-1], raw + b"x", bytes([raw[0] ^ 1]) + raw[1:]):
            with self.assertRaises(ValueError):
                STAGER.collect(data, "linux-amd64", entry)

    def test_duplicate_extra_member_symlink_and_changed_bytes_rejected(self):
        for case in ({"extra": "LICENSE"}, {"extra": "../out"}, {"change": ("link", "cloudflared")},
                     {"change": ("bytes", "NOTICE")}):
            with self.subTest(case=case):
                raw, entry, _ = fixture(**case)
                with self.assertRaises(ValueError):
                    STAGER.collect(raw, "linux-amd64", entry)

    def test_existing_stage_directory_never_replaced(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "provider"
            out.mkdir()
            marker = out / "exists"; marker.write_text("unchanged")
            with self.assertRaises(ValueError):
                STAGER.stage("linux-amd64", out, Path(td) / "no-archive")
            self.assertEqual(marker.read_text(), "unchanged")

    def test_checked_in_pin_envelope(self):
        data = json.loads(STAGER.PINS.read_text(encoding="utf-8"))
        self.assertEqual(set(data["targets"]), set(STAGER.PLATFORMS))
        for target, entry in data["targets"].items():
            contract = fixture(target)[1]
            self.assertEqual(set(entry["members"]), set(contract["members"]))
            self.assertEqual(set(entry["payloads"]), set(contract["payloads"]))
            self.assertEqual(entry["archive"], contract["archive"])
            self.assertLessEqual(entry["bytes"], STAGER.MAX_ZIP)
            self.assertGreater(entry["bytes"], 0)
            for item in [entry, *entry["members"].values(), *entry["payloads"].values()]:
                self.assertRegex(item["sha256"], r"^[0-9a-f]{64}$")


if __name__ == "__main__":
    unittest.main()
