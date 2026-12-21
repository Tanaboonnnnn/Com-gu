use super::{reference::TestCatalog, *};
use LineageResult::*;
use Observation::{Absent, NotObserved, Present};

fn observed() -> (
    Registration,
    TestCatalog,
    PayloadObservation,
    HeldObservation,
) {
    let selection = SelectionStamp::from_trusted_binder([1; 16]).unwrap();
    (
        Registration {
            view: RegistryView::CurrentUser64,
            selected_location: Record {
                key: RecordKey::InstallLocation,
                value: RegistryField::FieldPresent(selection),
            },
            uninstall_version: Record {
                key: RecordKey::UninstallIdentity,
                value: RegistryField::FieldPresent(DisplayVersion::from_reg_value(
                    true,
                    &[52, 46, 49, 46, 55, 0],
                )),
            },
            competitor: CompetitorRecord {
                key: RecordKey::CompetingUninstall,
                presence: KeyPresence::Absent,
            },
        },
        TestCatalog {
            source: V417_SOURCE,
            setup: V417_SETUP,
            program: ProgramDigest([2; 32]),
            asar: AsarDigest([3; 32]),
        },
        PayloadObservation {
            selection,
            program: ProgramDigest([2; 32]),
            asar: AsarDigest([3; 32]),
            asar_version: AsarVersion::from_package_version("4.1.7"),
        },
        HeldObservation {
            before: selection,
            after: selection,
            state: HandleState::ReportedUnchanged,
        },
    )
}

fn evaluate(
    before: Registration,
    after: Registration,
    catalog: &TestCatalog,
    payload: &PayloadObservation,
    held: &HeldObservation,
) -> LineageResult {
    evaluate_test_catalog(
        LineageInput {
            scope: Scope::SameAccountWindowsX64Nsis,
            before,
            after,
            current_binding: Present(current(1)),
            payload: Present(payload),
            held: Present(held),
        },
        catalog,
    )
}

fn evaluate_test_catalog(input: LineageInput<'_>, catalog: &TestCatalog) -> LineageResult {
    match assess_observations(input) {
        Ok(payload) if reference::matches_test_catalog(catalog, payload) => {
            ConsistentReportedEvidence
        }
        Ok(_) => Contradiction,
        Err(result) => result,
    }
}

#[test]
fn exact_v417_catalog_registry_and_held_payload_reports_agree() {
    let (reg, catalog, payload, held) = observed();
    assert_eq!(
        evaluate(reg, reg, &catalog, &payload, &held),
        ConsistentReportedEvidence
    );
    assert!(SelectionStamp::from_trusted_binder([0; 16]).is_none());
}

#[test]
fn incorrect_view_swapped_key_or_competing_identity_cannot_be_reused() {
    let (reg, catalog, payload, held) = observed();
    for altered in [
        Registration {
            view: RegistryView::Other,
            ..reg
        },
        Registration {
            selected_location: Record {
                key: RecordKey::UninstallIdentity,
                ..reg.selected_location
            },
            ..reg
        },
        Registration {
            uninstall_version: Record {
                key: RecordKey::InstallLocation,
                ..reg.uninstall_version
            },
            ..reg
        },
        Registration {
            competitor: CompetitorRecord {
                key: RecordKey::Other,
                presence: KeyPresence::Absent,
            },
            ..reg
        },
        Registration {
            competitor: CompetitorRecord {
                key: RecordKey::CompetingUninstall,
                presence: KeyPresence::Present,
            },
            ..reg
        },
    ] {
        assert_eq!(
            evaluate(altered, altered, &catalog, &payload, &held),
            Contradiction
        );
    }
    let unknown = Registration {
        competitor: CompetitorRecord {
            key: RecordKey::CompetingUninstall,
            presence: KeyPresence::NotObserved,
        },
        ..reg
    };
    assert_eq!(
        evaluate(unknown, unknown, &catalog, &payload, &held),
        Unavailable
    );
    let competitor_seen = Registration {
        competitor: CompetitorRecord {
            key: RecordKey::CompetingUninstall,
            presence: KeyPresence::Present,
        },
        ..reg
    };
    assert_eq!(
        evaluate(unknown, competitor_seen, &catalog, &payload, &held),
        Contradiction
    );
}

