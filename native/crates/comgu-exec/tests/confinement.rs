#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_confinement::ConfinementPolicy;
use comgu_exec::{ExecConfig, ExecManager};
use comgu_files::ApprovedRoots;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use support::*;

fn policy_for(root: &Path) -> ConfinementPolicy {
    #[cfg(target_os = "linux")]
    let policy = {
        let mut policy = ConfinementPolicy::new();
        for candidate in ["/usr", "/lib", "/lib64", "/bin", "/sbin"] {
            let path = std::path::PathBuf::from(candidate);
            if path.exists() {
                policy = policy.read_root(path).unwrap();
            }
        }
        for candidate in [
            "/etc/ld.so.cache",
            "/etc/ld.so.conf",
            "/etc/nsswitch.conf",
            "/etc/passwd",
            "/etc/group",
            "/etc/hosts",
            "/etc/resolv.conf",
            "/etc/ssl/certs",
            "/etc/ca-certificates",
        ] {
            let path = std::path::PathBuf::from(candidate);
            if path.exists() {
                policy = policy.read_root(path).unwrap();
            }
        }
        policy
    };
    #[cfg(not(target_os = "linux"))]
    let policy = ConfinementPolicy::new();
    policy.write_root(root).unwrap()
}

fn manager(roots: Arc<ApprovedRoots>, config: ExecConfig) -> Arc<ExecManager> {
    Arc::new(
        ExecManager::from_owner_proof(roots, FixtureLease::new().proof(), config)
            .expect("exec manager"),
    )
}

fn quote_if_needed(text: &str) -> String {
    if text.contains(char::is_whitespace) {
        format!("\"{text}\"")
    } else {
        text.to_owned()
    }
}

fn command(program: &Path, args: &str) -> String {
    let program = quote_if_needed(&program.display().to_string());
    if args.is_empty() {
        program
    } else {
        format!("{program} {args}")
    }
}

/// Windows PowerShell 5.1 fails to initialize under the write-restricted
/// confinement token (0xC0000142), while cmd.exe and native programs run
/// confined; these tests exercise confinement through cmd on Windows.
fn shell_name() -> &'static str {
    if cfg!(windows) { "cmd" } else { "sh" }
}

#[test]
fn invalid_confinement_policy_is_rejected_at_construction() {
    let scratch = Scratch::new("confinement-invalid");
    let root = scratch.dir("project");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let config = ExecConfig::default().with_confinement(ConfinementPolicy::new());
    let error = ExecManager::from_owner_proof(roots, FixtureLease::new().proof(), config)
        .err()
        .expect("empty policy must be rejected");
    assert_eq!(error, "invalid exec configuration: confinement");
}

#[test]
fn invalid_exec_config_bounds_are_rejected_at_construction() {
    let scratch = Scratch::new("exec-config-bounds");
    let root = scratch.dir("project");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    for (config, expected) in [
        (
            ExecConfig {
                max_sessions: 0,
                ..ExecConfig::default()
            },
            "invalid exec configuration: max_sessions",
        ),
        (
            ExecConfig {
                max_sessions: 65,
                ..ExecConfig::default()
            },
            "invalid exec configuration: max_sessions",
        ),
        (
            ExecConfig {
                output_limit: 4095,
                ..ExecConfig::default()
            },
            "invalid exec configuration: output_limit",
        ),
        (
            ExecConfig {
                output_limit: 4 * 1024 * 1024 + 1,
                ..ExecConfig::default()
            },
            "invalid exec configuration: output_limit",
        ),
    ] {
        let error =
            ExecManager::from_owner_proof(Arc::clone(&roots), FixtureLease::new().proof(), config)
                .err()
                .expect("invalid config must be rejected");
        assert_eq!(error, expected);
    }
    let valid = ExecManager::from_owner_proof(
        roots,
        FixtureLease::new().proof(),
        ExecConfig {
            max_sessions: 1,
            output_limit: 4096,
            ..ExecConfig::default()
        },
    )
    .expect("boundary config is accepted");
    valid.shutdown();
}

