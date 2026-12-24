"""Native cross-process acceptance on disposable generated v4/v5 fixtures."""
from __future__ import annotations

from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from test_acceptance import EVENTS, inventory, secure_file

HERE = Path(__file__).resolve().parent
DRIVER = HERE.parents[1] / "target" / "debug" / "comgu-test-staging"
REF = "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6"
EXPLICIT = (HERE.parent / "fixtures" / "v4-settings.json").read_bytes()
DEFAULTS = (HERE.parent / "fixtures" / "v4-defaults.json").read_bytes()
OPAQUE = {
    "secrets.bin": b"fixture-only-vault-not-a-real-credential\0",
    "gemini-core-token": b"fixture-only-connector-not-a-real-token\0",
    "gemini-zrok-route.json": b"fixture-only-provider-not-a-reservation\0",
    "history.txt": b"fixture-only-command-not-an-actual-pending-job\0",
}

@contextmanager
def case(config: bytes = EXPLICIT, wrong_identity: bool = False):
    with tempfile.TemporaryDirectory(prefix=".comgu-acceptance-dev-", dir=HERE) as root:
        root = Path(root)
        identity = root.name.removeprefix(".comgu-acceptance-")
        marker = dict(kind="synthetic-profile-import-v1", reference=REF,
                      profileId="dev-00000000" if wrong_identity else identity)
        secure_file(root / "fixture.json", json.dumps(marker).encode())
        legacy = root / "legacy"
        legacy.mkdir(mode=0o700)
        secure_file(legacy / "config.json", config)
        for name, data in OPAQUE.items():
            secure_file(legacy / name, data)
        yield root, identity

def invoke(case_root, verb, fault="none", code=0):
    out = subprocess.run(
        [DRIVER, case_root, verb, fault],
        check=False, capture_output=True, timeout=5,
        env={},
    )
    assert out.returncode == code, (out.returncode, code, out.stdout[:512])
    assert not out.stderr
    if not out.stdout:
        return None
    assert len(out.stdout) <= 8192
    for data in OPAQUE.values():
        assert data not in out.stdout
    return json.loads(out.stdout)

def label(case_root, verb, expected, fault="none", code=0):
    assert invoke(case_root, verb, fault, code) == {"status": expected}

