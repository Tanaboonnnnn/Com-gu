#[test]
fn fixture_binary_is_built_for_terminal_tests() {
    let path = env!("CARGO_BIN_EXE_comgu-terminal-fixture");
    assert!(
        std::path::Path::new(path).is_file(),
        "fixture binary missing: {path}"
    );
}