#[test]
fn explicit_confinement_policy_is_enforced_and_fails_closed() {
    let scratch = Scratch::new("confinement-explicit");
    let root = scratch.dir("project");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let fixture = fixture_in(&root);

    let policy = policy_for(&root);
    let confined = manager(
        Arc::clone(&roots),
        ExecConfig::default().with_confinement(policy),
    );
    let inside_file = root.join("inside.txt");
    #[cfg(target_os = "macos")]
    {
        let error = confined
            .exec_command(&json!({
                "cmd": command(&fixture, &format!("write {} ok", quote_if_needed(&inside_file.display().to_string()))),
                "shell": shell_name(),
                "workdir": "/project",
            }))
            .expect_err("macOS confinement must fail closed");
        assert!(
            error.contains("the OS confinement mechanism is not supported on this platform"),
            "{error}"
        );
        assert!(!inside_file.exists());
        confined.shutdown();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let outside = scratch.dir("outside");
        let escape_file = outside.join("escape.txt");
        let response = confined
            .exec_command(&json!({
                "cmd": command(&fixture, &format!("write {} ok", quote_if_needed(&inside_file.display().to_string()))),
                "shell": shell_name(),
                "workdir": "/project",
            }))
            .unwrap();
        assert_eq!(response.structured["exit_code"], 0, "{}", response.text);
        assert_eq!(response.structured["confinement"], "enforced");
        assert_eq!(fs::read_to_string(&inside_file).unwrap(), "ok");

        let response = confined
            .exec_command(&json!({
                "cmd": command(&fixture, &format!("write {} no", quote_if_needed(&escape_file.display().to_string()))),
                "shell": shell_name(),
                "workdir": "/project",
            }))
            .unwrap();
        assert_eq!(response.structured["exit_code"], 3, "{}", response.text);
        assert_eq!(response.structured["confinement"], "enforced");
        assert!(!escape_file.exists());

        #[cfg(target_os = "linux")]
        {
            let secret = outside.join("secret.txt");
            fs::write(&secret, "secret").unwrap();
            let response = confined
                .exec_command(&json!({
                    "cmd": command(&fixture, &format!("read {}", quote_if_needed(&secret.display().to_string()))),
                    "shell": shell_name(),
                    "workdir": "/project",
                }))
                .unwrap();
            assert_eq!(response.structured["exit_code"], 3, "{}", response.text);

            let response = confined
                .exec_command(&json!({
                    "cmd": command(&fixture, "socket"),
                    "shell": shell_name(),
                    "workdir": "/project",
                }))
                .unwrap();
            assert_eq!(response.structured["exit_code"], 3, "{}", response.text);
        }
        confined.shutdown();
    }
}

#[test]
fn default_confinement_is_enforced_or_refuses_before_spawn() {
    let scratch = Scratch::new("confinement-default");
    let root = scratch.dir("project");
    let outside = scratch.dir("outside");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let fixture = fixture_in(&root);
    let confined = manager(Arc::clone(&roots), ExecConfig::default());
    let inside_file = root.join("inside.txt");
    let escape_file = outside.join("escape.txt");
    let policy =
        ConfinementPolicy::for_exec_session(std::slice::from_ref(&root), &fixture).unwrap();
    match comgu_confinement::PreparedConfinement::prepare(&policy) {
        Ok(_) => (),
        Err(probe_error) => {
            let error = confined
                .exec_command(&json!({
                    "cmd": command(&fixture, &format!("write \"{}\" ok", inside_file.display())),
                    "workdir": "/project",
                }))
                .expect_err("other confinement prepare errors must fail closed");
            assert!(
                error.contains("the confinement policy could not be enforced")
                    || error.contains("the OS confinement mechanism is not supported"),
                "probe error {probe_error:?}: {error}"
            );
            assert!(!inside_file.exists());
            assert!(!escape_file.exists());
            confined.shutdown();
            return;
        }
    };

    let inside_response = confined
        .exec_command(&json!({
            "cmd": command(&fixture, &format!("write {} ok", quote_if_needed(&inside_file.display().to_string()))),
            "shell": shell_name(),
            "workdir": "/project",
        }))
        .unwrap();
    assert_eq!(
        inside_response.structured["exit_code"], 0,
        "{}",
        inside_response.text
    );
    assert_eq!(fs::read_to_string(&inside_file).unwrap(), "ok");

    let response = confined
        .exec_command(&json!({
            "cmd": command(&fixture, &format!("write {} no", quote_if_needed(&escape_file.display().to_string()))),
            "shell": shell_name(),
            "workdir": "/project",
        }))
        .unwrap();

    assert_eq!(inside_response.structured["confinement"], "enforced");
    assert_eq!(response.structured["confinement"], "enforced");
    assert_eq!(response.structured["exit_code"], 3, "{}", response.text);
    assert!(!escape_file.exists());
    assert!(!response.text.contains("unconfined"), "{}", response.text);
    confined.shutdown();
}

#[test]
fn disabled_confinement_runs_unconfined_and_says_so() {
    let scratch = Scratch::new("confinement-disabled");
    let root = scratch.dir("project");
    let outside = scratch.dir("outside");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let fixture = fixture_binary();
    let unconfined = manager(
        Arc::clone(&roots),
        ExecConfig::default().without_confinement(),
    );
    let outside_file = outside.join("unconfined.txt");
    let response = unconfined
        .exec_command(&json!({
            "cmd": command(&fixture, &format!("write {} ok", quote_if_needed(&outside_file.display().to_string()))),
            "shell": shell_name(),
            "workdir": "/project",
        }))
        .unwrap();
    assert_eq!(response.structured["exit_code"], 0, "{}", response.text);
    assert_eq!(response.structured["confinement"], "disabled");
    assert!(
        response.text.starts_with("Confinement: disabled"),
        "{}",
        response.text
    );
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "ok");
    unconfined.shutdown();
}

