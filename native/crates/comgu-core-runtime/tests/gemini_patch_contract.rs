//! The dormant v4 file-edit planner only. No production registration, no
//! writes and no simulated successful workspace operation.
#[path = "../src/gemini_patch.rs"]
mod gemini_patch;

use comgu_gemini_gateway::crypto::digest_hex;
use gemini_patch::{EditGrant, MAX_FILE_BYTES, PatchArgs, PatchError, PatchPlan, RollbackEvidence};
use serde_json::{Value, json};

fn grant() -> EditGrant {
    EditGrant {
        host_read: true,
        host_edit: true,
        folder_edit: true,
        read_only: false,
    }
}
fn input(before: &[u8], old: &str, new: &str) -> Value {
    json!({"path":"src/readme.txt", "expected_sha256":digest_hex(before), "patch":{"old_text":old,"new_text":new}})
}
fn plan(before: &[u8], old: &str, new: &str) -> Result<PatchPlan, PatchError> {
    PatchPlan::prepare(
        &PatchArgs::parse(&input(before, old, new))?,
        grant(),
        before,
    )
}

#[test]
fn relative_path_digest_and_nested_schema_are_strict() {
    let original = b"one";
    let args = input(original, "one", "two");
    assert_eq!(
        PatchArgs::parse(&args).ok().unwrap().relative_path(),
        "src/readme.txt"
    );
    for invalid in [
        "/root/out.txt",
        "../out.txt",
        "src/../../out.txt",
        "./out",
        "src//out",
        "src\\out",
        "C:/out.txt",
        "src/*.txt",
        " src/file",
        "src/file ",
        "src/\0file",
    ] {
        let mut bad = args.clone();
        bad["path"] = json!(invalid);
        assert_eq!(PatchArgs::parse(&bad).err(), Some(PatchError::UnsafeTarget));
    }
    for digest in [
        "x",
        "01",
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
    ] {
        let mut bad = args.clone();
        bad["expected_sha256"] = json!(digest);
        assert_eq!(
            PatchArgs::parse(&bad).err(),
            Some(PatchError::InvalidArguments)
        );
    }
    let mut extra = args.clone();
    extra["workspace"] = json!("not selected by parser");
    assert_eq!(
        PatchArgs::parse(&extra).err(),
        Some(PatchError::InvalidArguments)
    );
    extra = args.clone();
    extra["patch"]["extra"] = json!(true);
    assert_eq!(
        PatchArgs::parse(&extra).err(),
        Some(PatchError::InvalidArguments)
    );
    let mut uppercase = args;
    uppercase["expected_sha256"] = json!(digest_hex(original).to_uppercase());
    assert!(
        PatchPlan::prepare(
            &PatchArgs::parse(&uppercase).ok().unwrap(),
            grant(),
            original
        )
        .is_ok()
    );
}

#[test]
fn entire_permission_intersection_and_compare_digest_are_required() {
    let before = b"one";
    let args = PatchArgs::parse(&input(before, "one", "two")).ok().unwrap();
    for denied in [
        EditGrant {
            host_read: false,
            ..grant()
        },
        EditGrant {
            host_edit: false,
            ..grant()
        },
        EditGrant {
            folder_edit: false,
            ..grant()
        },
        EditGrant {
            read_only: true,
            ..grant()
        },
    ] {
        assert_eq!(
            PatchPlan::prepare(&args, denied, before).err(),
            Some(PatchError::Disabled)
        );
    }
    assert_eq!(
        PatchPlan::prepare(&args, grant(), b"some editor's save").err(),
        Some(PatchError::Conflict)
    );
    assert!(
        PatchError::Conflict
            .message()
            .starts_with("PATCH_CONFLICT:")
    );
}