#[test]
fn rebound_registry_and_handles_conflict_even_when_version_and_digests_match() {
    let (reg, catalog, mut payload, mut held) = observed();
    let stale = SelectionStamp::from_trusted_binder([7; 16]).unwrap();
    let rebound = Registration {
        selected_location: Record {
            value: RegistryField::FieldPresent(stale),
            ..reg.selected_location
        },
        ..reg
    };
    assert_eq!(
        evaluate(reg, rebound, &catalog, &payload, &held),
        Contradiction
    );
    assert_eq!(
        evaluate(rebound, rebound, &catalog, &payload, &held),
        Contradiction
    );
    let original_stamp = held.before;
    held.before = stale;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    held.before = original_stamp;
    held.after = stale;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    held.after = held.before;
    held.state = HandleState::ReportedChanged;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    held.state = HandleState::NotObserved;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Unavailable);
    held.state = HandleState::ReportedUnchanged;
    payload.selection = stale;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
}

#[test]
fn display_version_and_program_manifest_version_must_each_match_exactly() {
    let (reg, catalog, mut payload, held) = observed();
    for (kind, raw) in [
        (false, &[52, 46, 49, 46, 55, 0][..]),
        (true, &[52, 46, 49, 46, 55][..]),
        (true, &[52, 46, 49, 46, 54, 0][..]),
        (true, &[52, 46, 49, 46, 55, 0, 0][..]),
    ] {
        let stale = Registration {
            uninstall_version: Record {
                value: RegistryField::FieldPresent(DisplayVersion::from_reg_value(kind, raw)),
                ..reg.uninstall_version
            },
            ..reg
        };
        assert_eq!(
            evaluate(stale, stale, &catalog, &payload, &held),
            Contradiction
        );
    }
    payload.asar_version = AsarVersion::from_package_version("4.1.7 ");
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
}

#[test]
fn package_outer_and_both_installed_digest_roles_are_not_interchangeable() {
    let (reg, mut catalog, mut payload, held) = observed();
    payload.program = ProgramDigest([40; 32]);
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    payload.program = catalog.program;
    payload.asar = AsarDigest([41; 32]);
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    payload.program = ProgramDigest(catalog.asar.0);
    payload.asar = AsarDigest(catalog.program.0);
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    payload.asar = catalog.asar;
    payload.program = ProgramDigest(V417_SETUP.0);
    catalog.program = payload.program;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    payload.program = ProgramDigest([2; 32]);
    catalog.program = payload.program;
    payload.asar = AsarDigest(V417_SETUP.0);
    catalog.asar = payload.asar;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    payload.asar = AsarDigest([3; 32]);
    catalog.asar = payload.asar;
    catalog.setup = SetupDigest(payload.asar.0);
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    catalog.setup = V417_SETUP;
    catalog.program = ProgramDigest([0; 32]);
    payload.program = catalog.program;
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
    catalog.program = ProgramDigest([2; 32]);
    payload.program = catalog.program;
    catalog.source = [b'x'; 40];
    assert_eq!(evaluate(reg, reg, &catalog, &payload, &held), Contradiction);
}

#[test]
fn missing_is_not_clean_install_and_unsupported_is_not_failure() {
    let (reg, catalog, payload, held) = observed();
    let vacant = Registration {
        selected_location: Record {
            value: RegistryField::KeyAbsent,
            ..reg.selected_location
        },
        uninstall_version: Record {
            value: RegistryField::KeyAbsent,
            ..reg.uninstall_version
        },
        ..reg
    };
    let partial = Registration {
        uninstall_version: vacant.uninstall_version,
        ..reg
    };
    assert_eq!(
        evaluate(partial, partial, &catalog, &payload, &held),
        Contradiction
    );
    let empty = || LineageInput {
        scope: Scope::SameAccountWindowsX64Nsis,
        before: vacant,
        after: vacant,
        current_binding: Absent,
        payload: Absent,
        held: Absent,
    };
    assert_eq!(assess(empty()), NoPredecessorRecorded);
    assert_eq!(
        assess(LineageInput {
            current_binding: Present(current(1)),
            ..empty()
        }),
        Contradiction
    );
    assert_eq!(
        assess(LineageInput {
            current_binding: NotObserved,
            ..empty()
        }),
        Unavailable
    );
    assert_eq!(
        assess(LineageInput {
            payload: NotObserved,
            ..empty()
        }),
        Unavailable
    );
    assert_eq!(
        assess(LineageInput {
            payload: Present(&payload),
            ..empty()
        }),
        Contradiction
    );
    assert_eq!(
        assess(LineageInput {
            scope: Scope::Other,
            ..empty()
        }),
        NotApplicable
    );
    assert_eq!(
        assess(LineageInput {
            scope: Scope::Unobservable,
            ..empty()
        }),
        Unavailable
    );
    assert_eq!(
        assess(LineageInput {
            before: reg,
            after: reg,
            current_binding: Present(current(1)),
            payload: NotObserved,
            held: Present(&held),
            ..empty()
        }),
        Unavailable,
    );
}

fn current(value: u8) -> CurrentBinding {
    CurrentBinding::from_trusted_current_observation([value; 16]).unwrap()
}

