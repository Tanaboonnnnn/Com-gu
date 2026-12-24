use super::*;

const FIRST: &str = "aabbccdd-0000-4000-8000-000000000001";
const SECOND: &str = "aabbccdd-0000-4000-8000-000000000002";
const ABSENT: &str = "aabbccdd-0000-4000-8000-000000000003";
const OWNER: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const OTHER_OWNER: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const REQ: &str = "3333333333333333333333333333333333333333333333333333333333333333";
const FINGERPRINT: &str = "4444444444444444444444444444444444444444444444444444444444444444";
const SAFE_INT: i64 = 9_007_199_254_740_991;

fn row() -> LegacyReceiptRow<'static> {
    LegacyReceiptRow {
        id: FIRST,
        owner: OWNER,
        req: REQ,
        fingerprint: FINGERPRINT,
        state: "running",
        code: None,
        created: 10,
        updated: 20,
    }
}

#[test]
fn exact_v4_state_vocabulary_does_not_conflate_history_with_liveness() {
    for (label, code, disposition) in [
        ("queued", None, HistoricalDisposition::Unresolved),
        ("awaiting_approval", None, HistoricalDisposition::Unresolved),
        ("running", None, HistoricalDisposition::Unresolved),
        ("cancelling", None, HistoricalDisposition::Unresolved),
        ("blocked", None, HistoricalDisposition::RecordedTerminal),
        ("interrupted", None, HistoricalDisposition::RecordedTerminal),
        (
            "succeeded",
            Some(0),
            HistoricalDisposition::RecordedTerminal,
        ),
        ("failed", Some(17), HistoricalDisposition::RecordedTerminal),
        ("cancelled", None, HistoricalDisposition::RecordedTerminal),
        (
            "cancelled",
            Some(-2),
            HistoricalDisposition::RecordedTerminal,
        ),
    ] {
        let selected = inspect_selected_v4_receipt(
            &[LegacyReceiptRow {
                state: label,
                code,
                ..row()
            }],
            FIRST,
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected.recorded_state(), (disposition, label), "{label}");
        assert_eq!(selected.recorded_exit_code(), code);
    }
}

#[test]
fn malformed_persisted_field_or_inconsistent_v4_status_is_not_coerced() {
    let present = row();
    for malformed in [
        LegacyReceiptRow {
            id: "not-a-uuid",
            ..present
        },
        LegacyReceiptRow {
            id: "AABBCCDD-0000-4000-8000-000000000001",
            ..present
        },
        LegacyReceiptRow {
            owner: "31",
            ..present
        },
        LegacyReceiptRow { req: "", ..present },
        LegacyReceiptRow {
            fingerprint: "Z444444444444444444444444444444444444444444444444444444444444444",
            ..present
        },
        LegacyReceiptRow {
            state: "timed_out",
            ..present
        },
        LegacyReceiptRow {
            state: "Running",
            ..present
        },
        LegacyReceiptRow {
            state: "running ",
            ..present
        },
        LegacyReceiptRow {
            state: "succeeded",
            code: None,
            ..present
        },
        LegacyReceiptRow {
            state: "succeeded",
            code: Some(1),
            ..present
        },
        LegacyReceiptRow {
            state: "failed",
            code: Some(0),
            ..present
        },
        LegacyReceiptRow {
            state: "queued",
            code: Some(0),
            ..present
        },
        LegacyReceiptRow {
            state: "blocked",
            code: Some(0),
            ..present
        },
        LegacyReceiptRow {
            state: "interrupted",
            code: Some(0),
            ..present
        },
        LegacyReceiptRow {
            state: "cancelled",
            code: Some(SAFE_INT + 1),
            ..present
        },
        LegacyReceiptRow {
            state: "cancelled",
            code: Some(-SAFE_INT - 1),
            ..present
        },
    ] {
        assert_eq!(
            inspect_selected_v4_receipt(&[malformed], FIRST),
            Err(HistoricalFormatError::InvalidRow)
        );
    }
}

