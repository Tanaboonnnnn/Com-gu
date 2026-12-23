#[test]
fn fixture_binary_is_built_for_exec_tests() {
    let path = env!("CARGO_BIN_EXE_comgu-exec-fixture");
    assert!(
        std::path::Path::new(path).is_file(),
        "fixture binary missing: {path}"
    );
}
