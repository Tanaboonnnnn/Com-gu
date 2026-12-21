use comgu_legacy_dry_run_candidate::{
    Assessment, ExistingProfile, GeminiStoredMode, InertEvidence, LegacyInput, MAX_CONFIG_BYTES,
    MAX_CONFIG_DEPTH, PairingEvidence, RecoveryReason, RouteEvidence, assess,
};
use serde_json::{Value, json};

fn example() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/reference/migration/fixtures/v4-settings.json"
    ))
    .unwrap()
}

const INERT: InertEvidence = InertEvidence {
    tailscale: RouteEvidence::SavedOnly,
    zrok: RouteEvidence::PreviouslyActiveUnverified,
    gemini_pairing: PairingEvidence::ArtifactObservedUnverified,
};
fn check(bytes: &[u8]) -> Assessment {
    assess(LegacyInput::Existing(ExistingProfile {
        config_json: Some(bytes),
        inert: INERT,
    }))
}
fn project(value: Value) -> Assessment {
    check(&serde_json::to_vec(&value).unwrap())
}
fn recovery(reason: RecoveryReason) -> Assessment {
    Assessment::ExistingProfileNeedsRecovery {
        reason,
        inert: INERT,
    }
}
fn with_raw_key_duplicate(original: &str, fragment: &str) -> Vec<u8> {
    [
        original.trim_end().strip_suffix('}').unwrap(),
        ",",
        fragment,
        "}",
    ]
    .concat()
    .into_bytes()
}

#[test]
fn valid_fixture_keeps_independent_modes_and_read_only_caps() {
    let Assessment::Projection(p) = project(example()) else {
        panic!()
    };
    assert_eq!(p.inert, INERT);
    assert!(p.roots[0].core_enabled_preference);
    assert_eq!(p.roots[0].gemini_stored, GeminiStoredMode::Off);
    assert!(!p.roots[1].core_enabled_preference);
    assert_eq!(p.roots[1].gemini_stored, GeminiStoredMode::Read);
    assert_eq!(p.roots[2].gemini_stored, GeminiStoredMode::Edit);
    assert!(!p.roots[3].core_enabled_preference);
    assert_eq!(p.roots[3].gemini_stored, GeminiStoredMode::Off);
    assert!(p.read_only);
    assert!(p.stored_capabilities.edit);
    assert!(!p.read_only_capped_capabilities.edit);
    assert!(p.read_only_capped_capabilities.read);
}

#[test]
fn writable_ceiling_does_not_fabricate_denied_capability() {
    let mut v = example();
    v["readOnly"] = json!(false);
    let Assessment::Projection(p) = project(v) else {
        panic!()
    };
    assert!(p.read_only_capped_capabilities.edit);
    assert!(!p.read_only_capped_capabilities.control);
    assert_eq!(p.read_only_capped_capabilities, p.stored_capabilities);
}

#[test]
fn old_omissions_are_not_new_gemini_grants_or_new_write_defaults() {
    let mut v = example();
    v["roots"] = json!([
        {"name":"selected","path":"/synthetic/selected"},
        {"name":"disabled","path":"/synthetic/disabled","enabled":false}
    ]);
    v["capabilities"] = json!({});
    v.as_object_mut().unwrap().remove("tokenDefaultsVersion");
    let Assessment::Projection(p) = project(v) else {
        panic!()
    };
    assert!(p.roots[0].core_enabled_preference);
    assert_eq!(
        p.roots[0].gemini_stored,
        GeminiStoredMode::LegacySelectionNeedsVerification
    );
    assert!(!p.roots[1].core_enabled_preference);
    assert_eq!(p.roots[1].gemini_stored, GeminiStoredMode::Off);
    assert!(p.read_only_capped_capabilities.read);
    assert!(!p.stored_capabilities.command);
    assert!(!p.stored_capabilities.delete_file);
}

#[test]
fn old_powershell_alias_matches_v4_but_read_only_caps_it() {
    let mut v = example();
    v["capabilities"] = json!({"powershell":true, "deleteFolder":true, "command":false});
    let Assessment::Projection(p) = project(v) else {
        panic!()
    };
    assert!(p.stored_capabilities.command);
    assert!(!p.read_only_capped_capabilities.command);
    assert!(!p.stored_capabilities.delete_file);
}

#[test]
fn existing_missing_config_is_not_clean_candidate() {
    assert_eq!(
        assess(LegacyInput::NoEvidenceOfPriorProfile),
        Assessment::NoLegacyEvidence
    );
    assert_eq!(
        assess(LegacyInput::Existing(ExistingProfile {
            config_json: None,
            inert: INERT
        })),
        recovery(RecoveryReason::MissingExistingConfig)
    );
    assert_eq!(check(b""), recovery(RecoveryReason::MalformedJson));
}

#[test]
fn malformed_utf8_trailing_bytes_and_bom_recover() {
    for b in [b"{".as_slice(), b"{}{}", &[0xff], b"\xef\xbb\xbf{}"] {
        assert_eq!(check(b), recovery(RecoveryReason::MalformedJson));
    }
}

#[test]
fn invalid_shape_never_inherits_fresh_defaults() {
    for v in [json!([]), json!({"roots":[]}), json!(null)] {
        assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
    }
    let mut v = example();
    for bad in [json!("false"), json!(null), json!(0)] {
        v["roots"][1]["enabled"] = bad;
        assert_eq!(
            project(v.clone()),
            recovery(RecoveryReason::UnsupportedShape)
        );
    }
    v = example();
    v["roots"][1]["gemini"] = json!("full");
    assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
    v = example();
    v["capabilities"] = json!([true, true, true, true]);
    assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
}

