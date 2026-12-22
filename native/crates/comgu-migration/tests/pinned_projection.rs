use comgu_legacy_dry_run_candidate::{
    Assessment, ExistingProfile, GeminiStoredMode, InertEvidence, LegacyInput, LocalePreference,
    MAX_CONFIG_BYTES, MAX_CONFIG_DEPTH, PairingEvidence, PresentationLocale,
    PresentationPreferences, PresentationTheme, RecoveryReason, RouteEvidence, StoredIdRelation,
    StoredIdShape, StoredProvider, ThemePreference, assess,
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

#[test]
fn openai_core_and_optional_desktop_are_independent_inert_preferences() {
    let mut v = example();
    let core = format!("tunnel_{}", "a".repeat(32));
    let desktop = format!("tunnel_{}", "b".repeat(32));
    v["tunnel"] = json!({
        "kind": "openai", "tunnelId": &core, "desktopTunnelId": &desktop, "binaryPath": ""
    });
    let Assessment::Projection(p) = project(v.clone()) else {
        panic!("synthetic preferences must fit v4 config shape")
    };
    assert_eq!(p.stored_transport.provider, StoredProvider::OpenAi);
    assert_eq!(p.stored_transport.core_id, StoredIdShape::PatternMatches);
    assert_eq!(p.stored_transport.desktop_id, StoredIdShape::PatternMatches);
    assert_eq!(p.stored_transport.id_relation, StoredIdRelation::Distinct);
    assert_eq!(p.stored_transport.linux_desktop_on_core, None);
    assert_eq!(p.inert, INERT);

    v["tunnel"]["linuxDesktopOnCore"] = json!(false);
    let Assessment::Projection(p) = project(v.clone()) else {
        panic!("explicit preference is a valid v4 setting")
    };
    assert_eq!(p.stored_transport.linux_desktop_on_core, Some(false));
    v["tunnel"]["linuxDesktopOnCore"] = json!(true);
    v["tunnel"]["desktopTunnelId"] = json!(core);
    let Assessment::Projection(p) = project(v) else {
        panic!("duplicate preferences are evidence, not a runtime selection")
    };
    assert_eq!(p.stored_transport.linux_desktop_on_core, Some(true));
    assert_eq!(p.stored_transport.id_relation, StoredIdRelation::Same);
    assert_eq!(p.inert, INERT);
}

#[test]
fn missing_and_unusable_tunnel_ids_do_not_become_destinations() {
    let mut v = example();
    v["tunnel"] = json!({ "kind": "openai", "tunnelId": "", "binaryPath": "" });
    let Assessment::Projection(p) = project(v.clone()) else {
        panic!("optional Desktop ID remains backward-compatible")
    };
    assert_eq!(p.stored_transport.core_id, StoredIdShape::Missing);
    assert_eq!(p.stored_transport.desktop_id, StoredIdShape::Missing);
    assert_eq!(
        p.stored_transport.id_relation,
        StoredIdRelation::NotComparable
    );

    let valid = format!("tunnel_{}", "f".repeat(32));
    for unusable in [
        format!("{valid}\n"),
        format!(" {valid}"),
        valid.to_uppercase(),
        format!("{valid}f"),
        format!("tunnel_{}", "g".repeat(32)),
        format!("tunnel_{}", "f".repeat(31)),
    ] {
        v["tunnel"]["tunnelId"] = json!(valid);
        v["tunnel"]["desktopTunnelId"] = json!(unusable);
        let Assessment::Projection(p) = project(v.clone()) else {
            panic!("shape mismatch is a diagnostic, not a newly rejected config")
        };
        assert_eq!(p.stored_transport.core_id, StoredIdShape::PatternMatches);
        assert_eq!(p.stored_transport.desktop_id, StoredIdShape::OtherText);
        assert_eq!(
            p.stored_transport.id_relation,
            StoredIdRelation::NotComparable
        );
    }
    v["tunnel"]["desktopTunnelId"] = json!(null);
    assert_eq!(project(v), recovery(RecoveryReason::UnsupportedShape));
}

#[test]
fn cloudflared_and_manual_keep_stored_openai_preferences_dormant_without_leaking_bytes() {
    let core = format!("tunnel_{}", "1".repeat(32));
    let desktop = format!("tunnel_{}", "2".repeat(32));
    for (kind, expected) in [
        ("cloudflared", StoredProvider::Cloudflared),
        ("manual", StoredProvider::Manual),
    ] {
        let mut v = example();
        v["tunnel"] = json!({
            "kind": kind, "tunnelId": &core, "desktopTunnelId": &desktop,
            "binaryPath": "/synthetic/private/tool", "linuxDesktopOnCore": true
        });
        v["unknown"] = json!("https://synthetic.invalid/comgu");
        let result = project(v);
        let rendered = format!("{result:?}");
        for private in [
            core.as_str(),
            desktop.as_str(),
            "/synthetic/private/tool",
            "https://synthetic.invalid/comgu",
        ] {
            assert!(!rendered.contains(private));
        }
        let Assessment::Projection(p) = result else {
            panic!("dormant OpenAI settings do not enable another transport")
        };
        assert_eq!(p.stored_transport.provider, expected);
        assert_eq!(p.stored_transport.linux_desktop_on_core, Some(true));
        assert_eq!(p.stored_transport.id_relation, StoredIdRelation::Distinct);
        assert_eq!(p.inert, INERT);
    }
}

fn with_ui_json(ui: &str) -> Vec<u8> {
    let mut config = example();
    config.as_object_mut().unwrap().remove("ui");
    with_raw_key_duplicate(
        &serde_json::to_string(&config).unwrap(),
        &format!(r#""ui":{ui}"#),
    )
}

fn presentation(ui: &str) -> PresentationPreferences {
    let Assessment::Projection(p) = check(&with_ui_json(ui)) else {
        panic!("expected accepted presentation")
    };
    p.presentation
}

#[test]
fn presentation_defaults_do_not_infer_tray_or_auto_connect() {
    assert_eq!(
        presentation(r#"{"minimizeToTray":false,"autoConnect":true}"#),
        PresentationPreferences {
            minimize_to_tray: false,
            theme: ThemePreference::DefaultDark,
            locale: LocalePreference::DefaultEn,
        }
    );
}

#[test]
fn accepted_presentation_keeps_saved_theme_locale_and_tray() {
    for (theme, theme_value) in [
        ("light", PresentationTheme::Light),
        ("dark", PresentationTheme::Dark),
    ] {
        for (locale, locale_value) in [
            ("en", PresentationLocale::En),
            ("th", PresentationLocale::Th),
        ] {
            let base = r#""minimizeToTray":true,"autoConnect":false"#;
            let input = format!(r#"{{{base},"theme":"{theme}","locale":"{locale}"}}"#);
            assert_eq!(
                presentation(&input),
                PresentationPreferences {
                    minimize_to_tray: true,
                    theme: ThemePreference::Stored(theme_value),
                    locale: LocalePreference::Stored(locale_value),
                }
            );
        }
    }
}

#[test]
fn old_v5_tagged_theme_stays_accepted_but_is_not_a_stored_choice() {
    let base = r#""minimizeToTray":true,"autoConnect":false,"locale":"th""#;
    for theme in [r#"{"light":null}"#, r#"{"dark":null}"#] {
        let value = presentation(&format!(r#"{{{base},"theme":{theme}}}"#));
        assert_eq!(value.theme, ThemePreference::InvalidUnverified);
        assert!(value.minimize_to_tray);
        assert_eq!(
            value.locale,
            LocalePreference::Stored(PresentationLocale::Th)
        );
    }
    let escaped = format!(r#"{{{base},"theme":"\u006cight"}}"#);
    assert_eq!(
        presentation(&escaped).theme,
        ThemePreference::Stored(PresentationTheme::Light)
    );
}

#[test]
fn malformed_locale_falls_back_without_disturbing_accepted_settings() {
    for locale in [
        r#""EN""#,
        "null",
        "false",
        "1e400",
        "[]",
        r#"{"anything":[1e400]}"#,
    ] {
        let input = format!(
            r#"{{"minimizeToTray":true,"autoConnect":false,"theme":"light","locale":{locale}}}"#
        );
        let Assessment::Projection(p) = check(&with_ui_json(&input)) else {
            panic!("a malformed locale must not refuse otherwise accepted config")
        };
        assert_eq!(p.presentation.locale, LocalePreference::InvalidFallbackEn);
        assert!(p.presentation.minimize_to_tray);
        assert_eq!(
            p.presentation.theme,
            ThemePreference::Stored(PresentationTheme::Light)
        );
        assert!(p.read_only);
        assert!(!p.read_only_capped_capabilities.edit);
    }
}

#[test]
fn formerly_ignored_duplicate_locale_uses_last_json_value() {
    let valid_last = format!(
        r#"{{{},"locale":1e400,"l\u006fcale":"\u0074\u0068"}}"#,
        r#""minimizeToTray":true,"autoConnect":false"#
    );
    let invalid_last = r#"{"minimizeToTray":true,"autoConnect":false,"locale":"th","locale":[]}"#;
    assert_eq!(
        presentation(&valid_last).locale,
        LocalePreference::Stored(PresentationLocale::Th)
    );
    assert_eq!(
        presentation(invalid_last).locale,
        LocalePreference::InvalidFallbackEn
    );
}

#[test]
fn original_ui_field_errors_and_duplicates_still_refuse_the_config() {
    for ui in [
        r#"{"minimizeToTray":null,"autoConnect":false}"#,
        r#"{"minimizeToTray":true}"#,
        r#"{"minimizeToTray":true,"autoConnect":null}"#,
        r#"{"minimizeToTray":true,"autoConnect":false,"theme":"system"}"#,
        r#"{"minimizeToTray":true,"autoConnect":false,"theme":null}"#,
        r#"{"minimizeToTray":true,"autoConnect":false,"privacyScreenshots":null}"#,
        r#"{"minimizeToTray":true,"minimizeToTray":true,"autoConnect":false}"#,
        r#"{"minimizeToTray":true,"autoConnect":false,"autoConnect":false}"#,
        r#"{"minimizeToTray":true,"autoConnect":false,"theme":"light","th\u0065me":"dark"}"#,
        r#"{"minimizeToTray":true,"autoConnect":false,"privacyScreenshots":false,"privacyScreenshots":true}"#,
        r#"[true,false,"dark","en"]"#,
    ] {
        assert_eq!(
            check(&with_ui_json(ui)),
            recovery(RecoveryReason::UnsupportedShape)
        );
    }
}
