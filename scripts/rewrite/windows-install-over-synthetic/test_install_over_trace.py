"""Synthetic contract only. This never runs an installer or uses native state."""
from dataclasses import replace
from hashlib import sha256
from unittest import TestCase
from install_over_trace import Outcome, Phase, Proof, TraceStep, assess

OLD = sha256(b"synthetic prior executable").hexdigest()
NEW = sha256(b"synthetic distinct candidate executable").hexdigest()
BEFORE = sha256(b"synthetic original profile bytes").hexdigest()
CLONE = sha256(b"synthetic imported disposable profile").hexdigest()
ROOT = r"C:\Users\Synthetic\Applications\ComGu Test"
DEFAULT = r"C:\Users\Synthetic\AppData\Local\Programs\ComGu"

def fixture():
    return (
        TraceStep(Phase.LEGACY, ROOT, OLD, BEFORE, None, True, 1, True),
        TraceStep(Phase.UPGRADE, ROOT, NEW, BEFORE, CLONE, False, 1, True),
        TraceStep(Phase.REPEAT, ROOT, NEW, BEFORE, CLONE, False, 1, True),
        TraceStep(Phase.ROLLBACK, ROOT, OLD, BEFORE, BEFORE, True, 1, True),
    )

def check(steps):
    return assess(Proof(ROOT, OLD, NEW, BEFORE), steps)


class InstallOverTraceTests(TestCase):
    def test_exact_synthetic_trace(self):
        self.assertEqual(check(fixture()), Outcome.PASS)

    def test_trace_without_rollback_is_not_run(self):
        self.assertEqual(check(fixture()[:3]), Outcome.NOT_RUN)

    def test_missing_later_stage_does_not_hide_observed_failure(self):
        steps = fixture()
        self.assertEqual(check((steps[0], replace(steps[1], location=DEFAULT))), Outcome.FAIL)

    def test_candidate_and_repeat_each_must_discover_without_override(self):
        for index in (1, 2):
            with self.subTest(index=index):
                steps = list(fixture())
                steps[index] = replace(steps[index], override_used=True)
                self.assertEqual(check(steps), Outcome.FAIL)

    def test_different_location_not_an_update(self):
        steps = list(fixture())
        steps[1] = replace(steps[1], location=DEFAULT)
        self.assertEqual(check(steps), Outcome.FAIL)

    def test_original_profile_bytes_never_change(self):
        for index in (0, 1, 2, 3):
            with self.subTest(index=index):
                steps = list(fixture())
                steps[index] = replace(steps[index], original_snapshot=CLONE)
                self.assertEqual(check(steps), Outcome.FAIL)

    def test_repeated_import_must_not_change_imported_snapshot(self):
        steps = list(fixture())
        steps[2] = replace(steps[2], selected_snapshot=BEFORE)
        self.assertEqual(check(steps), Outcome.FAIL)

    def test_rollback_requires_original_binary_and_snapshot(self):
        for skew in ({"executable_sha256": NEW}, {"selected_snapshot": CLONE}):
            with self.subTest(skew=skew):
                steps = list(fixture())
                steps[3] = replace(steps[3], **skew)
                self.assertEqual(check(steps), Outcome.FAIL)

    def test_duplicate_registration_or_stale_shortcut_fails(self):
        for skew in ({"registrations": 2}, {"shortcuts_exact": False}):
            with self.subTest(skew=skew):
                steps = list(fixture())
                steps[1] = replace(steps[1], **skew)
                self.assertEqual(check(steps), Outcome.FAIL)

    def test_out_of_order_or_missing_prefix_is_not_valid(self):
        steps = fixture()
        self.assertEqual(check((steps[0], steps[2], steps[1], steps[3])), Outcome.FAIL)
        self.assertEqual(check(steps[1:]), Outcome.FAIL)

    def test_missing_readiness_remains_not_run_not_fail(self):
        steps = list(fixture())
        steps[1] = replace(steps[1], shortcuts_exact=None)
        self.assertEqual(check(steps), Outcome.NOT_RUN)

    def test_equal_old_and_new_hashes_cannot_define_proof(self):
        self.assertEqual(assess(Proof(ROOT, OLD, OLD, BEFORE), fixture()), Outcome.FAIL)
