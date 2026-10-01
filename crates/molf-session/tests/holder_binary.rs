#[test]
fn the_holder_binary_is_built_for_the_unit_tests() {
    assert!(std::path::Path::new(env!("CARGO_BIN_EXE_molf-session-hold")).exists());
}
