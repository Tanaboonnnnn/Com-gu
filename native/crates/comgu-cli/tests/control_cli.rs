#[cfg(any(unix, windows))]
#[allow(dead_code)]
mod state_fixtures {
    use comgu_local_control::activity::{ActivityJobDetail, ActivityJobSummary, ActivityListData};
    use comgu_local_control::state::{
        ApprovedRootSummary, CHANNELS, CapabilityGrants, ChannelState, ConnectionFlags,
        ConnectionsStateData, SettingsSummaryData, SurfaceState, ToolState, ToolsStateData,
    };

    pub fn grants() -> CapabilityGrants {
        CapabilityGrants {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            create: true,
            edit: true,
            move_file: true,
            delete_file: true,
            command: true,
            screen: false,
            control: false,
            clipboard_read: false,
            clipboard_write: false,
        }
    }

    pub fn tools() -> ToolsStateData {
        ToolsStateData {
            surfaces: vec![
                SurfaceState {
                    surface: "core".to_owned(),
                    server_name: "ComGu Core".to_owned(),
                    tools: vec![ToolState {
                        name: "read".to_owned(),
                        live: true,
                    }],
                    capabilities: grants(),
                },
                SurfaceState {
                    surface: "desktop".to_owned(),
                    server_name: "ComGu Desktop".to_owned(),
                    tools: Vec::new(),
                    capabilities: grants(),
                },
                SurfaceState {
                    surface: "gemini".to_owned(),
                    server_name: "ComGu Gemini".to_owned(),
                    tools: vec![ToolState {
                        name: "read".to_owned(),
                        live: true,
                    }],
                    capabilities: grants(),
                },
            ],
        }
    }

    pub fn connections() -> ConnectionsStateData {
        ConnectionsStateData {
            channels: CHANNELS
                .into_iter()
                .map(|channel| ChannelState {
                    request_seen: false,
                    channel: channel.to_owned(),
                    state: if matches!(channel, "chatgpt_core" | "chatgpt_desktop") {
                        "listening".to_owned()
                    } else {
                        "not_configured".to_owned()
                    },
                    detail: "synthetic channel state".to_owned(),
                })
                .collect(),
        }
    }

    pub fn settings() -> SettingsSummaryData {
        SettingsSummaryData {
            profile: "/synthetic/comgu5".to_owned(),
            admission: "admitted".to_owned(),
            lease: "held".to_owned(),
            approved_roots: vec![ApprovedRootSummary {
                alias: "project".to_owned(),
                path: "/synthetic/project".to_owned(),
            }],
            desktop_backend: false,
            max_concurrent_jobs: 2,
            exec_max_sessions: 64,
            exec_output_limit: 1024 * 1024,
            log_limit_bytes: 64 * 1024,
            read_only: false,
            connections: ConnectionFlags::default(),
        }
    }

    pub fn activity_list() -> ActivityListData {
        ActivityListData {
            running: vec![ActivityJobSummary {
                id: "job-2".to_owned(),
                kind: "exec".to_owned(),
                state: "running".to_owned(),
                created_at: 2_000,
                started_at: Some(2_100),
                finished_at: None,
                outcome_code: None,
                preview: "sleep 1".to_owned(),
            }],
            history: vec![ActivityJobSummary {
                id: "job-1".to_owned(),
                kind: "exec".to_owned(),
                state: "succeeded".to_owned(),
                created_at: 1_000,
                started_at: Some(1_100),
                finished_at: Some(1_200),
                outcome_code: Some("succeeded".to_owned()),
                preview: "echo hello".to_owned(),
            }],
            limit: 100,
            truncated: false,
        }
    }

    pub fn activity_detail() -> ActivityJobDetail {
        ActivityJobDetail {
            capture_withheld_reason: None,
            execution: None,
            id: "job-1".to_owned(),
            kind: "exec".to_owned(),
            state: "succeeded".to_owned(),
            command: "echo hello".to_owned(),
            command_truncated: false,
            outcome_code: Some("succeeded".to_owned()),
            output: "hello\n".to_owned(),
            created_at: 1_000,
            started_at: Some(1_100),
            finished_at: Some(1_200),
        }
    }
}

