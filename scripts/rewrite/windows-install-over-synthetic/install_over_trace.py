"""Test-only verifier of an ordered, synthetic install-over receipt.

No Win32, filesystem, subprocess, package or secret-store operations. All values
are fabricated test evidence; PASS cannot imply that any Windows phase ran.
"""
import re
from dataclasses import dataclass
from enum import Enum

class Outcome(Enum):
    PASS = "PASS"
    FAIL = "FAIL"
    NOT_RUN = "NOT_RUN"

class Phase(Enum):
    LEGACY = "LEGACY"
    UPGRADE = "UPGRADE"
    REPEAT = "REPEAT"
    ROLLBACK = "ROLLBACK"

@dataclass(frozen=True)
class Proof:
    location: str
    legacy_sha256: str
    candidate_sha256: str
    original_snapshot: str

@dataclass(frozen=True)
class TraceStep:
    phase: Phase
    location: str | None
    executable_sha256: str | None
    original_snapshot: str | None
    selected_snapshot: str | None
    override_used: bool | None
    registrations: int | None
    shortcuts_exact: bool | None

_ORDER = (Phase.LEGACY, Phase.UPGRADE, Phase.REPEAT, Phase.ROLLBACK)
_DIGEST = re.compile(r"[0-9a-f]{64}\Z")

def _is_sha256(value):
    return isinstance(value, str) and _DIGEST.fullmatch(value) is not None

def assess(proof: Proof, steps: tuple[TraceStep, ...] | list[TraceStep]) -> Outcome:
    if (not isinstance(proof.location, str) or not proof.location or
        not all(map(_is_sha256, (proof.legacy_sha256, proof.candidate_sha256, proof.original_snapshot))) or
        proof.legacy_sha256 == proof.candidate_sha256 or len(steps) > len(_ORDER)):
        return Outcome.FAIL
    missing = len(steps) != len(_ORDER)
    first_import = None
    for expected_phase, step in zip(_ORDER, steps):
        if step.phase is not expected_phase:
            return Outcome.FAIL
        candidate = step.phase in (Phase.UPGRADE, Phase.REPEAT)
        expected_exe = proof.candidate_sha256 if candidate else proof.legacy_sha256
        fields = ((step.location, proof.location), (step.executable_sha256, expected_exe),
                  (step.original_snapshot, proof.original_snapshot),
                  (step.override_used, not candidate), (step.registrations, 1),
                  (step.shortcuts_exact, True))
        for actual, expected in fields:
            if actual is None:
                missing = True
            elif type(actual) is not type(expected) or actual != expected:
                return Outcome.FAIL
        selected = step.selected_snapshot
        if step.phase is Phase.LEGACY:
            if selected is not None:
                return Outcome.FAIL
            continue
        if selected is None:
            missing = True
            continue
        if not _is_sha256(selected):
            return Outcome.FAIL
        if step.phase is Phase.UPGRADE:
            first_import = selected
        elif step.phase is Phase.REPEAT and first_import is not None and selected != first_import:
            return Outcome.FAIL
        elif step.phase is Phase.ROLLBACK and selected != proof.original_snapshot:
            return Outcome.FAIL
    return Outcome.NOT_RUN if missing else Outcome.PASS
