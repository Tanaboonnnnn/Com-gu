use comgu_mcp_discovery_cache::{
    DesktopPlacement, EffectiveCapabilities as Caps, ExposureCache, ExposureSnapshot, Prerequisite,
    Surface, Tool,
};

fn names(snapshot: ExposureSnapshot) -> Vec<&'static str> {
    snapshot.tools().map(Tool::name).collect()
}

const READ_EP: Caps = Caps {
    browse: true,
    search: true,
    read: true,
    metadata: true,
    create: false,
    edit: false,
    move_file: false,
    delete_file: false,
    command: false,
    screen: true,
    control: false,
    clipboard_read: false,
    clipboard_write: false,
};

#[test]
fn projects_13_selected_rows_of_the_exact_v4_authority_capture() {
    let mut evidence = std::collections::BTreeMap::new();
    let mut add_list = |label, snap| {
        assert!(
            evidence
                .insert(label, ("list", names(snap).join(",")))
                .is_none()
        );
    };
    let mut cache = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let core_before = cache.build_for_request(Surface::Core, READ_EP);
    let desktop_before = cache.build_for_request(Surface::Desktop, READ_EP);
    add_list("coreDiscovery", core_before);
    add_list("desktopDiscovery", desktop_before);

    let without_core = Caps {
        screen: true,
        ..Caps::default()
    };
    let core_cached = cache.build_for_request(Surface::Core, without_core);
    let desktop_unaffected = cache.build_for_request(Surface::Desktop, without_core);
    add_list("cachedCoreDiscovery", core_cached);

    let off = Caps::default();
    let desktop_cached = cache.build_for_request(Surface::Desktop, off);
    add_list("cachedDesktopDiscovery", desktop_cached);
    let mut fresh = ExposureCache::new(DesktopPlacement::SeparateSurface);
    add_list(
        "freshCoreDiscovery",
        fresh.build_for_request(Surface::Core, off),
    );
    add_list(
        "freshDesktopDiscovery",
        fresh.build_for_request(Surface::Desktop, off),
    );

    for (label, snapshot, tool, live) in [
        ("coreRead", core_before, Tool::Read, READ_EP),
        ("desktopObserve", desktop_before, Tool::Observe, READ_EP),
        ("desktopRead", desktop_before, Tool::Read, READ_EP),
        ("coreObserve", core_before, Tool::Observe, READ_EP),
        ("cachedCoreRead", core_cached, Tool::Read, without_core),
        (
            "desktopUnaffectedByCoreRevocation",
            desktop_unaffected,
            Tool::Observe,
            without_core,
        ),
        ("cachedDesktopObserve", desktop_cached, Tool::Observe, off),
    ] {
        let classification = snapshot.assess_live(tool, live);
        assert!(
            evidence
                .insert(label, ("prerequisite", format!("{classification:?}")))
                .is_none()
        );
    }
    for line in include_str!("../fixtures/authority-projection.tsv").lines() {
        let mut parts = line.split('\t');
        let label = parts.next().unwrap();
        let kind = parts.next().unwrap();
        let value = parts.next().unwrap();
        assert_eq!(parts.next(), None);
        let (actual_kind, actual) = evidence
            .remove(label)
            .unwrap_or_else(|| panic!("unknown observation {label}"));
        assert_eq!(actual_kind, kind, "{label}");
        assert_eq!(actual, value, "{label}");
    }
    assert!(evidence.is_empty());
}

#[test]
fn core_find_latches_on_first_build_not_first_list() {
    let mut c = ExposureCache::new(DesktopPlacement::SeparateSurface);
    // Simulate initialize or other first factory construction; nobody listed.
    let _first = c.build_for_request(
        Surface::Core,
        Caps {
            command: true,
            search: true,
            ..Caps::default()
        },
    );
    let later = c.build_for_request(
        Surface::Core,
        Caps {
            search: true,
            ..Caps::default()
        },
    );
    assert_eq!(names(later), ["exec_command", "write_stdin"]);
    assert_eq!(
        later.assess_live(
            Tool::Find,
            Caps {
                search: true,
                ..Caps::default()
            }
        ),
        Prerequisite::NotRegistered
    );
    assert_eq!(
        later.assess_live(Tool::ExecCommand, Caps::default()),
        Prerequisite::DisabledByLiveCapability
    );
}

