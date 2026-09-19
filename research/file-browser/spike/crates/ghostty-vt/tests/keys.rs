use ghostty_vt::Term;
#[test]
fn cursor_keys_follow_modes_in_the_daemon_engine() {
    let mut term = Term::new(80, 24, 1000);
    assert_eq!(term.encode_key(78, 0, "", 1), b"\x1b[A");
    term.feed(b"\x1b[?1h");
    assert_eq!(term.encode_key(78, 0, "", 1), b"\x1bOA");
}
#[test]
fn control_unicode_and_release_use_the_engine_encoder() {
    let mut term = Term::new(80, 24, 1000);
    assert_eq!(term.encode_key(22, 2, "c", 1), [3]);
    assert_eq!(term.encode_key(0, 0, "я", 1), "я".as_bytes());
    assert!(term.encode_key(20, 0, "a", 0).is_empty());
    term.feed(b"\x1b[>3u");
    assert_eq!(term.encode_key(20, 0, "a", 0), b"\x1b[97;1:3u");
}
