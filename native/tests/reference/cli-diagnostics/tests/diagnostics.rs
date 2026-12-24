use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_comgu-v5-dev-diagnostics");
const EXPECTED_HELP: &[u8] = b"Usage: comgu-v5-dev-diagnostics <help|version|capabilities>\n       comgu-v5-dev-diagnostics capabilities [--json]\n\nDeveloper prototype only. No ComGu product runtime.\n";
const EXPECTED_VERSION: &[u8] = b"comgu-v5-dev-diagnostics 0.1.0 (prototype)\n";
const EXPECTED_ERROR: &[u8] =
    b"Unsupported prototype arguments. See comgu-v5-dev-diagnostics --help.\n";

fn invoke(args: &[&str]) -> Output {
    Command::new(BIN)
        .env_clear()
        .args(args)
        .output()
        .expect("launch only the built diagnostic prototype")
}

#[test]
fn usage_aliases_never_start_a_runtime() {
    for args in [&[][..], &["help"], &["--help"], &["-h"]] {
        let output = invoke(args);
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(output.stdout, EXPECTED_HELP);
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn version_aliases_identify_diagnostic_not_legacy_or_production() {
    for command in ["version", "--version", "-v"] {
        let output = invoke(&[command]);
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(output.stdout, EXPECTED_VERSION);
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn capabilities_explicitly_disclaim_runtime_and_verification() {
    let plain = invoke(&["capabilities"]);
    assert_eq!(plain.status.code(), Some(0));
    assert_eq!(
        plain.stdout,
        b"Prototype: developer diagnostics only\nProduct runtime: not present\nProduct capability verification: NOT_RUN\n"
    );
    let json = invoke(&["capabilities", "--json"]);
    assert_eq!(json.status.code(), Some(0));
    assert!(json.stderr.is_empty());
    assert_eq!(
        String::from_utf8(json.stdout).unwrap(),
        concat!(
            "{\"binary\":\"comgu-v5-dev-diagnostics\",\"diagnostics_version\":\"0.1.0\",",
            "\"prototype\":true,\"runtime\":\"not_present\",\"product_verification\":\"NOT_RUN\",",
            "\"reference_product_version\":\"4.1.7\",",
            "\"capabilities\":{\"core\":\"NOT_RUN\",\"mcp\":\"NOT_RUN\",\"files\":\"NOT_RUN\",",
            "\"terminal\":\"NOT_RUN\",\"jobs\":\"NOT_RUN\",\"computer_use\":\"NOT_RUN\",",
            "\"desktop\":\"NOT_RUN\",\"connectors_and_tunnels\":\"NOT_RUN\",",
            "\"profiles_and_migration\":\"NOT_RUN\"}}\n"
        )
    );
}

#[test]
fn unknown_commands_and_options_fail_without_echo_or_runtime() {
    for args in [
        &["start"][..],
        &["status", "--json"],
        &["setup", "--profile", "fictional-route-secret"],
        &["--profile", "fictional-route-secret"],
        &["--json"],
        &["capabilities", "--json", "extra"],
        &["--version", "secret"],
        &["help", "--json"],
    ] {
        let output = invoke(args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, EXPECTED_ERROR);
    }
}

#[cfg(unix)]
#[test]
fn invalid_utf8_is_rejected_without_echo() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let output = Command::new(BIN)
        .env_clear()
        .arg(OsStr::from_bytes(b"\xfffixture"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, EXPECTED_ERROR);
}