#[test]
fn duplicate_known_fields_fail_closed_at_both_levels() {
    let config = include_str!("../../../tests/reference/migration/fixtures/v4-settings.json");
    assert_eq!(
        check(&with_raw_key_duplicate(config, r#""readOnly":false"#)),
        recovery(RecoveryReason::UnsupportedShape)
    );
    let escaped = config.replace(
        r#""enabled":false,"gemini":"read""#,
        r#""enabled":false,"\u0065nabled":true,"gemini":"read""#,
    );
    assert_ne!(escaped, config);
    assert_eq!(
        check(escaped.as_bytes()),
        recovery(RecoveryReason::UnsupportedShape)
    );
}

#[test]
fn ambiguous_roots_need_review_not_auto_rename() {
    let mut v = example();
    v["roots"][1]["name"] = json!("core-only");
    assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
    let mut v = example();
    v["roots"][1]["name"] = json!("skills");
    assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
    let mut v = example();
    v["roots"][1]["geminiGrantId"] = json!("not-a-uuid");
    assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
}

#[test]
fn unsupported_future_defaults_revision_does_not_enable_settings() {
    let mut v = example();
    v["tokenDefaultsVersion"] = json!(2);
    assert_eq!(
        project(v),
        recovery(RecoveryReason::UnsupportedDefaultsRevision)
    );
}

#[test]
fn bytes_and_depth_have_fixed_limits() {
    let mut at_limit = serde_json::to_vec(&example()).unwrap();
    at_limit.resize(MAX_CONFIG_BYTES, b' ');
    assert!(matches!(check(&at_limit), Assessment::Projection(_)));
    at_limit.push(b' ');
    assert_eq!(check(&at_limit), recovery(RecoveryReason::InputTooLarge));
    let deep = "[".repeat(MAX_CONFIG_DEPTH) + "0" + &"]".repeat(MAX_CONFIG_DEPTH);
    let inserted = with_raw_key_duplicate(
        include_str!("../../../tests/reference/migration/fixtures/v4-settings.json"),
        &format!("\"future\":{deep}"),
    );
    assert_eq!(check(&inserted), recovery(RecoveryReason::InputTooDeep));
    let mut v = example();
    v["future"] = json!(format!("{} \\ \"", deep));
    assert!(matches!(project(v), Assessment::Projection(_)));
}

#[test]
fn inert_evidence_is_still_inert_on_both_readable_and_corrupt_settings() {
    for zrok in [
        RouteEvidence::NoMarker,
        RouteEvidence::ExplicitlyStopped,
        RouteEvidence::Unreadable,
    ] {
        let inert = InertEvidence { zrok, ..INERT };
        let Assessment::Projection(p) = assess(LegacyInput::Existing(ExistingProfile {
            config_json: Some(include_bytes!(
                "../../../tests/reference/migration/fixtures/v4-settings.json"
            )),
            inert,
        })) else {
            panic!()
        };
        assert_eq!(p.inert, inert);
        assert_eq!(
            assess(LegacyInput::Existing(ExistingProfile {
                config_json: Some(b"{"),
                inert
            })),
            Assessment::ExistingProfileNeedsRecovery {
                reason: RecoveryReason::MalformedJson,
                inert
            }
        );
    }
}

#[test]
fn projected_debug_does_not_echo_source_values() {
    let mut v = example();
    v["unknown"] = json!("NEVER_ECHO_UNKNOWN_4211");
    let result = format!("{:?}", project(v));
    for private in [
        "/synthetic",
        "synthetic-core-id",
        "core-only",
        "NEVER_ECHO_UNKNOWN_4211",
    ] {
        assert!(!result.contains(private));
    }
}

#[test]
fn read_only_clamps_every_write_bit_but_leaves_read_bits() {
    let mut v = example();
    v["capabilities"] = json!({
        "browse":true,"search":true,"read":true,"metadata":true,"create":true,
        "edit":true,"move":true,"deleteFile":true,"command":true,"screen":true,
        "control":true,"clipboardRead":true,"clipboardWrite":true
    });
    let Assessment::Projection(p) = project(v) else {
        panic!()
    };
    let cap = p.read_only_capped_capabilities;
    assert_eq!(
        [
            cap.create,
            cap.edit,
            cap.move_,
            cap.delete_file,
            cap.command,
            cap.control,
            cap.clipboard_write
        ],
        [false; 7]
    );
    assert_eq!(
        [
            cap.browse,
            cap.search,
            cap.read,
            cap.metadata,
            cap.screen,
            cap.clipboard_read
        ],
        [true; 6]
    );
    assert!(p.stored_capabilities.move_);
}

#[test]
fn limits_root_objects_before_allocating_the_rest() {
    let mut v = example();
    let mut roots: Vec<_> = (0..32)
        .map(|i| json!({"name":format!("fixture-{i}"),"path":"/synthetic/not-used"}))
        .collect();
    v["roots"] = json!(roots);
    let Assessment::Projection(p) = project(v.clone()) else {
        panic!()
    };
    assert_eq!(p.roots.len(), 32);
    assert_eq!(p.roots[31].input_index, 31);
    roots.push(json!({"name":"fixture-32","path":"/synthetic/not-used"}));
    v["roots"] = json!(roots);
    assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
}

#[test]
fn unknown_fields_remain_inert_but_bad_json_still_rejected() {
    let bytes = with_raw_key_duplicate(
        include_str!("../../../tests/reference/migration/fixtures/v4-settings.json"),
        r#""unknown":"bad\qescape""#,
    );
    assert_eq!(check(&bytes), recovery(RecoveryReason::MalformedJson));
    let mut v = example();
    v["goal"] = json!({"enabled":true});
    v["sessions"] = json!({"record":true});
    v["ui"]["autoConnect"] = json!(true);
    let Assessment::Projection(p) = project(v) else {
        panic!()
    };
    assert_eq!(p.inert, INERT);
}