#[test]
fn timestamp_and_exit_bounds_are_exact_and_clock_rollback_is_not_rewritten() {
    let valid = LegacyReceiptRow {
        created: SAFE_INT,
        updated: 1,
        state: "cancelled",
        code: Some(-SAFE_INT),
        ..row()
    };
    let receipt = inspect_selected_v4_receipt(&[valid], FIRST)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.created_at(), SAFE_INT as u64);
    assert_eq!(receipt.updated_at(), 1);
    assert_eq!(receipt.recorded_exit_code(), Some(-SAFE_INT));
    for malformed in [
        LegacyReceiptRow {
            created: -1,
            ..valid
        },
        LegacyReceiptRow {
            updated: -1,
            ..valid
        },
        LegacyReceiptRow {
            created: SAFE_INT + 1,
            ..valid
        },
        LegacyReceiptRow {
            updated: SAFE_INT + 1,
            ..valid
        },
    ] {
        assert_eq!(
            inspect_selected_v4_receipt(&[malformed], FIRST),
            Err(HistoricalFormatError::InvalidRow)
        );
    }
}

#[test]
fn all_rows_must_be_valid_and_both_v4_uniqueness_keys_hold_before_return() {
    let first = row();
    let acceptable = LegacyReceiptRow {
        id: SECOND,
        owner: OTHER_OWNER,
        ..first
    };
    assert!(
        inspect_selected_v4_receipt(&[first, acceptable], FIRST)
            .unwrap()
            .is_some()
    );
    let same_key = LegacyReceiptRow {
        id: SECOND,
        ..first
    };
    assert_eq!(
        inspect_selected_v4_receipt(&[first, same_key], FIRST),
        Err(HistoricalFormatError::DuplicateRow)
    );
    let same_id = LegacyReceiptRow {
        owner: OTHER_OWNER,
        ..first
    };
    assert_eq!(
        inspect_selected_v4_receipt(&[first, same_id], FIRST),
        Err(HistoricalFormatError::DuplicateRow)
    );
    let invalid_later = LegacyReceiptRow {
        state: "unknown-second-row",
        ..acceptable
    };
    assert_eq!(
        inspect_selected_v4_receipt(&[first, invalid_later], FIRST),
        Err(HistoricalFormatError::InvalidRow)
    );
    assert_eq!(
        inspect_selected_v4_receipt(&[first, invalid_later], ABSENT),
        Err(HistoricalFormatError::InvalidRow)
    );
}

#[test]
fn coherent_collection_cap_is_1024_and_rejected_before_any_row_use() {
    let generated: Vec<_> = (0..1024)
        .map(|n| {
            (
                format!("00000000-0000-0000-0000-{n:012x}"),
                format!("{n:064x}"),
            )
        })
        .collect();
    let mut rows: Vec<_> = generated
        .iter()
        .map(|(id, req)| LegacyReceiptRow {
            id,
            req,
            state: "cancelled",
            ..row()
        })
        .collect();
    let wanted = generated.last().unwrap().0.as_str();
    assert!(
        inspect_selected_v4_receipt(&rows, wanted)
            .unwrap()
            .is_some()
    );
    rows.push(row());
    assert_eq!(
        inspect_selected_v4_receipt(&rows, wanted),
        Err(HistoricalFormatError::TooManyRows)
    );
}

#[test]
fn diagnostics_never_print_row_context_or_the_selected_id() {
    let input = row();
    assert_eq!(format!("{input:?}"), "LegacyReceiptRow([redacted])");
    let found = inspect_selected_v4_receipt(&[input], FIRST)
        .unwrap()
        .unwrap();
    assert_eq!(format!("{found:?}"), "HistoricalReceipt([redacted])");
    assert_eq!(inspect_selected_v4_receipt(&[input], ABSENT), Ok(None));
    let bad_selector = "invalid-selector-synthetic";
    let error = inspect_selected_v4_receipt(&[input], bad_selector).unwrap_err();
    assert_eq!(error, HistoricalFormatError::InvalidSelector);
    assert_eq!(
        format!("{error:?} / {error}"),
        "InvalidSelector / invalid historical receipt selector"
    );
}