#[test]
fn present_incomplete_keys_never_become_two_whole_missing_keys() {
    let (reg, _, _, _) = observed();
    let check = |registration| {
        assess(LineageInput {
            scope: Scope::SameAccountWindowsX64Nsis,
            before: registration,
            after: registration,
            current_binding: Absent,
            payload: Absent,
            held: Absent,
        })
    };
    let absent = Registration {
        selected_location: Record {
            value: RegistryField::KeyAbsent,
            ..reg.selected_location
        },
        uninstall_version: Record {
            value: RegistryField::KeyAbsent,
            ..reg.uninstall_version
        },
        ..reg
    };
    assert_eq!(check(absent), NoPredecessorRecorded);
    for (location, uninstall) in [(true, false), (false, true), (true, true)] {
        let mut report = absent;
        if location {
            report.selected_location.value = RegistryField::KeyPresentIncomplete;
        }
        if uninstall {
            report.uninstall_version.value = RegistryField::KeyPresentIncomplete;
        }
        assert_eq!(check(report), Contradiction);
    }
    let mut report = absent;
    report.selected_location.value = RegistryField::NotObserved;
    assert_eq!(check(report), Unavailable);
    report = absent;
    report.uninstall_version.value = RegistryField::NotObserved;
    assert_eq!(check(report), Unavailable);

    // No competitor field is required: existence of that key alone conflicts.
    report = absent;
    report.competitor.presence = KeyPresence::Present;
    assert_eq!(check(report), Contradiction);
    report.competitor.presence = KeyPresence::NotObserved;
    assert_eq!(check(report), Unavailable);
}

#[test]
fn coherent_old_set_needs_an_independently_current_binding_report() {
    let (old_registration, catalog, old_payload, old_held) = observed();
    let check = |current_binding| {
        evaluate_test_catalog(
            LineageInput {
                scope: Scope::SameAccountWindowsX64Nsis,
                before: old_registration,
                after: old_registration,
                current_binding,
                payload: Present(&old_payload),
                held: Present(&old_held),
            },
            &catalog,
        )
    };
    assert_eq!(check(Present(current(2))), Contradiction);
    assert_eq!(check(Absent), Contradiction);
    assert_eq!(check(NotObserved), Unavailable);
    // If the caller wrongly reports the old stamp as the current one, pure
    // inputs cannot establish freshness. The result carries no data/action.
    assert_eq!(check(Present(current(1))), ConsistentReportedEvidence);
    assert!(CurrentBinding::from_trusted_current_observation([0; 16]).is_none());
}

#[test]
fn public_entrypoint_uses_only_published_reference_without_supplying_other_evidence() {
    let (reg, _, invented, held) = observed();
    let (program, asar) = reference::published_digests_for_test();
    let matching = PayloadObservation {
        program,
        asar,
        ..invented
    };
    let input = || LineageInput {
        scope: Scope::SameAccountWindowsX64Nsis,
        before: reg,
        after: reg,
        current_binding: Present(current(1)),
        payload: Present(&matching),
        held: Present(&held),
    };

    // Copying the public values into an inert report is not native proof.
    assert_eq!(assess(input()), ConsistentReportedEvidence);
    assert_eq!(
        assess(LineageInput {
            payload: Present(&invented),
            ..input()
        }),
        Contradiction
    );
    let outer = PayloadObservation {
        program: ProgramDigest(V417_SETUP.0),
        ..matching
    };
    assert_eq!(
        assess(LineageInput {
            payload: Present(&outer),
            ..input()
        }),
        Contradiction
    );
    let stale_version = PayloadObservation {
        asar_version: AsarVersion::from_package_version("4.1.6"),
        ..matching
    };
    assert_eq!(
        assess(LineageInput {
            payload: Present(&stale_version),
            ..input()
        }),
        Contradiction
    );
    assert_eq!(
        assess(LineageInput {
            payload: NotObserved,
            ..input()
        }),
        Unavailable
    );
    assert_eq!(
        assess(LineageInput {
            held: NotObserved,
            ..input()
        }),
        Unavailable
    );
    let changed = HeldObservation {
        state: HandleState::ReportedChanged,
        ..held
    };
    assert_eq!(
        assess(LineageInput {
            held: Present(&changed),
            ..input()
        }),
        Contradiction
    );
    assert_eq!(
        assess(LineageInput {
            current_binding: NotObserved,
            ..input()
        }),
        Unavailable
    );
    assert_eq!(
        assess(LineageInput {
            current_binding: Present(current(2)),
            ..input()
        }),
        Contradiction
    );
    assert_eq!(
        assess(LineageInput {
            scope: Scope::Other,
            ..input()
        }),
        NotApplicable
    );
}
