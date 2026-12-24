"""Synthetic decision-table oracle only. No IO, Win32, mutators, or callsite.

External enum labels are assertions in tests, not trusted native evidence.
The returned action describes one future reviewed step, never executes it.
"""
from dataclasses import dataclass
from enum import Enum
import re

class Pair(Enum):
    ABSENT = "ABSENT"
    MATCHED = "MATCHED"
    PARTIAL = "PARTIAL"
    FOREIGN = "FOREIGN"
    UNKNOWN = "UNKNOWN"

class Witness(Enum):
    VERIFIED = "VERIFIED"
    REBOUND = "REBOUND"
    UNKNOWN = "UNKNOWN"

class Authority(Enum):
    STAGE_ONLY = "STAGE_ONLY"
    CLEAN_SEPARATE_REVIEW = "CLEAN_SEPARATE_REVIEW"
    REFUSE = "REFUSE"
    NOT_RUN = "NOT_RUN"

class Mode(Enum):
    FORWARD = "FORWARD"
    ROLLBACK = "ROLLBACK"

class Disk(Enum):
    OLD = "OLD"
    NEW = "NEW"
    UNKNOWN = "UNKNOWN"
    FOREIGN = "FOREIGN"

class Action(Enum):
    FORWARD_ONE = "FORWARD_ONE"
    RESTORE_ONE = "RESTORE_ONE"
    ACK_NO_REPLAY = "ACK_NO_REPLAY"  # Journal acknowledgment, not a surface mutation.
    VERIFY_FULL_RECEIPT = "VERIFY_FULL_RECEIPT"
    HOLD = "HOLD"

class Attempt(Enum):
    NEVER_ATTEMPTED = "NEVER_ATTEMPTED"
    PROVEN_UNAPPLIED = "PROVEN_UNAPPLIED"
    MAY_HAVE_RUN = "MAY_HAVE_RUN"

@dataclass(frozen=True)
class StepToken:
    plan_id: str
    attempt_id: str
    mode: Mode
    surface: int

@dataclass(frozen=True)
class Attribution:
    # Synthetic representation of independent native attribution; matching
    # strings alone would not establish this in the unimplemented native guard.
    token: StepToken
    observed: Disk

_ID = re.compile(r"[0-9a-f]{32}\Z")

def _matches_scope(token: StepToken | None, mode: Mode, idx: int) -> bool:
    return (type(token) is StepToken and type(token.plan_id) is str and
            type(token.attempt_id) is str and _ID.fullmatch(token.plan_id) is not None and
            _ID.fullmatch(token.attempt_id) is not None and
            token.mode is mode and type(token.surface) is int and token.surface == idx)

# Representative independently observed surfaces. PROGRAM means the entire
# owned program generation; a mixed file tree cannot be OLD or NEW.
SURFACES = ("PROGRAM", "LOCATION_KEY", "UNINSTALL_KEY", "DESKTOP_LINK", "MENU_LINK")

def path_decision(pair: Pair, witness: Witness | None) -> Authority:
    if type(pair) is not Pair or (witness is not None and type(witness) is not Witness):
        return Authority.REFUSE
    if pair in (Pair.PARTIAL, Pair.FOREIGN) or witness is Witness.REBOUND:
        return Authority.REFUSE
    if pair is Pair.UNKNOWN:
        return Authority.NOT_RUN
    if pair is Pair.ABSENT:
        return (Authority.CLEAN_SEPARATE_REVIEW if witness is None else Authority.REFUSE)
    return Authority.STAGE_ONLY if witness is Witness.VERIFIED else Authority.NOT_RUN

def recovery_decision(mode: Mode, committed: int, restored: int, states: tuple[Disk, ...],
                      *, intent_verified: bool, held_witness: Witness,
                      backup_verified: bool, attempt: Attempt, forward_reconciled: bool | None,
                      active_intent: StepToken | None,
                      attribution: Attribution | None = None) -> tuple[Action, int | None]:
    hold = (Action.HOLD, None)
    n = len(SURFACES)
    if (type(mode) is not Mode or type(committed) is not int or type(restored) is not int or
        not 0 <= restored <= committed <= n or
        type(states) is not tuple or len(states) != n or
        intent_verified is not True or held_witness is not Witness.VERIFIED or
        backup_verified is not True or type(attempt) is not Attempt or
        any(s not in (Disk.OLD, Disk.NEW) for s in states)):
        return hold
    if ((mode is Mode.FORWARD and restored != 0) or
        (mode is Mode.ROLLBACK and forward_reconciled is not True)):
        return hold
    expected_new_count = committed if mode is Mode.FORWARD else committed - restored
    expected = (Disk.NEW,) * expected_new_count + (Disk.OLD,) * (n - expected_new_count)
    if ((mode is Mode.FORWARD and committed == n) or
        (mode is Mode.ROLLBACK and restored == committed)):
        return ((Action.VERIFY_FULL_RECEIPT, None)
                if states == expected and active_intent is None and attribution is None
                and attempt is Attempt.NEVER_ATTEMPTED else hold)

    forward = mode is Mode.FORWARD
    idx = committed if forward else expected_new_count - 1
    if (not _matches_scope(active_intent, mode, idx) or
        states[:idx] != expected[:idx] or states[idx + 1:] != expected[idx + 1:]):
        return hold
    if states[idx] is (Disk.NEW if forward else Disk.OLD):
        owned = (attempt is Attempt.MAY_HAVE_RUN and type(attribution) is Attribution and
                 _matches_scope(attribution.token, mode, idx) and
                 attribution.token == active_intent and attribution.observed is states[idx])
        return (Action.ACK_NO_REPLAY, idx) if owned else hold
    if attempt is Attempt.MAY_HAVE_RUN or attribution is not None:
        return hold
    return (Action.FORWARD_ONE if forward else Action.RESTORE_ONE, idx)