#[test]
fn raw_bom_and_untouched_line_endings_are_preserved() {
    let original = b"\xef\xbb\xbfstart\r\none\r\ntwo\r\nuntouched\n";
    let candidate = plan(original, "one\ntwo", "THAI\nthree").ok().unwrap();
    assert_eq!(candidate.original_bytes(), original);
    assert_eq!(
        candidate.replacement_bytes(),
        b"\xef\xbb\xbfstart\r\nTHAI\r\nthree\r\nuntouched\n"
    );
    assert!(
        candidate
            .candidate_result_after_byte_verification(original)
            .is_none()
    );
    let receipt = candidate
        .candidate_result_after_byte_verification(candidate.replacement_bytes())
        .unwrap();
    assert_eq!(
        receipt,
        json!({"status":"updated","path":"src/readme.txt","sha256":digest_hex(candidate.replacement_bytes())})
    );
    let candidate = plan(b"a\rb\rc\r", "b\nc", "new\r\nline").ok().unwrap();
    assert_eq!(candidate.replacement_bytes(), b"a\rnew\rline\r");
    let candidate = plan(b"one\ntwo\n", "two\n", "").ok().unwrap();
    assert_eq!(candidate.replacement_bytes(), b"one\n");
}

#[test]
fn matching_is_literal_and_unique_even_when_matches_overlap() {
    for (before, old) in [
        (b"aaaa".as_slice(), "aaa"),
        ("กกก".as_bytes(), "กก"),
        (b"one one".as_slice(), "one"),
        (b"case".as_slice(), "CASE"),
        (b"abc".as_slice(), "absent"),
    ] {
        assert_eq!(plan(before, old, "new").err(), Some(PatchError::Mismatch));
    }
    assert_eq!(
        plan(b"one", "one", "one").err(),
        Some(PatchError::NoChangeOrTooLarge)
    );
    assert_eq!(
        plan(b"needle", "", "remove").err(),
        Some(PatchError::InvalidArguments)
    );
}

#[test]
fn raw_and_snippet_budgets_invalid_encoding_and_control_bytes_refused() {
    assert_eq!(
        plan(b"hello", "hello", &"ข".repeat(11_000)).err(),
        Some(PatchError::InvalidSnippets)
    );
    assert_eq!(
        plan(b"one", "one", "\u{0000}").err(),
        Some(PatchError::InvalidSnippets)
    );
    assert_eq!(
        plan(b"one\0", "one", "two").err(),
        Some(PatchError::UnsafeTarget)
    );
    assert_eq!(
        plan(b"\xff\xfeo\0n\0e\0", "one", "two").err(),
        Some(PatchError::UnsafeTarget)
    );
    assert_eq!(
        plan(&vec![b'x'; MAX_FILE_BYTES + 1], "x", "y").err(),
        Some(PatchError::UnsafeTarget)
    );
    let mut max = b"a".to_vec();
    max.resize(MAX_FILE_BYTES, b'x');
    assert_eq!(
        plan(&max, "a", "ab").err(),
        Some(PatchError::NoChangeOrTooLarge)
    );
    let candidate = plan(&max, "a", "b").ok().unwrap();
    assert_eq!(candidate.replacement_bytes().len(), MAX_FILE_BYTES);
}

#[test]
fn failed_write_classification_does_not_authorize_blind_rollback() {
    let patch = plan(b"HEADoldtail", "old", "NEW").ok().unwrap();
    assert_eq!(
        patch.classify_failed_write(b"HEADoldtail"),
        RollbackEvidence::Original
    );
    assert_eq!(
        patch.classify_failed_write(b"HEADNldtail"),
        RollbackEvidence::PlausiblyOurWrite
    );
    assert_eq!(
        patch.classify_failed_write(b"HEADNEWtail"),
        RollbackEvidence::PlausiblyOurWrite
    );
    assert_eq!(
        patch.classify_failed_write(b"HEADeditor-save"),
        RollbackEvidence::Divergent
    );
    assert_eq!(
        patch.classify_failed_write(b"HEADNldtaiX"),
        RollbackEvidence::Divergent
    );
    assert!(
        patch
            .candidate_result_after_byte_verification(b"HEADNldtail")
            .is_none()
    );
    let grows = plan(b"x", "x", "longer").ok().unwrap();
    assert_eq!(
        grows.classify_failed_write(b"long"),
        RollbackEvidence::PlausiblyOurWrite
    );
    let shrinks = plan(b"longer", "longer", "x").ok().unwrap();
    assert_eq!(
        shrinks.classify_failed_write(b"xonger"),
        RollbackEvidence::PlausiblyOurWrite
    );
    assert_eq!(
        shrinks.classify_failed_write(b"x"),
        RollbackEvidence::PlausiblyOurWrite
    );
}