class NativeSyntheticReadback(unittest.TestCase):
    def test_exact_fixture_commits_typed_settings_and_keeps_legacy_immutable(self):
        with case() as (root, identity):
            before = inventory(root, "legacy")
            label(root, "migrate", "committed")
            persisted = invoke(root, "readback")
            self.assertEqual(persisted["status"], "committed-profile")
            self.assertEqual(persisted["settings"], {
                "schema": 1, "origin": REF, "profileId": identity,
                "readOnlyPreference": True,
                "ui": {
                    "minimizeToTray": False,
                    "theme": {"origin": "stored", "value": "light"},
                    "locale": {"origin": "stored", "value": "th"},
                    "privacyScreenshots": {"origin": "stored", "value": True},
                    "autoConnectPreference": False,
                },
                "rootLabels": [
                    {"ordinal": 0, "corePreference": "enabled", "geminiPreference": "off"},
                    {"ordinal": 1, "corePreference": "disabled", "geminiPreference": "read"},
                    {"ordinal": 2, "corePreference": "enabled", "geminiPreference": "edit"},
                    {"ordinal": 3, "corePreference": "disabled", "geminiPreference": "off"},
                ],
                "providerActivation": "not-activated",
            })
            state = root / "state"
            self.assertEqual(set(os.listdir(state / "backup")), {"config.json"})
            self.assertEqual((state / "backup" / "config.json").read_bytes(), EXPLICIT)
            self.assertEqual(os.listdir(state / "current"), ["settings.json"])
            self.assertEqual(json.loads((state / "current" / "settings.json").read_bytes()),
                             persisted["settings"])
            self.assertEqual(inventory(root, "legacy"), before)
            state_before = inventory(root, "state")
            label(root, "migrate", "already-committed")
            self.assertEqual(invoke(root, "readback"), persisted)
            self.assertEqual(inventory(root, "state"), state_before)
            self.assertEqual(inventory(root, "legacy"), before)

    def test_defaults_are_not_explicit_disabled_and_connection_remains_inert(self):
        with case(DEFAULTS) as (root, identity):
            label(root, "migrate", "committed")
            prefs = invoke(root, "readback")["settings"]
            self.assertEqual(prefs["profileId"], identity)
            self.assertEqual(prefs["rootLabels"], [
                {"ordinal": 0, "corePreference": "default-enabled", "geminiPreference": "legacy-unverified"},
                {"ordinal": 1, "corePreference": "disabled", "geminiPreference": "off"},
            ])
            self.assertEqual(prefs["ui"], {
                "minimizeToTray": True,
                "theme": {"origin": "default", "value": "dark"},
                "locale": {"origin": "default", "value": "en"},
                "privacyScreenshots": {"origin": "default", "value": False},
                "autoConnectPreference": True,
            })
            self.assertEqual(prefs["providerActivation"], "not-activated")

    def test_missing_short_or_uncommitted_candidate_never_becomes_readable(self):
        with case() as (root, _):
            before = inventory(root, "legacy")
            label(root, "readback", "no-committed-profile", code=3)
            label(root, "migrate", "write-incomplete", "short-settings", code=28)
            self.assertFalse((root / "state" / "current").exists())
            self.assertGreater((root / "state" / "staging" / "settings.json").stat().st_size, 0)
            label(root, "readback", "no-committed-profile", code=3)
            label(root, "migrate", "committed")
            self.assertEqual(invoke(root, "readback")["status"], "committed-profile")
            self.assertEqual(inventory(root, "legacy"), before)

    def test_interrupted_promotion_reconciles_without_replay_then_verified_rollback(self):
        with case() as (root, _):
            before = inventory(root, "legacy")
            self.assertIsNone(invoke(root, "migrate", "after-promotion", code=75))
            state = root / "state"
            promoted = inventory(root, "state", "current")
            label(root, "readback", "no-committed-profile", code=3)
            label(root, "migrate", "reconciled")
            self.assertEqual(inventory(root, "state", "current"), promoted)
            accepted = (state / "current" / "settings.json").read_bytes()
            self.assertIsNone(invoke(root, "rollback", "after-retire", code=75))
            label(root, "readback", "no-committed-profile", code=3)
            label(root, "rollback", "rolled-back")
            label(root, "rollback", "already-rolled-back")
            label(root, "migrate", "already-rolled-back")
            self.assertFalse((state / "current").exists())
            self.assertEqual((state / "retired" / "settings.json").read_bytes(), accepted)
            self.assertEqual((state / "backup" / "config.json").read_bytes(), EXPLICIT)
            self.assertEqual(inventory(root, "legacy"), before)

    def test_wrong_identity_and_unrecognized_policy_block_before_backup(self):
        with case(wrong_identity=True) as (root, _):
            label(root, "migrate", "unsupported-reference", code=3)
            self.assertFalse((root / "state").exists())
        unknown = json.loads(EXPLICIT)
        unknown["unrecognizedPolicy"] = {"autoRun": True}
        with case(json.dumps(unknown).encode()) as (root, _):
            before = inventory(root, "legacy")
            label(root, "migrate", "unrecognized-synthetic-config", code=3)
            self.assertFalse((root / "state").exists())
            self.assertEqual(inventory(root, "legacy"), before)

    def test_readback_uses_backup_even_when_disposable_legacy_is_offline(self):
        with case() as (root, identity):
            before = inventory(root, "legacy")
            label(root, "migrate", "committed")
            legacy = root / "legacy"
            offline = root / "offline-synthetic-v4"
            legacy.rename(offline)
            try:
                self.assertEqual(invoke(root, "readback")["settings"]["profileId"], identity)
                label(root, "migrate", "already-committed")
            finally:
                offline.rename(legacy)
            self.assertEqual((legacy / "config.json").read_bytes(), EXPLICIT)
            self.assertEqual({k: v for k, v in inventory(root, "legacy").items() if k != "."},
                             {k: v for k, v in before.items() if k != "."})

    def test_missing_settings_and_opaque_artifacts_are_distinct(self):
        with case() as (root, _):
            (root / "legacy" / "config.json").unlink()
            label(root, "migrate", "missing-existing-settings", code=3)
            self.assertFalse((root / "state").exists())
        with case() as (root, _):
            # These synthetic decoys are deliberately invalid for the driver's
            # approved input role. Encountering one would fail input validation.
            for name in OPAQUE:
                (root / "legacy" / name).chmod(0o000)
            before = {name: (root / "legacy" / name).stat() for name in OPAQUE}
            label(root, "migrate", "unsupported-synthetic-fault", "half-route", code=3)
            self.assertFalse((root / "state").exists())
            label(root, "migrate", "committed")
            self.assertEqual(invoke(root, "readback")["status"], "committed-profile")
            for name, metadata in before.items():
                self.assertEqual((root / "legacy" / name).stat(), metadata)

    def test_readback_and_import_share_the_same_nonblocking_lock(self):
        with case() as (root, _):
            label(root, "migrate", "committed")
            fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                label(root, "readback", "test-profile-busy", code=3)
            finally:
                os.close(fd)
            self.assertEqual(invoke(root, "readback")["status"], "committed-profile")

    def test_committed_journal_and_retired_generation_are_conflicting_evidence(self):
        with case() as (root, _):
            label(root, "migrate", "committed")
            state = root / "state"
            retired = state / "retired"
            retired.mkdir(mode=0o700)
            secure_file(retired / "settings.json", (state / "current" / "settings.json").read_bytes())
            before = inventory(root, "state")
            label(root, "readback", "invalid-current-generation", code=3)
            label(root, "migrate", "invalid-current-generation", code=3)
            label(root, "rollback", "ambiguous-rollback-generation", code=3)
            self.assertEqual(inventory(root, "state"), before)

    def test_rolled_back_repeat_does_not_need_disposable_legacy_directory(self):
        with case() as (root, _):
            label(root, "migrate", "committed")
            label(root, "rollback", "rolled-back")
            (root / "legacy").rename(root / "offline-synthetic-v4")
            before = inventory(root, "state")
            label(root, "readback", "no-committed-profile", code=3)
            label(root, "migrate", "already-rolled-back")
            label(root, "rollback", "already-rolled-back")
            self.assertEqual(inventory(root, "state"), before)

    def test_old_synthetic_marker_requires_source_only_until_terminal_state(self):
        with tempfile.TemporaryDirectory(prefix=".comgu-acceptance-old-", dir=HERE) as temp:
            root = Path(temp)
            secure_file(root / "fixture.json",
                        json.dumps({"kind": "synthetic-only", "reference": REF}).encode())
            label(root, "migrate", "missing-fixture-directory", code=3)
            self.assertFalse((root / "state").exists())
            (root / "legacy").mkdir(mode=0o700)
            secure_file(root / "legacy" / "config.json", EXPLICIT)
            secure_file(root / "legacy" / "activity.jsonl", EVENTS)
            label(root, "migrate", "committed")
            (root / "legacy").rename(root / "offline-legacy-fixture")
            committed = inventory(root, "state")
            label(root, "readback", "profile-readback-not-enabled", code=3)
            label(root, "migrate", "already-committed")
            self.assertEqual(inventory(root, "state"), committed)
            label(root, "rollback", "rolled-back")
            rolled_back = inventory(root, "state")
            label(root, "migrate", "already-rolled-back")
            label(root, "rollback", "already-rolled-back")
            self.assertEqual(inventory(root, "state"), rolled_back)

    def test_mismatched_or_unreadable_committed_settings_not_used(self):
        with case() as (root, _):
            label(root, "migrate", "committed")
            path = root / "state" / "current" / "settings.json"
            bad = json.loads(path.read_bytes())
            bad["profileId"] = "dev-00000000"
            path.write_bytes(json.dumps(bad).encode())
            label(root, "readback", "invalid-current-generation", code=3)
            label(root, "migrate", "invalid-current-generation", code=3)
            label(root, "rollback", "ambiguous-rollback-generation", code=3)
        with case() as (root, _):
            label(root, "migrate", "committed")
            (root / "state" / "current" / "settings.json").chmod(0o000)
            label(root, "readback", "invalid-current-generation", code=3)

if __name__ == "__main__":
    unittest.main(verbosity=2)