#[cfg(unix)]
mod unix {
    use comgu_profile::ProfileLease;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    const BIN: &str = env!("CARGO_BIN_EXE_comgu-v5-cli-foundation");
    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    struct Scratch {
        root: PathBuf,
        profile: PathBuf,
    }

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base = if Path::new("/tmp").is_dir() {
                PathBuf::from("/tmp")
            } else {
                std::env::temp_dir()
            };
            let base = fs::canonicalize(&base).unwrap_or(base);
            let root = base.join(format!(
                "comgu5-cli-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let profile = root.join("comgu5");
            fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(profile.join("native-state-v5"))
                .unwrap();
            Self { root, profile }
        }

        fn path(&self) -> &str {
            self.profile.to_str().unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn run(args: &[&str]) -> Output {
        Command::new(BIN)
            .env_clear()
            .args(args)
            .output()
            .expect("run native CLI")
    }

    fn start_owner(scratch: &Scratch) -> Child {
        Command::new(BIN)
            .env_clear()
            .args(["start", "--profile", scratch.path()])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn owner")
    }

    fn wait_ready(scratch: &Scratch, owner: &mut Child) -> Output {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let output = run(&["status", "--profile", scratch.path(), "--json"]);
            if output.status.code() == Some(0) {
                return output;
            }
            if let Ok(Some(status)) = owner.try_wait() {
                panic!("owner exited before readiness: {status:?}");
            }
            assert!(
                Instant::now() < deadline,
                "owner did not become ready: {output:?}"
            );
            sleep(Duration::from_millis(25));
        }
    }

    fn wait_exit(child: &mut Child, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                return status;
            }
            assert!(Instant::now() < deadline, "owner did not exit in time");
            sleep(Duration::from_millis(25));
        }
    }

    fn write_token(profile: &Path, token: &str, mode: u32) {
        let path = profile.join("control.token");
        fs::write(&path, format!("{token}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn start_status_stop_round_trip_over_the_private_control_socket() {
        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        let ready = wait_ready(&scratch, &mut owner);
        assert_eq!(
            ready.stdout,
            b"{\"runtime\":\"running\",\"lease\":\"held\",\"storage\":\"not_opened\"}\n"
        );
        assert!(ready.stderr.is_empty());

        let plain = run(&["status", "--profile", scratch.path()]);
        assert_eq!(plain.status.code(), Some(0));
        assert_eq!(
            plain.stdout,
            b"ComGu Core: running\nLease: held\nStorage: not_opened\n"
        );
        assert!(plain.stderr.is_empty());

        let token = fs::symlink_metadata(scratch.profile.join("control.token")).unwrap();
        assert_eq!(token.permissions().mode() & 0o7777, 0o600);
        assert!(scratch.profile.join("control.sock").exists());

        let second = run(&["start", "--profile", scratch.path()]);
        assert_eq!(second.status.code(), Some(78));
        assert!(second.stdout.is_empty());
        assert_eq!(second.stderr, b"ComGu profile already has an owner.\n");

        let stop = run(&["stop", "--profile", scratch.path()]);
        assert_eq!(stop.status.code(), Some(0));
        assert_eq!(stop.stdout, b"Stop requested.\n");
        assert!(stop.stderr.is_empty());

        let status = wait_exit(&mut owner, Duration::from_secs(5));
        assert_eq!(status.code(), Some(0));
        assert!(!scratch.profile.join("control.sock").exists());
        assert!(ProfileLease::try_acquire(&scratch.profile).is_ok());

        let after = run(&["status", "--profile", scratch.path()]);
        assert_eq!(after.status.code(), Some(1));
        assert!(after.stdout.is_empty());
        assert_eq!(after.stderr, b"No ComGu Core owns this profile.\n");
    }

    #[test]
    fn wrong_token_is_refused_and_the_original_token_still_works() {
        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let original = fs::read_to_string(scratch.profile.join("control.token")).unwrap();
        write_token(&scratch.profile, OTHER_TOKEN, 0o600);
        let refused = run(&["status", "--profile", scratch.path()]);
        assert_eq!(refused.status.code(), Some(1));
        assert!(refused.stdout.is_empty());
        assert_eq!(refused.stderr, b"ComGu Core refused the control request.\n");
        for command in ["doctor", "roots"] {
            let failed = run(&[command, "--profile", scratch.path(), "--json"]);
            assert_eq!(failed.status.code(), Some(1));
            assert!(failed.stdout.is_empty());
            assert_eq!(failed.stderr, b"ComGu Core refused the control request.\n");
        }
        write_token(&scratch.profile, original.trim(), 0o600);
        let ok = run(&["status", "--profile", scratch.path()]);
        assert_eq!(ok.status.code(), Some(0));
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn token_and_profile_permissions_fail_closed() {
        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let token_path = scratch.profile.join("control.token");
        fs::set_permissions(&token_path, fs::Permissions::from_mode(0o644)).unwrap();
        for command in ["doctor", "roots"] {
            let failed = run(&[command, "--profile", scratch.path(), "--json"]);
            assert_eq!(failed.status.code(), Some(1));
            assert!(failed.stdout.is_empty());
            assert_eq!(failed.stderr, b"ComGu control token refused.\n");
        }
        let refused = run(&["status", "--profile", scratch.path()]);
        assert_eq!(refused.status.code(), Some(1));
        assert_eq!(refused.stderr, b"ComGu control token refused.\n");
        fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            run(&["status", "--profile", scratch.path()]).status.code(),
            Some(0)
        );

        fs::set_permissions(&scratch.profile, fs::Permissions::from_mode(0o750)).unwrap();
        let refused = run(&["status", "--profile", scratch.path()]);
        assert_eq!(refused.status.code(), Some(1));
        assert_eq!(refused.stderr, b"ComGu profile location refused.\n");
        fs::set_permissions(&scratch.profile, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            run(&["status", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn diagnostic_commands_do_not_create_an_owner_or_state() {
        let scratch = Scratch::new();
        let missing = scratch.root.join("nested").join("comgu5");
        for args in [&["doctor"][..], &["roots", "list"]] {
            let mut invocation = args.to_vec();
            invocation.extend(["--profile", missing.to_str().unwrap(), "--json"]);
            let absent = run(&invocation);
            assert_eq!(absent.status.code(), Some(1));
            assert!(absent.stdout.is_empty());
            assert!(!missing.exists());
        }
        let before = fs::read_dir(&scratch.profile).unwrap().count();
        for command in ["doctor", "roots"] {
            let absent = run(&[command, "--profile", scratch.path(), "--json"]);
            assert_eq!(absent.status.code(), Some(1));
            assert!(absent.stdout.is_empty());
        }
        assert_eq!(fs::read_dir(&scratch.profile).unwrap().count(), before);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_offline_admin_reuses_profile_lease_and_never_starts_an_owner() {
        let scratch = Scratch::new();
        fs::remove_dir(scratch.profile.join("native-state-v5")).unwrap();
        let root = scratch.root.join("workspace");
        let other = scratch.root.join("another");
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&other).unwrap();
        let result = run(&[
            "setup",
            "--root",
            root.to_str().unwrap(),
            "--profile",
            scratch.path(),
            "--json",
        ]);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert!(scratch.profile.join("native-state-v5").is_dir());
        assert!(!scratch.profile.join("control.token").exists());
        let result = run(&[
            "roots",
            "add",
            other.to_str().unwrap(),
            "--profile",
            scratch.path(),
        ]);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        let settings_path = scratch.profile.join("settings.json");
        let settings = comgu_core_runtime::Settings::load(&scratch.profile).unwrap();
        let alias = settings
            .approved_roots
            .iter()
            .find(|r| r.path == other)
            .unwrap()
            .alias
            .clone();
        let result = run(&["roots", "remove", &alias, "--profile", scratch.path()]);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert!(other.is_dir(), "revoking a folder must not delete it");
        let result = run(&["permissions", "screen", "off", "--profile", scratch.path()]);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(
            run(&["permissions", "control", "off", "--profile", scratch.path()])
                .status
                .code(),
            Some(0)
        );
        let result = run(&[
            "permissions",
            "read-only",
            "on",
            "--profile",
            scratch.path(),
        ]);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        let before = fs::read(&settings_path).unwrap();
        assert_ne!(
            run(&["permissions", "control", "on", "--profile", scratch.path()])
                .status
                .code(),
            Some(0)
        );
        assert_eq!(fs::read(&settings_path).unwrap(), before);
        let lease = comgu_profile::ProfileLease::try_acquire(&scratch.profile).unwrap();
        assert_ne!(
            run(&["roots", "remove", "workspace", "--profile", scratch.path()])
                .status
                .code(),
            Some(0)
        );
        assert_eq!(fs::read(&settings_path).unwrap(), before);
        drop(lease);
        let result = run(&["disconnect", "tailscale", "--profile", scratch.path()]);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_ne!(
            run(&["connect", "tailscale", "--profile", scratch.path()])
                .status
                .code(),
            Some(0),
            "unsaved provider cannot be enabled"
        );
        assert!(!scratch.profile.join("control.token").exists());
        assert_eq!(
            comgu_core_runtime::Settings::load(&scratch.profile)
                .unwrap()
                .approved_roots
                .len(),
            1
        );
    }

    #[test]
    fn start_bootstraps_a_fresh_profile_and_serves_status() {
        let scratch = Scratch::new();
        fs::remove_dir(scratch.profile.join("native-state-v5")).unwrap();
        let mut owner = start_owner(&scratch);
        let ready = wait_ready(&scratch, &mut owner);
        assert_eq!(ready.status.code(), Some(0));
        let state = fs::symlink_metadata(scratch.profile.join("native-state-v5")).unwrap();
        assert!(state.is_dir() && !state.file_type().is_symlink());
        assert_eq!(state.permissions().mode() & 0o7777, 0o700);
        let settings = fs::symlink_metadata(scratch.profile.join("settings.json")).unwrap();
        assert!(settings.is_file());
        assert_eq!(settings.permissions().mode() & 0o7777, 0o600);
        assert_eq!(
            fs::read_to_string(scratch.profile.join("settings.json")).unwrap(),
            "{\"version\":1,\"approved_roots\":[],\"connections\":{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false},\"read_only\":false}\n"
        );
        let roots_plain = run(&["roots", "--profile", scratch.path()]);
        assert_eq!(roots_plain.status.code(), Some(0));
        assert_eq!(roots_plain.stdout, b"No approved roots.\n");
        let roots_json = run(&["roots", "list", "--json", "--profile", scratch.path()]);
        assert_eq!(roots_json.status.code(), Some(0));
        assert_eq!(roots_json.stdout, b"[]\n");
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn start_creates_a_missing_profile_directory_and_bootstraps() {
        let scratch = Scratch::new();
        let profile = scratch.root.join("fresh").join("comgu5");
        let profile_text = profile.to_str().unwrap().to_owned();
        let mut owner = Command::new(BIN)
            .env_clear()
            .args(["start", "--profile", &profile_text])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn owner");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let output = run(&["status", "--profile", &profile_text, "--json"]);
            if output.status.code() == Some(0) {
                break;
            }
            if let Ok(Some(status)) = owner.try_wait() {
                panic!("owner exited before readiness: {status:?}");
            }
            assert!(
                Instant::now() < deadline,
                "owner did not become ready: {output:?}"
            );
            sleep(Duration::from_millis(25));
        }
        let dir = fs::symlink_metadata(&profile).unwrap();
        assert!(dir.is_dir() && !dir.file_type().is_symlink());
        assert_eq!(dir.permissions().mode() & 0o7777, 0o700);
        let state = fs::symlink_metadata(profile.join("native-state-v5")).unwrap();
        assert!(state.is_dir());
        assert_eq!(state.permissions().mode() & 0o7777, 0o700);
        let settings = fs::symlink_metadata(profile.join("settings.json")).unwrap();
        assert!(settings.is_file());
        assert_eq!(settings.permissions().mode() & 0o7777, 0o600);
        assert_eq!(
            run(&["stop", "--profile", &profile_text]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn start_refuses_invalid_native_state_and_creates_nothing() {
        let scratch = Scratch::new();
        let state = scratch.profile.join("native-state-v5");
        fs::remove_dir(&state).unwrap();
        fs::write(&state, b"not a directory").unwrap();
        fs::set_permissions(&state, fs::Permissions::from_mode(0o600)).unwrap();
        let refused = run(&["start", "--profile", scratch.path()]);
        assert_eq!(refused.status.code(), Some(78));
        assert!(refused.stdout.is_empty());
        assert_eq!(refused.stderr, b"ComGu existing native state refused.\n");
        assert!(!scratch.profile.join("control.sock").exists());
        assert!(!scratch.profile.join("control.token").exists());
        assert!(!scratch.profile.join("settings.json").exists());
        assert_eq!(fs::read(&state).unwrap(), b"not a directory");
        assert!(ProfileLease::try_acquire(&scratch.profile).is_ok());
    }

    #[test]
    fn owner_serves_full_app_commands_over_the_private_control_socket() {
        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);

        let tools = run(&["tools", "--profile", scratch.path()]);
        assert_eq!(tools.status.code(), Some(0));
        let text = String::from_utf8(tools.stdout).unwrap();
        assert!(text.contains("Surface: core (ComGu Core)"));
        assert!(text.contains("Surface: desktop (ComGu Desktop)"));
        assert!(text.contains("Surface: gemini (ComGu Gemini)"));
        assert!(text.contains("  grants: browse, search, read"));
        let tools_json = run(&["tools", "--profile", scratch.path(), "--json"]);
        assert_eq!(tools_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&tools_json.stdout).unwrap();
        assert_eq!(parsed["surfaces"].as_array().unwrap().len(), 3);

        let channels = run(&["channels", "--profile", scratch.path()]);
        assert_eq!(channels.status.code(), Some(0));
        let text = String::from_utf8(channels.stdout).unwrap();
        assert!(text.contains("chatgpt_core: listening - "));
        assert!(text.contains("gemini_gateway: not_configured - "));
        assert!(!text.contains("dotmai"));
        let channels_json = run(&["channels", "--profile", scratch.path(), "--json"]);
        assert_eq!(channels_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&channels_json.stdout).unwrap();
        assert_eq!(
            parsed["channels"].as_array().unwrap().len(),
            comgu_local_control::state::CHANNELS.len()
        );

        let profile = run(&["profile", "--profile", scratch.path()]);
        assert_eq!(profile.status.code(), Some(0));
        let text = String::from_utf8(profile.stdout).unwrap();
        assert!(text.contains(&format!("Profile: {}", scratch.profile.to_string_lossy())));
        assert!(text.contains("Admission: admitted"));
        assert!(text.contains("Lease: held"));
        assert!(text.contains("Approved roots: none"));
        assert!(text.contains("  gemini_gateway: off"));
        let settings = run(&["settings", "--profile", scratch.path(), "--json"]);
        assert_eq!(settings.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&settings.stdout).unwrap();
        assert_eq!(parsed["admission"], "admitted");
        assert_eq!(parsed["lease"], "held");

        let activity = run(&["activity", "--profile", scratch.path()]);
        assert_eq!(activity.status.code(), Some(0));
        assert_eq!(activity.stdout, b"No jobs.\n");
        let activity_json = run(&["activity", "--profile", scratch.path(), "--json"]);
        assert_eq!(activity_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&activity_json.stdout).unwrap();
        assert_eq!(parsed["running"].as_array().unwrap().len(), 0);
        let missing = run(&["activity", "show", "job-1", "--profile", scratch.path()]);
        assert_eq!(missing.status.code(), Some(1));
        assert_eq!(missing.stderr, b"job not found\n");
        let bad = run(&["activity", "bogus", "--profile", scratch.path()]);
        assert_eq!(bad.status.code(), Some(2));
        assert_eq!(
            bad.stderr,
            b"Usage: comgu activity [list|show <id>] [--profile <path>] [--json]\n"
        );

        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn profile_admission_refuses_legacy_and_non_v5_paths() {
        let scratch = Scratch::new();
        let legacy = scratch.root.join("comgu");
        fs::DirBuilder::new().mode(0o700).create(&legacy).unwrap();
        let out = run(&["status", "--profile", legacy.to_str().unwrap()]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(out.stderr, b"ComGu profile location refused.\n");
        let other = scratch.root.join("other");
        fs::DirBuilder::new().mode(0o700).create(&other).unwrap();
        assert_eq!(
            run(&["status", "--profile", other.to_str().unwrap()])
                .status
                .code(),
            Some(1)
        );
        assert_eq!(
            run(&["status", "--profile", "relative/comgu5"])
                .status
                .code(),
            Some(1)
        );
        let missing = scratch.root.join("comgu5-missing");
        assert_eq!(
            run(&["status", "--profile", missing.to_str().unwrap()])
                .status
                .code(),
            Some(1)
        );
    }

    #[test]
    fn token_is_reused_across_owner_restarts() {
        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let first = fs::read_to_string(scratch.profile.join("control.token")).unwrap();
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let second = fs::read_to_string(scratch.profile.join("control.token")).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn status_and_stop_without_an_owner_fail() {
        let scratch = Scratch::new();
        write_token(&scratch.profile, TOKEN, 0o600);
        let status = run(&["status", "--profile", scratch.path()]);
        assert_eq!(status.status.code(), Some(1));
        assert_eq!(status.stderr, b"No ComGu Core owns this profile.\n");
        let stop = run(&["stop", "--profile", scratch.path()]);
        assert_eq!(stop.status.code(), Some(1));
        assert_eq!(stop.stderr, b"No ComGu Core owns this profile.\n");
    }

    #[test]
    fn malformed_or_missing_token_fails_closed() {
        let scratch = Scratch::new();
        let missing = run(&["status", "--profile", scratch.path()]);
        assert_eq!(missing.status.code(), Some(1));
        assert_eq!(missing.stderr, b"ComGu control token refused.\n");
        let long = "z".repeat(64);
        let short = "a".repeat(63);
        for bad in ["", "abc", long.as_str(), short.as_str()] {
            write_token(&scratch.profile, bad, 0o600);
            let out = run(&["status", "--profile", scratch.path()]);
            assert_eq!(out.status.code(), Some(1), "{bad:?}");
            assert_eq!(out.stderr, b"ComGu control token refused.\n");
        }
    }

    #[test]
    fn owner_serves_read_only_activity_from_the_profile_job_store() {
        use comgu_jobs::{EffectClass, JobCompletion, JobStore, Mode, SubmitRequest};
        use comgu_local_control::activity::ActivityError;
        use comgu_local_control::token::read_token;
        use comgu_local_control::transport::{
            ActivityClientError, request_activity_detail, request_activity_list,
        };

        let scratch = Scratch::new();
        let mut store = JobStore::open(&scratch.profile, Mode::CreateNew).unwrap();
        let exec: std::collections::BTreeSet<String> = ["exec".to_owned()].into_iter().collect();
        store
            .submit(
                &SubmitRequest::new("key-1", "exec", EffectClass::SideEffecting)
                    .with_payload(b"echo hello".to_vec()),
                1_000,
            )
            .unwrap();
        store
            .submit(
                &SubmitRequest::new("key-2", "exec", EffectClass::SideEffecting)
                    .with_payload(b"sleep 1".to_vec()),
                2_000,
            )
            .unwrap();
        assert_eq!(
            store.claim_next(1_100, 1_000, &exec).unwrap().unwrap().id,
            "job-1"
        );
        store
            .settle("job-1", 1, &JobCompletion::succeeded("hello"), 1_200)
            .unwrap();
        assert_eq!(
            store.claim_next(2_100, 1_000, &exec).unwrap().unwrap().id,
            "job-2"
        );
        drop(store);

        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let token = read_token(&scratch.profile).unwrap();
        let list = request_activity_list(&scratch.profile, token.as_str()).unwrap();
        assert!(list.running.is_empty());
        assert_eq!(list.history.len(), 2);
        assert_eq!(list.history[0].id, "job-2");
        assert_eq!(list.history[0].state, "interrupted");
        assert_eq!(list.history[0].outcome_code.as_deref(), Some("interrupted"));
        assert_eq!(list.history[1].id, "job-1");
        assert_eq!(list.history[1].outcome_code.as_deref(), Some("succeeded"));
        let detail = request_activity_detail(&scratch.profile, token.as_str(), "job-1").unwrap();
        assert_eq!(detail.command, "echo hello");
        assert_eq!(detail.output, "hello");
        let recovered = request_activity_detail(&scratch.profile, token.as_str(), "job-2").unwrap();
        assert_eq!(recovered.state, "interrupted");
        assert!(
            recovered
                .output
                .contains("previous attempt outcome unknown"),
            "{}",
            recovered.output
        );
        assert_eq!(
            request_activity_detail(&scratch.profile, token.as_str(), "job-999"),
            Err(ActivityClientError::Refused(ActivityError::NotFound))
        );
        assert_eq!(
            request_activity_list(&scratch.profile, OTHER_TOKEN),
            Err(ActivityClientError::Refused(ActivityError::Denied))
        );
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    fn mcp_call(port: u16, path: &str, body: &str) -> serde_json::Value {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect mcp");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let text = String::from_utf8_lossy(&raw);
        let (_, body) = text.split_once("\r\n\r\n").expect("response head");
        let data: Vec<&str> = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim))
            .collect();
        assert_eq!(data.len(), 1, "one data frame: {text:?}");
        serde_json::from_str(data[0]).expect("sse json")
    }

    fn mcp_tools_list(port: u16, path: &str) -> serde_json::Value {
        mcp_call(
            port,
            path,
            "{\"jsonrpc\":\"2.0\",\"id\":\"list\",\"method\":\"tools/list\",\"params\":{}}",
        )
    }

    #[test]
    fn owner_runs_real_core_mcp_loopback_and_persists_state() {
        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let routes_path = scratch.profile.join("mcp-routes.json");
        let routes_meta = fs::symlink_metadata(&routes_path).unwrap();
        assert_eq!(routes_meta.permissions().mode() & 0o7777, 0o600);
        let routes: serde_json::Value =
            serde_json::from_slice(&fs::read(&routes_path).unwrap()).unwrap();
        let core_token = routes["core"].as_str().unwrap().to_owned();
        assert_eq!(core_token.len(), 43);
        let log = fs::read_to_string(scratch.profile.join("core.log")).unwrap();
        let port: u16 = log
            .lines()
            .find_map(|line| line.split_once("mcp_port="))
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(|value| value.parse().ok())
            .expect("mcp_port in core.log");
        let rpc = mcp_tools_list(port, &format!("/mcp/core/{core_token}"));
        let names: Vec<&str> = rpc["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "read",
                "view_image",
                "apply_patch",
                "exec_command",
                "write_stdin"
            ]
        );
        let control_token = fs::read_to_string(scratch.profile.join("control.token")).unwrap();
        for secret in [
            control_token.trim(),
            core_token.as_str(),
            routes["desktop"].as_str().unwrap(),
            routes["gemini"].as_str().unwrap(),
        ] {
            assert!(!log.contains(secret), "core.log leaked a secret");
        }
        assert!(scratch.profile.join("v5-jobs.sqlite3").exists());
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
        assert!(ProfileLease::try_acquire(&scratch.profile).is_ok());
    }

    #[test]
    fn owner_loads_v5_settings_and_serves_configured_root() {
        use comgu_local_control::state::CapabilityGrants;
        use comgu_local_control::token::read_token;
        use comgu_local_control::transport::{request_settings_summary, request_tools_state};

        let scratch = Scratch::new();
        let root = scratch.root.join("project");
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        fs::write(root.join("a.txt"), b"alpha\nbeta\n").unwrap();
        let root = fs::canonicalize(&root).unwrap();
        let settings = serde_json::json!({
            "version": 1,
            "approved_roots": [{"alias": "project", "path": root.to_string_lossy(), "gemini": "read"}],
            "connections": {
                "gemini_gateway": false,
                "tailscale": false,
                "zrok2": false,
                "openai_tunnel": false,
            },
            "read_only": false,
        });
        fs::write(
            scratch.profile.join("settings.json"),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let token = read_token(&scratch.profile).unwrap();
        let summary = request_settings_summary(&scratch.profile, token.as_str()).unwrap();
        assert_eq!(summary.approved_roots.len(), 1);
        assert_eq!(summary.approved_roots[0].alias, "project");
        assert_eq!(summary.approved_roots[0].path, root.to_string_lossy());
        assert!(!summary.read_only);
        assert!(!summary.connections.gemini_gateway);
        assert!(!summary.connections.tailscale);
        assert!(!summary.connections.zrok2);
        assert!(!summary.connections.openai_tunnel);
        // An explicitly enabled Gemini folder grants only text read/search,
        // not image, terminal, edit, browse or desktop permissions.
        let tools = request_tools_state(&scratch.profile, token.as_str()).unwrap();
        assert_eq!(tools.surfaces[2].surface, "gemini");
        assert_eq!(
            tools.surfaces[2].capabilities,
            CapabilityGrants {
                read: true,
                search: true,
                ..CapabilityGrants::default()
            }
        );

        let doctor = run(&["doctor", "--profile", scratch.path(), "--json"]);
        assert_eq!(doctor.status.code(), Some(0));
        assert!(doctor.stderr.is_empty());
        let diagnostic: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
        assert_eq!(
            diagnostic,
            serde_json::json!({
                "lease": "held", "roots": 1, "read_only": false,
                "machine": {"status": "NOT_RUN"}, "credential": {"status": "NOT_RUN"},
                "desktop": {"backend_configured": summary.desktop_backend, "status": "NOT_RUN"}
            })
        );
        let doctor = run(&["doctor", "--profile", scratch.path()]);
        assert_eq!(doctor.status.code(), Some(0));
        assert_eq!(
            doctor.stdout,
            format!(
                "Lease: held\nMachine identity: NOT_RUN\nApproved roots: 1\nSecure credentials: NOT_RUN\nDesktop: {} (live capabilities NOT_RUN)\nRead-only: off\n",
                if summary.desktop_backend { "backend configured" } else { "no backend configured" },
            ).as_bytes()
        );
        let roots = run(&["roots", "list", "--profile", scratch.path()]);
        assert_eq!(roots.status.code(), Some(0));
        assert_eq!(
            roots.stdout,
            format!("project\t{}\n", root.display()).as_bytes()
        );
        let roots = run(&["roots", "--json", "--profile", scratch.path()]);
        assert_eq!(roots.status.code(), Some(0));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&roots.stdout).unwrap(),
            serde_json::json!([{"name": "project", "path": root.to_string_lossy()}])
        );

        let log = fs::read_to_string(scratch.profile.join("core.log")).unwrap();
        let port: u16 = log
            .lines()
            .find_map(|line| line.split_once("mcp_port="))
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(|value| value.parse().ok())
            .expect("mcp_port in core.log");
        let routes: serde_json::Value =
            serde_json::from_slice(&fs::read(scratch.profile.join("mcp-routes.json")).unwrap())
                .unwrap();
        let core_token = routes["core"].as_str().unwrap();
        let path = format!("/mcp/core/{core_token}");
        let read = mcp_call(
            port,
            &path,
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"read\",\"arguments\":{\"paths\":[\"/project/a.txt\"]}}}",
        );
        assert!(read["result"].get("isError").is_none(), "{read}");
        let text = read["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\n1\talpha\n2\tbeta"), "{text}");
        let outside = mcp_call(
            port,
            &path,
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"read\",\"arguments\":{\"paths\":[\"/outside/secret.txt\"]}}}",
        );
        assert_eq!(outside["result"]["isError"], true, "{outside}");
        let text = outside["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Approved roots: /project"), "{text}");

        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn invalid_settings_refuse_owner_start_without_creating_state() {
        let scratch = Scratch::new();
        fs::remove_dir(scratch.profile.join("native-state-v5")).unwrap();
        fs::write(
            scratch.profile.join("settings.json"),
            b"{\"version\":1,\"extra\":true}",
        )
        .unwrap();
        let refused = run(&["start", "--profile", scratch.path()]);
        assert_eq!(refused.status.code(), Some(78));
        assert!(refused.stdout.is_empty());
        assert_eq!(refused.stderr, b"ComGu settings refused.\n");
        assert!(!scratch.profile.join("native-state-v5").exists());
        assert!(!scratch.profile.join("control.token").exists());
        assert!(!scratch.profile.join("control.sock").exists());
        assert!(!scratch.profile.join("v5-jobs.sqlite3").exists());
        assert!(ProfileLease::try_acquire(&scratch.profile).is_ok());
    }

    #[test]
    fn owner_serves_state_methods_status_version_and_refuses_bad_frames() {
        use comgu_local_control::state::{
            CapabilityGrants, StateError, encode_connections_state_reply,
            encode_settings_summary_reply, encode_tools_state_reply,
        };
        use comgu_local_control::status_client::StatusReply;
        use comgu_local_control::token::read_token;
        use comgu_local_control::transport::{
            StateClientError, request_connections_state, request_settings_summary,
            request_status_report, request_tools_state,
        };
        use std::io::{Read, Write};

        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        let token = read_token(&scratch.profile).unwrap();

        let report = request_status_report(&scratch.profile, token.as_str()).unwrap();
        assert_eq!(report.reply, StatusReply::LeaseHeldStorageNotOpened);
        assert_eq!(
            report.version.as_deref(),
            Some(comgu_core_runtime::SERVER_VERSION)
        );

        let tools = request_tools_state(&scratch.profile, token.as_str()).unwrap();
        assert_eq!(tools.surfaces.len(), 3);
        assert_eq!(tools.surfaces[0].server_name, "ComGu Core");
        assert_eq!(tools.surfaces[1].server_name, "ComGu Desktop");
        assert_eq!(tools.surfaces[2].server_name, "ComGu Gemini");
        assert!(
            tools
                .surfaces
                .iter()
                .all(|surface| surface.tools.is_empty())
        );
        // Core and Desktop project the configured ChatGPT grants. Their
        // tools are still empty until discovery. This fresh profile has
        // no Gemini-enabled folder and thus no Gemini grants at all:
        // the ChatGPT grants must never leak across that boundary.
        let chatgpt = CapabilityGrants {
            screen: true,
            control: true,
            clipboard_read: true,
            clipboard_write: true,
            ..crate::state_fixtures::grants()
        };
        assert_eq!(tools.surfaces[0].capabilities, chatgpt);
        assert_eq!(tools.surfaces[1].capabilities, chatgpt);
        assert_eq!(tools.surfaces[2].capabilities, CapabilityGrants::default());

        let connections = request_connections_state(&scratch.profile, token.as_str()).unwrap();
        assert_eq!(
            connections.channels.len(),
            comgu_local_control::state::CHANNELS.len()
        );
        assert_eq!(connections.channels[0].channel, "chatgpt_core");
        assert_eq!(connections.channels[0].state, "listening");
        assert_eq!(connections.channels[1].state, "listening");
        assert_eq!(connections.channels[2].channel, "gemini_gateway");
        assert_eq!(connections.channels[2].state, "not_configured");

        let summary = request_settings_summary(&scratch.profile, token.as_str()).unwrap();
        assert_eq!(
            summary.profile,
            scratch.profile.to_string_lossy().into_owned()
        );
        assert_eq!(summary.admission, "admitted");
        assert_eq!(summary.lease, "held");
        assert!(summary.approved_roots.is_empty());
        let driver = Path::new(BIN).parent().unwrap().join("comgu-cua-driver");
        assert_eq!(summary.desktop_backend, driver.is_file());
        assert_eq!(summary.max_concurrent_jobs, 2);
        assert_eq!(summary.exec_max_sessions, 64);
        assert_eq!(summary.exec_output_limit, 1024 * 1024);
        assert_eq!(summary.log_limit_bytes, 64 * 1024);
        assert!(!summary.read_only);
        assert!(!summary.connections.gemini_gateway);
        assert!(!summary.connections.tailscale);
        assert!(!summary.connections.zrok2);
        assert!(!summary.connections.openai_tunnel);

        for bytes in [
            encode_tools_state_reply(&tools),
            encode_connections_state_reply(&connections),
            encode_settings_summary_reply(&summary),
        ] {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(token.as_str()), "leaked control token");
            for forbidden in [
                "127.0.0.1",
                "http://",
                "https://",
                "control.sock",
                "mcp-routes.json",
            ] {
                assert!(!text.contains(forbidden), "leaked {forbidden}: {text}");
            }
        }

        assert_eq!(
            request_tools_state(&scratch.profile, OTHER_TOKEN),
            Err(StateClientError::Refused(StateError::Denied))
        );
        assert_eq!(
            request_connections_state(&scratch.profile, OTHER_TOKEN),
            Err(StateClientError::Refused(StateError::Denied))
        );
        assert_eq!(
            request_settings_summary(&scratch.profile, OTHER_TOKEN),
            Err(StateClientError::Refused(StateError::Denied))
        );

        let refused = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";
        for frame in [
            format!(
                "{{\"token\":\"{}\",\"method\":\"tools.state\",\"id\":\"job-1\"}}\n",
                token.as_str()
            )
            .into_bytes(),
            format!(
                "{{\"token\":\"{}\",\"method\":\"settings.summary\"}}",
                token.as_str()
            )
            .into_bytes(),
            vec![b' '; comgu_local_control::FRAME_LIMIT + 1],
        ] {
            let mut stream =
                std::os::unix::net::UnixStream::connect(scratch.profile.join("control.sock"))
                    .unwrap();
            if frame.len() > comgu_local_control::FRAME_LIMIT {
                // The server refuses and closes after reading FRAME_LIMIT + 1
                // bytes; on macOS the smaller socket send buffer can surface
                // that close as EPIPE while the client is still writing.
                let _ = stream.write_all(&frame);
                let _ = stream.flush();
            } else {
                stream.write_all(&frame).unwrap();
                stream.flush().unwrap();
            }
            let mut reply = Vec::new();
            let mut chunk = [0_u8; 128];
            loop {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                reply.extend_from_slice(&chunk[..read]);
                if reply.contains(&b'\n') {
                    break;
                }
            }
            assert_eq!(reply, refused.as_slice());
        }

        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }

    #[test]
    fn stale_socket_is_replaced_after_owner_loss() {
        let scratch = Scratch::new();
        let mut owner = start_owner(&scratch);
        wait_ready(&scratch, &mut owner);
        owner.kill().unwrap();
        let _ = owner.wait();
        assert!(scratch.profile.join("control.sock").exists());
        let mut owner = start_owner(&scratch);
        let ready = wait_ready(&scratch, &mut owner);
        assert_eq!(ready.status.code(), Some(0));
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(
            wait_exit(&mut owner, Duration::from_secs(5)).code(),
            Some(0)
        );
    }
}

#[cfg(windows)]
mod windows {
    use comgu_local_control::status_client::StatusReply;
    use comgu_local_control::transport::windows as pipe;
    use comgu_local_control::{Challenge, Method};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    const BIN: &str = env!("CARGO_BIN_EXE_comgu-v5-cli-foundation");
    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    struct Scratch {
        root: PathBuf,
        profile: PathBuf,
    }

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base =
                fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
            let root = base.join(format!(
                "comgu5-cli-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).unwrap();
            let profile = root.join("comgu5");
            fs::create_dir_all(&profile).unwrap();
            Self { root, profile }
        }

        fn path(&self) -> &str {
            self.profile.to_str().unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn run(args: &[&str]) -> Output {
        Command::new(BIN)
            .env_clear()
            .args(args)
            .output()
            .expect("run native CLI")
    }

    fn write_token(profile: &Path, token: &str) {
        fs::write(profile.join("control.token"), format!("{token}\n")).unwrap();
    }

    fn handler(method: Method) -> (StatusReply, bool) {
        match method {
            Method::Status => (StatusReply::LeaseHeldStorageNotOpened, false),
            Method::Shutdown => (StatusReply::LeaseHeldStorageNotOpened, true),
            _ => (StatusReply::Refused, false),
        }
    }

    fn wait_ready(scratch: &Scratch) -> Output {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let output = run(&["status", "--profile", scratch.path(), "--json"]);
            if output.status.code() == Some(0) {
                return output;
            }
            assert!(
                Instant::now() < deadline,
                "fixture pipe did not answer: {output:?}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn status_and_stop_work_over_the_authenticated_local_pipe() {
        let scratch = Scratch::new();
        write_token(&scratch.profile, TOKEN);
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let profile = scratch.profile.clone();
        let server = thread::spawn(move || pipe::serve(&profile, &challenge, handler));

        let ready = wait_ready(&scratch);
        assert_eq!(
            ready.stdout,
            b"{\"runtime\":\"running\",\"lease\":\"held\",\"storage\":\"not_opened\"}\n"
        );
        assert!(ready.stderr.is_empty());

        let plain = run(&["status", "--profile", scratch.path()]);
        assert_eq!(plain.status.code(), Some(0));
        assert_eq!(
            plain.stdout,
            b"ComGu Core: running\nLease: held\nStorage: not_opened\n"
        );

        write_token(&scratch.profile, OTHER_TOKEN);
        let refused = run(&["status", "--profile", scratch.path()]);
        assert_eq!(refused.status.code(), Some(1));
        assert_eq!(refused.stderr, b"ComGu Core refused the control request.\n");
        write_token(&scratch.profile, TOKEN);

        let stop = run(&["stop", "--profile", scratch.path()]);
        assert_eq!(stop.status.code(), Some(0));
        assert_eq!(stop.stdout, b"Stop requested.\n");
        assert_eq!(server.join().unwrap(), Ok(()));

        let after = run(&["status", "--profile", scratch.path()]);
        assert_eq!(after.status.code(), Some(1));
        assert_eq!(after.stderr, b"No ComGu Core owns this profile.\n");
    }

    #[test]
    fn state_methods_work_over_the_authenticated_local_pipe() {
        use comgu_local_control::Reply;
        use comgu_local_control::state::StateError;
        use comgu_local_control::status_client::{StatusReply, StatusReport};
        use comgu_local_control::transport::{
            StateClientError, StatusReportError, request_connections_state,
            request_settings_summary, request_status_report, request_tools_state,
        };

        let scratch = Scratch::new();
        write_token(&scratch.profile, TOKEN);
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let profile = scratch.profile.clone();
        let server = thread::spawn(move || {
            pipe::serve_requests(&profile, &challenge, |request| match request.method {
                Method::Status => (
                    Reply::StatusReport(StatusReport {
                        reply: StatusReply::LeaseHeldStorageNotOpened,
                        version: Some("5.0.1".to_owned()),
                    }),
                    false,
                ),
                Method::ToolsState => (Reply::ToolsState(crate::state_fixtures::tools()), false),
                Method::ConnectionsState => (
                    Reply::ConnectionsState(crate::state_fixtures::connections()),
                    false,
                ),
                Method::SettingsSummary => (
                    Reply::SettingsSummary(crate::state_fixtures::settings()),
                    false,
                ),
                Method::Shutdown => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true),
                _ => (Reply::StateError(StateError::Denied), false),
            })
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match request_status_report(&scratch.profile, TOKEN) {
                Err(StatusReportError::Connect) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(25));
                }
                other => {
                    let report = other.unwrap();
                    assert_eq!(report.reply, StatusReply::LeaseHeldStorageNotOpened);
                    assert_eq!(report.version.as_deref(), Some("5.0.1"));
                    break;
                }
            }
        }
        assert_eq!(
            request_tools_state(&scratch.profile, TOKEN),
            Ok(crate::state_fixtures::tools())
        );
        assert_eq!(
            request_connections_state(&scratch.profile, TOKEN),
            Ok(crate::state_fixtures::connections())
        );
        assert_eq!(
            request_settings_summary(&scratch.profile, TOKEN),
            Ok(crate::state_fixtures::settings())
        );
        assert_eq!(
            request_tools_state(&scratch.profile, OTHER_TOKEN),
            Err(StateClientError::Refused(StateError::Denied))
        );
        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(server.join().unwrap(), Ok(()));
    }

    #[test]
    fn full_app_commands_work_over_the_authenticated_local_pipe() {
        use comgu_local_control::Reply;
        use comgu_local_control::activity::ActivityError;
        use comgu_local_control::state::StateError;
        use comgu_local_control::status_client::StatusReply;

        let scratch = Scratch::new();
        write_token(&scratch.profile, TOKEN);
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let profile = scratch.profile.clone();
        let server = thread::spawn(move || {
            pipe::serve_requests(&profile, &challenge, |request| match request.method {
                Method::Status => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), false),
                Method::ToolsState => (Reply::ToolsState(crate::state_fixtures::tools()), false),
                Method::ConnectionsState => (
                    Reply::ConnectionsState(crate::state_fixtures::connections()),
                    false,
                ),
                Method::SettingsSummary => (
                    Reply::SettingsSummary(crate::state_fixtures::settings()),
                    false,
                ),
                Method::ActivityList => (
                    Reply::ActivityList(crate::state_fixtures::activity_list()),
                    false,
                ),
                Method::ActivityDetail => match request.job_id.as_deref() {
                    Some("job-1") => (
                        Reply::ActivityDetail(crate::state_fixtures::activity_detail()),
                        false,
                    ),
                    _ => (Reply::ActivityError(ActivityError::NotFound), false),
                },
                Method::Shutdown => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true),
                _ => (Reply::StateError(StateError::Denied), false),
            })
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let output = run(&["status", "--profile", scratch.path(), "--json"]);
            if output.status.code() == Some(0) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "fixture pipe did not answer: {output:?}"
            );
            thread::sleep(Duration::from_millis(25));
        }

        let tools = run(&["tools", "--profile", scratch.path()]);
        assert_eq!(tools.status.code(), Some(0));
        let text = String::from_utf8(tools.stdout).unwrap();
        assert!(text.contains("Surface: core (ComGu Core)"));
        assert!(text.contains("  read: live"));
        assert!(text.contains("Surface: desktop (ComGu Desktop)"));
        assert!(text.contains("  no tools exposed yet"));
        let tools_json = run(&["tools", "--profile", scratch.path(), "--json"]);
        assert_eq!(tools_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&tools_json.stdout).unwrap();
        assert_eq!(
            parsed,
            serde_json::to_value(crate::state_fixtures::tools()).unwrap()
        );

        let channels = run(&["channels", "--profile", scratch.path()]);
        assert_eq!(channels.status.code(), Some(0));
        let text = String::from_utf8(channels.stdout).unwrap();
        assert!(text.contains("chatgpt_core: listening - synthetic channel state"));
        assert!(text.contains("zrok2: not_configured - synthetic channel state"));
        let channels_json = run(&["channels", "--profile", scratch.path(), "--json"]);
        assert_eq!(channels_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&channels_json.stdout).unwrap();
        assert_eq!(
            parsed,
            serde_json::to_value(crate::state_fixtures::connections()).unwrap()
        );

        let profile_out = run(&["profile", "--profile", scratch.path()]);
        assert_eq!(profile_out.status.code(), Some(0));
        assert_eq!(
            profile_out.stdout,
            concat!(
                "Profile: /synthetic/comgu5\n",
                "Admission: admitted\n",
                "Lease: held\n",
                "Read-only: off\n",
                "Desktop backend: off\n",
                "Max concurrent jobs: 2\n",
                "Exec max sessions: 64\n",
                "Exec output limit: 1048576\n",
                "Log limit bytes: 65536\n",
                "Approved roots:\n",
                "  project: /synthetic/project\n",
                "Connections:\n",
                "  gemini_gateway: off\n",
                "  tailscale: off\n",
                "  zrok2: off\n",
                "  openai_tunnel: off\n",
            )
            .as_bytes()
        );
        let settings_json = run(&["settings", "--profile", scratch.path(), "--json"]);
        assert_eq!(settings_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&settings_json.stdout).unwrap();
        assert_eq!(
            parsed,
            serde_json::to_value(crate::state_fixtures::settings()).unwrap()
        );

        let doctor = run(&["doctor", "--profile", scratch.path(), "--json"]);
        assert_eq!(doctor.status.code(), Some(0));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&doctor.stdout).unwrap(),
            serde_json::json!({
                "lease":"held", "roots":1, "read_only":false,
                "machine":{"status":"NOT_RUN"}, "credential":{"status":"NOT_RUN"},
                "desktop":{"backend_configured":false, "status":"NOT_RUN"}
            })
        );
        let doctor = run(&["doctor", "--profile", scratch.path()]);
        assert_eq!(doctor.status.code(), Some(0));
        assert_eq!(doctor.stdout, concat!(
            "Lease: held\nMachine identity: NOT_RUN\nApproved roots: 1\n",
            "Secure credentials: NOT_RUN\nDesktop: no backend configured (live capabilities NOT_RUN)\n",
            "Read-only: off\n"
        ).as_bytes());
        let roots = run(&["roots", "list", "--profile", scratch.path()]);
        assert_eq!(roots.status.code(), Some(0));
        assert_eq!(roots.stdout, b"project\t/synthetic/project\n");
        let roots = run(&["roots", "--json", "--profile", scratch.path()]);
        assert_eq!(roots.status.code(), Some(0));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&roots.stdout).unwrap(),
            serde_json::json!([{"name":"project", "path":"/synthetic/project"}])
        );

        let activity = run(&["activity", "--profile", scratch.path()]);
        assert_eq!(activity.status.code(), Some(0));
        assert_eq!(
            activity.stdout,
            concat!(
                "Running:\n",
                "  job-2: running - sleep 1\n",
                "History:\n",
                "  job-1: succeeded - echo hello\n",
            )
            .as_bytes()
        );
        let activity_json = run(&["activity", "list", "--profile", scratch.path(), "--json"]);
        assert_eq!(activity_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&activity_json.stdout).unwrap();
        assert_eq!(
            parsed,
            serde_json::to_value(crate::state_fixtures::activity_list()).unwrap()
        );

        let detail = run(&["activity", "show", "job-1", "--profile", scratch.path()]);
        assert_eq!(detail.status.code(), Some(0));
        assert_eq!(
            detail.stdout,
            concat!(
                "Job: job-1\n",
                "Kind: exec\n",
                "State: succeeded\n",
                "Outcome: succeeded\n",
                "Command: echo hello\n",
                "Output:\n",
                "hello\n",
            )
            .as_bytes()
        );
        let detail_json = run(&[
            "activity",
            "show",
            "job-1",
            "--profile",
            scratch.path(),
            "--json",
        ]);
        assert_eq!(detail_json.status.code(), Some(0));
        let parsed: serde_json::Value = serde_json::from_slice(&detail_json.stdout).unwrap();
        assert_eq!(
            parsed,
            serde_json::to_value(crate::state_fixtures::activity_detail()).unwrap()
        );

        let missing = run(&["activity", "show", "job-9", "--profile", scratch.path()]);
        assert_eq!(missing.status.code(), Some(1));
        assert_eq!(missing.stderr, b"job not found\n");
        let bad = run(&["activity", "bogus", "--profile", scratch.path()]);
        assert_eq!(bad.status.code(), Some(2));
        assert_eq!(
            bad.stderr,
            b"Usage: comgu activity [list|show <id>] [--profile <path>] [--json]\n"
        );

        assert_eq!(
            run(&["stop", "--profile", scratch.path()]).status.code(),
            Some(0)
        );
        assert_eq!(server.join().unwrap(), Ok(()));
    }

    #[test]
    fn start_fails_closed_without_windows_profile_ownership() {
        let scratch = Scratch::new();
        let out = run(&["start", "--profile", scratch.path()]);
        assert_eq!(out.status.code(), Some(78));
        assert!(out.stdout.is_empty());
        assert_eq!(
            out.stderr,
            b"ComGu profile ownership is not available on this platform.\n"
        );
        assert!(!scratch.profile.join("control.token").exists());
    }

    #[test]
    fn profile_and_token_admission_fail_closed() {
        let scratch = Scratch::new();
        let missing = run(&["status", "--profile", scratch.path()]);
        assert_eq!(missing.status.code(), Some(1));
        assert_eq!(missing.stderr, b"ComGu control token refused.\n");

        write_token(&scratch.profile, "not-a-token");
        let bad = run(&["status", "--profile", scratch.path()]);
        assert_eq!(bad.status.code(), Some(1));
        assert_eq!(bad.stderr, b"ComGu control token refused.\n");

        let legacy = scratch.root.join("comgu");
        fs::create_dir_all(&legacy).unwrap();
        let out = run(&["status", "--profile", legacy.to_str().unwrap()]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(out.stderr, b"ComGu profile location refused.\n");

        let other = scratch.root.join("other");
        fs::create_dir_all(&other).unwrap();
        assert_eq!(
            run(&["status", "--profile", other.to_str().unwrap()])
                .status
                .code(),
            Some(1)
        );
        assert_eq!(
            run(&["status", "--profile", "relative\\comgu5"])
                .status
                .code(),
            Some(1)
        );
    }
}