#[test]
fn write_stdin_reports_the_session_confinement() {
    let scratch = Scratch::new("confinement-stdin");
    let root = scratch.dir("project");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let fixture = fixture_in(&root);
    let confined = manager(Arc::clone(&roots), ExecConfig::default());
    let started = confined
        .exec_command(&json!({
            "cmd": command(&fixture, "echo"),
            "shell": shell_name(),
            "workdir": "/project",
            "yield_time_ms": 250,
        }))
        .unwrap();
    let session_id = started.structured["session_id"]
        .as_u64()
        .expect("running session");
    let status_handle = started.structured["status_handle"]
        .as_str()
        .expect("status handle");
    let expected = started.structured["confinement"]
        .as_str()
        .expect("confinement field")
        .to_owned();
    let poll = confined
        .write_stdin(&json!({ "session_id": session_id, "yield_time_ms": 250 }))
        .unwrap();
    assert_eq!(poll.structured["confinement"], expected);
    let status = confined
        .write_stdin(&json!({
            "session_id": session_id,
            "mode": "status",
            "status_handle": status_handle,
        }))
        .unwrap();
    assert_eq!(status.structured["confinement"], expected);
    assert!(
        status.text.starts_with("Command status:"),
        "{}",
        status.text
    );
    confined.shutdown();
}

#[cfg(target_os = "linux")]
#[test]
fn default_confinement_runs_common_shell_commands() {
    let scratch = Scratch::new("confinement-shell");
    let root = scratch.dir("project");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let confined = manager(Arc::clone(&roots), ExecConfig::default());
    for cmd in [
        "/bin/sh -c 'echo x >/dev/null'",
        "/bin/sh -c 'head -c 4 /dev/urandom >/dev/null'",
        "/bin/cat /proc/self/status",
    ] {
        let response = confined
            .exec_command(&json!({
                "cmd": cmd,
                "workdir": "/project",
            }))
            .unwrap();
        assert_eq!(
            response.structured["exit_code"], 0,
            "{cmd}: {}",
            response.text
        );
        assert_eq!(response.structured["confinement"], "enforced");
    }
    confined.shutdown();
}

#[cfg(windows)]
#[test]
fn scoped_confinement_reuses_the_profile_capability_sid() {
    let scratch = Scratch::new("confinement-scoped");
    let root = scratch.dir("project");
    let scope = scratch.dir("scope");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let fixture = fixture_in(&root);
    let confined = manager(
        Arc::clone(&roots),
        ExecConfig::default().with_confinement_scope(&scope),
    );
    let first = root.join("first.txt");
    let response = confined
        .exec_command(&json!({
            "cmd": command(&fixture, &format!("write {} ok", quote_if_needed(&first.display().to_string()))),
            "shell": shell_name(),
            "workdir": "/project",
        }))
        .unwrap();
    assert_eq!(response.structured["exit_code"], 0, "{}", response.text);
    assert_eq!(response.structured["confinement"], "enforced");
    assert_eq!(fs::read_to_string(&first).unwrap(), "ok");
    let state_path = scope.join("confinement-capability-v1");
    let state = fs::read_to_string(&state_path).expect("capability state");
    let sid_line = state
        .lines()
        .find(|line| line.starts_with("sid "))
        .expect("sid line");
    let sid_values: Vec<u32> = sid_line
        .split_whitespace()
        .skip(1)
        .map(|value| u32::from_str_radix(value, 16).expect("hex sid"))
        .collect();
    assert_eq!(sid_values.len(), 3);
    let sid = format!(
        "S-1-0-{}-{}-{}",
        sid_values[0], sid_values[1], sid_values[2]
    );
    let acl = String::from_utf8_lossy(
        &std::process::Command::new("icacls")
            .arg(&root)
            .output()
            .expect("run icacls")
            .stdout,
    )
    .into_owned();
    assert_eq!(acl.matches(&sid).count(), 1, "{acl}");
    let second = root.join("second.txt");
    let response = confined
        .exec_command(&json!({
            "cmd": command(&fixture, &format!("write {} ok", quote_if_needed(&second.display().to_string()))),
            "shell": shell_name(),
            "workdir": "/project",
        }))
        .unwrap();
    assert_eq!(response.structured["exit_code"], 0, "{}", response.text);
    assert_eq!(fs::read_to_string(&second).unwrap(), "ok");
    assert_eq!(
        fs::read_to_string(&state_path).unwrap(),
        state,
        "capability state must be stable across sessions"
    );
    let acl = String::from_utf8_lossy(
        &std::process::Command::new("icacls")
            .arg(&root)
            .output()
            .expect("run icacls")
            .stdout,
    )
    .into_owned();
    assert_eq!(
        acl.matches(&sid).count(),
        1,
        "second session must not duplicate the ACE: {acl}"
    );
    confined.shutdown();
}