#[test]
fn first_core_build_with_search_and_no_command_retains_find_on_exec_enable() {
    let mut c = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let first = c.build_for_request(Surface::Core, READ_EP);
    assert_eq!(names(first), ["read", "view_image", "find"]);
    let live = Caps {
        command: true,
        create: true,
        ..READ_EP
    };
    let changed = c.build_for_request(Surface::Core, live);
    assert_eq!(
        names(changed),
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    assert_eq!(
        changed.assess_live(Tool::Find, live),
        Prerequisite::NeedsDispatchAuthorization
    );
    let fresh = ExposureCache::new(DesktopPlacement::SeparateSurface)
        .build_for_request(Surface::Core, live);
    assert_eq!(
        names(fresh),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
}

#[test]
fn desktop_never_freezes_or_widens_core_history() {
    let mut c = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let initial = c.build_for_request(Surface::Desktop, READ_EP);
    assert_eq!(names(initial), ["observe"]);
    let core_caps = Caps {
        command: true,
        ..READ_EP
    };
    let core = c.build_for_request(Surface::Core, core_caps);
    assert_eq!(
        names(core),
        ["read", "view_image", "exec_command", "write_stdin"]
    );
    let mut reversed = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let _core = reversed.build_for_request(Surface::Core, READ_EP);
    let desktop = reversed.build_for_request(Surface::Desktop, Caps::default());
    assert!(names(desktop).is_empty());
}

#[test]
fn initially_disabled_search_stays_unregistered_until_new_listener() {
    let mut c = ExposureCache::new(DesktopPlacement::Disabled);
    let _ = c.build_for_request(
        Surface::Core,
        Caps {
            read: true,
            ..Caps::default()
        },
    );
    let later = c.build_for_request(
        Surface::Core,
        Caps {
            search: true,
            ..Caps::default()
        },
    );
    assert_eq!(names(later), ["read", "view_image"]);
    assert_eq!(
        later.assess_live(Tool::Read, Caps::default()),
        Prerequisite::DisabledByLiveCapability
    );
    let fresh = ExposureCache::new(DesktopPlacement::Disabled).build_for_request(
        Surface::Core,
        Caps {
            search: true,
            ..Caps::default()
        },
    );
    assert_eq!(names(fresh), ["find"]);
}

#[test]
fn normalized_permissions_are_only_coarse_requirements() {
    let mut c = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let metadata = Caps {
        metadata: true,
        ..Caps::default()
    };
    let read_meta = c.build_for_request(Surface::Core, metadata);
    assert_eq!(names(read_meta), ["read"]);
    assert_eq!(
        read_meta.assess_live(Tool::Read, metadata),
        Prerequisite::NeedsDispatchAuthorization
    );
    assert_eq!(
        read_meta.assess_live(Tool::ViewImage, metadata),
        Prerequisite::NotRegistered
    );
    let write_one = Caps {
        move_file: true,
        ..Caps::default()
    };
    let more = c.build_for_request(Surface::Core, write_one);
    assert_eq!(names(more), ["read", "apply_patch"]);
    assert_eq!(
        more.assess_live(Tool::ApplyPatch, write_one),
        Prerequisite::NeedsDispatchAuthorization
    );
    assert_eq!(
        more.assess_live(Tool::ApplyPatch, metadata),
        Prerequisite::DisabledByLiveCapability
    );
    let clipboard = Caps {
        clipboard_read: true,
        ..Caps::default()
    };
    let desktop = c.build_for_request(Surface::Desktop, clipboard);
    assert_eq!(names(desktop), ["computer"]);
    assert_eq!(
        desktop.assess_live(Tool::Computer, clipboard),
        Prerequisite::NeedsDispatchAuthorization
    );
    assert_eq!(
        desktop.assess_live(Tool::Computer, Caps::default()),
        Prerequisite::DisabledByLiveCapability
    );
}

#[test]
fn absent_driver_or_explicit_private_linux_shared_placement_do_not_duplicate_desktop() {
    let mut none = ExposureCache::new(DesktopPlacement::Disabled);
    assert!(names(none.build_for_request(Surface::Desktop, READ_EP)).is_empty());
    let mut share = ExposureCache::new(DesktopPlacement::ExplicitPrivateLinuxCore);
    let live = Caps {
        clipboard_write: true,
        ..READ_EP
    };
    let core = share.build_for_request(Surface::Core, live);
    assert_eq!(
        names(core),
        ["read", "view_image", "find", "observe", "computer"]
    );
    assert!(names(share.build_for_request(Surface::Desktop, live)).is_empty());
    assert_eq!(
        core.assess_live(Tool::Observe, Caps::default()),
        Prerequisite::DisabledByLiveCapability
    );
}

#[test]
fn no_tools_outside_exact_native_surface_inventory() {
    for removed in ["session", "agents", "browser", "goal", "files_patch_v1"] {
        assert_eq!(Tool::from_name(removed), None);
    }
    assert_eq!(Tool::from_name("Read"), None);
    assert_eq!(Tool::from_name("view_image"), Some(Tool::ViewImage));
}

#[test]
fn gemini_combined_surface_lists_core_and_desktop_tools_in_its_own_memory() {
    let mut cache = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let core = cache.build_for_request(Surface::Core, READ_EP);
    let desktop = cache.build_for_request(Surface::Desktop, READ_EP);
    let gemini = cache.build_for_request(Surface::Gemini, READ_EP);
    assert_eq!(names(core), ["read", "view_image", "find"]);
    assert_eq!(names(desktop), ["observe"]);
    assert_eq!(names(gemini), ["read", "view_image", "find", "observe"]);

    // The combined surface widens with its own capabilities and never widens
    // the ChatGPT Core or Desktop memories.
    let all = Caps {
        command: true,
        create: true,
        control: true,
        clipboard_read: true,
        clipboard_write: true,
        ..READ_EP
    };
    let gemini_wide = cache.build_for_request(Surface::Gemini, all);
    assert_eq!(
        names(gemini_wide),
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin",
            "observe",
            "computer"
        ]
    );
    assert_eq!(
        names(cache.build_for_request(Surface::Core, all)),
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    assert_eq!(
        names(cache.build_for_request(Surface::Desktop, all)),
        ["observe", "computer"]
    );

    // Revocation keeps the combined names listed and refuses live.
    let off = Caps::default();
    let cached = cache.build_for_request(Surface::Gemini, off);
    assert_eq!(names(cached), names(gemini_wide));
    assert_eq!(
        cached.assess_live(Tool::Observe, off),
        Prerequisite::DisabledByLiveCapability
    );
    assert_eq!(
        cached.assess_live(Tool::Computer, off),
        Prerequisite::DisabledByLiveCapability
    );
    assert_eq!(
        cached.assess_live(Tool::Read, off),
        Prerequisite::DisabledByLiveCapability
    );
}

#[test]
fn gemini_find_latch_is_independent_of_chatgpt_core() {
    let mut cache = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let search_only = Caps {
        search: true,
        ..Caps::default()
    };
    let gemini = cache.build_for_request(Surface::Gemini, search_only);
    assert_eq!(names(gemini), ["find"]);
    let command = Caps {
        search: true,
        command: true,
        ..Caps::default()
    };
    // Gemini latched find first, so enabling command keeps find alongside exec.
    assert_eq!(
        names(cache.build_for_request(Surface::Gemini, command)),
        ["find", "exec_command", "write_stdin"]
    );
    // The ChatGPT Core memory was never built, so its first build sees command
    // enabled and omits find.
    assert_eq!(
        names(cache.build_for_request(Surface::Core, command)),
        ["exec_command", "write_stdin"]
    );
}

#[test]
fn disabled_placement_keeps_desktop_tools_off_the_combined_surface() {
    let mut cache = ExposureCache::new(DesktopPlacement::Disabled);
    let gemini = cache.build_for_request(Surface::Gemini, READ_EP);
    assert_eq!(names(gemini), ["read", "view_image", "find"]);
    assert_eq!(
        gemini.assess_live(Tool::Observe, READ_EP),
        Prerequisite::NotRegistered
    );
}

#[test]
fn gemini_never_latches_core_feature_tools() {
    let mut cache = ExposureCache::new(DesktopPlacement::SeparateSurface);
    let features = comgu_mcp_discovery_cache::CoreFeatures {
        session: true,
        agents: true,
    };
    let gemini = cache.build_for_request_with_features(Surface::Gemini, READ_EP, features);
    assert_eq!(gemini.feature_tools().count(), 0);
    let core = cache.build_for_request_with_features(Surface::Core, READ_EP, features);
    assert_eq!(core.feature_tools().count(), 2);
}
