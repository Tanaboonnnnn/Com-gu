"""Pure synthetic path-authority and interruption examples; no Windows calls."""
from dataclasses import replace
from unittest import TestCase

from install_over_recovery import (
    Action, Attempt, Attribution, Authority, Disk, Mode, Pair, StepToken, Witness,
    path_decision, recovery_decision,
)

O, N, U, F = Disk.OLD, Disk.NEW, Disk.UNKNOWN, Disk.FOREIGN
GOOD = Witness.VERIFIED
CLEAN_DISCOVERY = None
PLAN = "01" * 16
ATTEMPT = "23" * 16

def token(mode, index):
    return StepToken(PLAN, ATTEMPT, mode, index)

def receipt(mode, index):
    return Attribution(token(mode, index), N if mode is Mode.FORWARD else O)


class PathAuthorityTests(TestCase):
    def test_only_verified_matching_pair_and_held_witness_can_stage(self):
        self.assertEqual(path_decision(Pair.MATCHED, GOOD), Authority.STAGE_ONLY)
        self.assertEqual(path_decision(Pair.MATCHED, Witness.REBOUND), Authority.REFUSE)
        self.assertEqual(path_decision(Pair.MATCHED, Witness.UNKNOWN), Authority.NOT_RUN)

    def test_absent_in_both_keys_is_separate_review_not_fallback(self):
        self.assertEqual(path_decision(Pair.ABSENT, CLEAN_DISCOVERY),
                         Authority.CLEAN_SEPARATE_REVIEW)
        self.assertEqual(path_decision(Pair.ABSENT, GOOD), Authority.REFUSE)

    def test_partial_and_foreign_dont_become_clean_or_staging(self):
        for pair in (Pair.PARTIAL, Pair.FOREIGN):
            with self.subTest(pair=pair):
                self.assertEqual(path_decision(pair, GOOD), Authority.REFUSE)

    def test_unknown_registry_read_never_counts_as_absence(self):
        self.assertEqual(path_decision(Pair.UNKNOWN, CLEAN_DISCOVERY), Authority.NOT_RUN)

    def test_mcp_strings_are_not_authority(self):
        self.assertEqual(path_decision("MATCHED", "VERIFIED"), Authority.REFUSE)


class RecoveryTests(TestCase):
    def plan(self, mode, committed, restored, states, **changes):
        index = committed if mode is Mode.FORWARD else committed - restored - 1
        kw = dict(intent_verified=True, held_witness=GOOD, backup_verified=True,
                  attempt=Attempt.NEVER_ATTEMPTED, forward_reconciled=True,
                  active_intent=token(mode, index) if 0 <= index < 5 else None)
        return recovery_decision(mode, committed, restored, states, **(kw | changes))

    def test_forward_exact_old_active_step_can_attempt_once(self):
        self.assertEqual(self.plan(Mode.FORWARD, 2, 0, (N, N, O, O, O)),
                         (Action.FORWARD_ONE, 2))

    def test_forward_observed_new_acks_no_replay_at_every_boundary(self):
        for i in range(5):
            with self.subTest(step=i):
                found = (N,) * (i + 1) + (O,) * (4 - i)
                self.assertEqual(self.plan(Mode.FORWARD, i, 0, found,
                                           attempt=Attempt.MAY_HAVE_RUN,
                                           attribution=receipt(Mode.FORWARD, i)),
                                 (Action.ACK_NO_REPLAY, i))

    def test_observed_postcondition_can_ack_even_if_return_was_lost(self):
        self.assertEqual(self.plan(Mode.FORWARD, 1, 0, (N, N, O, O, O),
                                   attempt=Attempt.MAY_HAVE_RUN, attribution=receipt(Mode.FORWARD, 1)),
                         (Action.ACK_NO_REPLAY, 1))
        self.assertEqual(self.plan(Mode.ROLLBACK, 1, 0, (O,) * 5,
                                   attempt=Attempt.MAY_HAVE_RUN, attribution=receipt(Mode.ROLLBACK, 0)),
                         (Action.ACK_NO_REPLAY, 0))

    def test_postcondition_without_matching_plausible_attempt_cannot_ack_either_mode(self):
        for mode, count in ((Mode.FORWARD, 0), (Mode.ROLLBACK, 1)):
            states = (N, O, O, O, O) if mode is Mode.FORWARD else (O,) * 5
            own = receipt(mode, 0)
            for attempted in (Attempt.NEVER_ATTEMPTED, Attempt.PROVEN_UNAPPLIED):
                with self.subTest(mode=mode, attempted=attempted):
                    self.assertEqual(self.plan(mode, count, 0, states, attempt=attempted,
                                               attribution=own), (Action.HOLD, None))
            foreign = (None, replace(own, token=replace(own.token, plan_id="45" * 16)),
                       replace(own, token=replace(own.token, attempt_id="45" * 16)),
                       replace(own, token=replace(own.token, surface=1)),
                       replace(own, token=replace(own.token, mode=(
                           Mode.ROLLBACK if mode is Mode.FORWARD else Mode.FORWARD))),
                       replace(own, observed=O if mode is Mode.FORWARD else N))
            for witness in foreign:
                with self.subTest(mode=mode, witness=witness):
                    self.assertEqual(self.plan(mode, count, 0, states, attempt=Attempt.MAY_HAVE_RUN,
                                               attribution=witness), (Action.HOLD, None))

    def test_original_surface_with_contradictory_receipt_holds(self):
        for mode, count, states in ((Mode.FORWARD, 0, (O,) * 5),
                                    (Mode.ROLLBACK, 1, (N, O, O, O, O))):
            self.assertEqual(self.plan(mode, count, 0, states, attribution=receipt(mode, 0)),
                             (Action.HOLD, None))

    def test_rollback_requires_forward_reconciliation_even_with_recognized_program(self):
        for resolution in (False, None):
            self.assertEqual(self.plan(Mode.ROLLBACK, 1, 0, (N, O, O, O, O),
                                       forward_reconciled=resolution), (Action.HOLD, None))
            self.assertEqual(self.plan(Mode.ROLLBACK, 1, 0, (O,) * 5, forward_reconciled=resolution,
                                       attempt=Attempt.MAY_HAVE_RUN,
                                       attribution=receipt(Mode.ROLLBACK, 0)), (Action.HOLD, None))

    def test_invalid_active_intent_and_stale_finish_evidence_hold(self):
        self.assertEqual(self.plan(Mode.FORWARD, 0, 0, (O,) * 5, active_intent=None),
                         (Action.HOLD, None))
        self.assertEqual(self.plan(Mode.FORWARD, 0, 0, (O,) * 5, active_intent=token(Mode.FORWARD, 1)),
                         (Action.HOLD, None))
        self.assertEqual(self.plan(Mode.FORWARD, 5, 0, (N,) * 5, active_intent=token(Mode.FORWARD, 4)),
                         (Action.HOLD, None))
        self.assertEqual(self.plan(Mode.FORWARD, 5, 0, (N,) * 5, attempt=Attempt.MAY_HAVE_RUN),
                         (Action.HOLD, None))

    def test_unchanged_surface_cannot_replay_unsettled_prior_attempt(self):
        for mode, count, states in ((Mode.FORWARD, 0, (O,) * 5),
                                    (Mode.ROLLBACK, 1, (N, O, O, O, O))):
            with self.subTest(mode=mode):
                self.assertEqual(self.plan(mode, count, 0, states,
                                           attempt=Attempt.MAY_HAVE_RUN), (Action.HOLD, None))

    def test_independently_proven_unapplied_intent_may_resume_once(self):
        self.assertEqual(self.plan(Mode.FORWARD, 0, 0, (O,) * 5,
                                   attempt=Attempt.PROVEN_UNAPPLIED),
                         (Action.FORWARD_ONE, 0))

    def test_forward_unknown_foreign_or_nonlocal_delta_holds(self):
        for states in ((N, U, O, O, O), (N, F, O, O, O),
                       (N, O, N, O, O), (O, O, O, O, O)):
            with self.subTest(states=states):
                self.assertEqual(self.plan(Mode.FORWARD, 1, 0, states), (Action.HOLD, None))

    def test_unverified_witness_intent_or_backup_never_writes(self):
        for changes in ({"intent_verified": False}, {"intent_verified": None},
                        {"held_witness": Witness.REBOUND}, {"backup_verified": False}):
            self.assertEqual(self.plan(Mode.FORWARD, 0, 0, (O,) * 5, **changes),
                             (Action.HOLD, None))

    def test_rollback_acts_in_reverse_after_explicit_committed_prefix(self):
        for commits in range(1, 6):
            for restored in range(commits):
                j = commits - restored - 1
                old_on_right = 5 - (j + 1)
                states = (N,) * (j + 1) + (O,) * old_on_right
                ack_states = (N,) * j + (O,) * (old_on_right + 1)
                with self.subTest(commits=commits, restored=restored):
                    self.assertEqual(self.plan(Mode.ROLLBACK, commits, restored, states),
                                     (Action.RESTORE_ONE, j))
                    self.assertEqual(self.plan(Mode.ROLLBACK, commits, restored, ack_states,
                                               attempt=Attempt.MAY_HAVE_RUN,
                                               attribution=receipt(Mode.ROLLBACK, j)),
                                     (Action.ACK_NO_REPLAY, j))

    def test_rollback_cannot_erase_unattributed_active_forward_result(self):
        self.assertEqual(self.plan(Mode.ROLLBACK, 2, 0, (N, N, N, O, O)),
                         (Action.HOLD, None))

    def test_rollback_ambiguous_or_missing_backup_holds(self):
        self.assertEqual(self.plan(Mode.ROLLBACK, 2, 0, (N, U, O, O, O)),
                         (Action.HOLD, None))
        self.assertEqual(self.plan(Mode.ROLLBACK, 2, 1, (N, O, O, O, O),
                                   backup_verified=None), (Action.HOLD, None))

    def test_final_observed_state_is_next_verification_not_runtime_pass(self):
        self.assertEqual(self.plan(Mode.FORWARD, 5, 0, (N,) * 5),
                         (Action.VERIFY_FULL_RECEIPT, None))
        self.assertEqual(self.plan(Mode.ROLLBACK, 3, 3, (O,) * 5),
                         (Action.VERIFY_FULL_RECEIPT, None))
        self.assertEqual(self.plan(Mode.ROLLBACK, 3, 3, (O, O, N, O, O)),
                         (Action.HOLD, None))

    def test_invalid_progress_cannot_be_resume_authority(self):
        for counters in ((-1, 0), (6, 0), (1, 2), (True, 0)):
            with self.subTest(counters=counters):
                self.assertEqual(self.plan(Mode.ROLLBACK, *counters, (O,) * 5),
                                 (Action.HOLD, None))
