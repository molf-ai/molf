//! The engine through the facade, with no pty: bytes are fed straight in, so
//! every test here is about what the engine does, not about a shell.

use super::*;

mod layout {
    //! Every C struct mirrored in this crate and every enum member spelled as
    //! a number, against the engine's own account of itself. The engine
    //! exports its ABI as JSON (`ghostty_type_json`), so this compares with
    //! what was actually linked, not with a header that may have moved on.
    //! A wrong size here does not fail a call: it takes the process (A11).

    use super::*;

    unsafe extern "C" {
        fn ghostty_type_json() -> *const std::os::raw::c_char;
    }

    fn manifest() -> String {
        unsafe { std::ffi::CStr::from_ptr(ghostty_type_json()) }.to_string_lossy().into_owned()
    }

    /// The `{…}` that follows `"key":`. The manifest is compact JSON whose
    /// strings hold no braces, which is all this reader relies on.
    fn object<'a>(json: &'a str, key: &str) -> &'a str {
        let marker = format!("\"{key}\":{{");
        let start = json.find(&marker).unwrap_or_else(|| panic!("{key} is not in the manifest")) + marker.len() - 1;
        let mut depth = 0usize;
        for (at, byte) in json[start..].bytes().enumerate() {
            match byte {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &json[start..start + at + 1];
                    }
                }
                _ => {}
            }
        }
        panic!("unbalanced manifest at {key}");
    }

    fn number(json: &str, key: &str) -> i64 {
        let marker = format!("\"{key}\":");
        let start = json.find(&marker).unwrap_or_else(|| panic!("{key} is not in {json}")) + marker.len();
        let digits: String = json[start..].chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        digits.parse().unwrap_or_else(|_| panic!("{key} is not a number in {json}"))
    }

    #[test]
    fn mirrored_structs_have_the_engines_sizes_and_offsets() {
        let json = manifest();
        let mut sizes = vec![
            ("GhosttyTerminalScrollViewport", std::mem::size_of::<ScrollViewport>()),
            ("GhosttyTerminalScrollViewportValue", std::mem::size_of::<ScrollValue>()),
            ("GhosttyTerminalScrollbar", std::mem::size_of::<RawScrollbar>()),
            ("GhosttyTerminalModeConfig", std::mem::size_of::<ModeConfig>()),
            ("GhosttyString", std::mem::size_of::<BorrowedString>()),
            ("GhosttyTerminalDesktopNotification", std::mem::size_of::<DesktopNotification>()),
            ("GhosttyFormatterScreenExtra", std::mem::size_of::<ScreenExtra>()),
            ("GhosttyFormatterTerminalExtra", std::mem::size_of::<TerminalExtra>()),
            ("GhosttyFormatterTerminalOptions", std::mem::size_of::<FormatterOptions>()),
            ("GhosttyColorRgb", std::mem::size_of::<Rgb>()),
            ("GhosttyBuffer", std::mem::size_of::<Buffer>()),
            ("GhosttyStyleColor", std::mem::size_of::<StyleColor>()),
            ("GhosttyStyle", std::mem::size_of::<Style>()),
        ];
        sizes.extend(grid::layout::sizes());
        sizes.extend(input::layout::sizes());
        for (name, size) in sizes {
            assert_eq!(number(object(&json, name), "size"), size as i64, "size of {name}");
        }

        let mut offsets = vec![
            ("GhosttyTerminalScrollViewport", "value", std::mem::offset_of!(ScrollViewport, value)),
            ("GhosttyTerminalModeConfig", "value", std::mem::offset_of!(ModeConfig, value)),
            ("GhosttyFormatterTerminalOptions", "extra", std::mem::offset_of!(FormatterOptions, extra)),
            ("GhosttyFormatterTerminalOptions", "selection", std::mem::offset_of!(FormatterOptions, selection)),
            ("GhosttyFormatterTerminalExtra", "screen", std::mem::offset_of!(TerminalExtra, screen)),
            ("GhosttyStyle", "bold", std::mem::offset_of!(Style, bold)),
            ("GhosttyStyle", "inverse", std::mem::offset_of!(Style, inverse)),
            ("GhosttyStyle", "invisible", std::mem::offset_of!(Style, invisible)),
            ("GhosttyStyle", "strikethrough", std::mem::offset_of!(Style, strikethrough)),
            ("GhosttyStyle", "underline", std::mem::offset_of!(Style, underline)),
        ];
        offsets.extend(grid::layout::offsets());
        for (name, field, offset) in offsets {
            let fields = object(object(&json, name), "fields");
            assert_eq!(number(object(fields, field), "offset"), offset as i64, "offset of {name}.{field}");
        }
    }

    #[test]
    fn enum_members_spelled_as_numbers_match_the_engine() {
        let json = manifest();
        let mut members = vec![
            ("GhosttyTerminalOption", "USERDATA", OPT_USERDATA),
            ("GhosttyTerminalOption", "WRITE_PTY", OPT_WRITE_PTY),
            ("GhosttyTerminalOption", "BELL", OPT_BELL),
            ("GhosttyTerminalOption", "TITLE_CHANGED", OPT_TITLE_CHANGED),
            ("GhosttyTerminalOption", "PWD_CHANGED", OPT_PWD_CHANGED),
            ("GhosttyTerminalOption", "COLOR_FOREGROUND", OPT_COLOR_FOREGROUND),
            ("GhosttyTerminalOption", "COLOR_BACKGROUND", OPT_COLOR_BACKGROUND),
            ("GhosttyTerminalOption", "COLOR_PALETTE", OPT_COLOR_PALETTE),
            ("GhosttyTerminalOption", "SCROLLBACK_MAX_LINES", OPT_SCROLLBACK_MAX_LINES),
            ("GhosttyTerminalOption", "SCROLLBACK_MAX_BYTES", OPT_SCROLLBACK_MAX_BYTES),
            ("GhosttyTerminalOption", "DESKTOP_NOTIFICATION", OPT_DESKTOP_NOTIFICATION),
            ("GhosttyTerminalOption", "CONTINUATION_MAX_BYTES", OPT_CONTINUATION_MAX_BYTES),
            ("GhosttyTerminalData", "COLS", DATA_COLS),
            ("GhosttyTerminalData", "ROWS", DATA_ROWS),
            ("GhosttyTerminalData", "ACTIVE_SCREEN", DATA_ACTIVE_SCREEN),
            ("GhosttyTerminalData", "KITTY_KEYBOARD_FLAGS", DATA_KITTY_KEYBOARD_FLAGS),
            ("GhosttyTerminalData", "SCROLLBAR", DATA_SCROLLBAR),
            ("GhosttyTerminalData", "MOUSE_TRACKING", DATA_MOUSE_TRACKING),
            ("GhosttyTerminalData", "TITLE", DATA_TITLE),
            ("GhosttyTerminalData", "PWD", DATA_PWD),
            ("GhosttyTerminalData", "TOTAL_ROWS", DATA_TOTAL_ROWS),
            ("GhosttyTerminalData", "SCROLLBACK_ROWS", DATA_SCROLLBACK_ROWS),
            ("GhosttyTerminalData", "COLOR_PALETTE_DEFAULT", DATA_COLOR_PALETTE_DEFAULT),
            ("GhosttyTerminalData", "MODE", DATA_MODE),
            ("GhosttyTerminalData", "VT_GROUND", DATA_VT_GROUND),
            ("GhosttyTerminalData", "CURSOR_AT_PROMPT", DATA_CURSOR_AT_PROMPT),
            ("GhosttyTerminalScrollViewportTag", "TOP", SCROLL_TOP),
            ("GhosttyTerminalScrollViewportTag", "BOTTOM", SCROLL_BOTTOM),
            ("GhosttyTerminalScrollViewportTag", "DELTA", SCROLL_DELTA),
            ("GhosttyTerminalScrollViewportTag", "ROW", SCROLL_ROW),
            ("GhosttyRenderStateData", "ROW_ITERATOR", RS_DATA_ROW_ITERATOR),
            ("GhosttyRenderStateData", "COLOR_BACKGROUND", RS_DATA_COLOR_BACKGROUND),
            ("GhosttyRenderStateData", "COLOR_FOREGROUND", RS_DATA_COLOR_FOREGROUND),
            ("GhosttyRenderStateData", "CURSOR_VISUAL_STYLE", RS_DATA_CURSOR_VISUAL_STYLE),
            ("GhosttyRenderStateData", "CURSOR_VISIBLE", RS_DATA_CURSOR_VISIBLE),
            ("GhosttyRenderStateData", "CURSOR_BLINKING", RS_DATA_CURSOR_BLINKING),
            ("GhosttyRenderStateData", "CURSOR_VIEWPORT_HAS_VALUE", RS_DATA_CURSOR_VIEWPORT_HAS_VALUE),
            ("GhosttyRenderStateData", "CURSOR_VIEWPORT_X", RS_DATA_CURSOR_VIEWPORT_X),
            ("GhosttyRenderStateData", "CURSOR_VIEWPORT_Y", RS_DATA_CURSOR_VIEWPORT_Y),
            ("GhosttyRenderStateCursorVisualStyle", "BAR", CURSOR_STYLE_BAR),
            ("GhosttyRenderStateCursorVisualStyle", "UNDERLINE", CURSOR_STYLE_UNDERLINE),
            ("GhosttyRenderStateRowData", "CELLS", ROW_DATA_CELLS),
            ("GhosttyRenderStateRowCellsData", "RAW", CELLS_DATA_RAW),
            ("GhosttyRenderStateRowCellsData", "STYLE", CELLS_DATA_STYLE),
            ("GhosttyRenderStateRowCellsData", "BG_COLOR", CELLS_DATA_BG_COLOR),
            ("GhosttyRenderStateRowCellsData", "FG_COLOR", CELLS_DATA_FG_COLOR),
            ("GhosttyRenderStateRowCellsData", "HAS_STYLING", CELLS_DATA_HAS_STYLING),
            ("GhosttyRenderStateRowCellsData", "GRAPHEMES_UTF8", CELLS_DATA_GRAPHEMES_UTF8),
            ("GhosttyResult", "OUT_OF_SPACE", OUT_OF_SPACE),
        ];
        members.extend(grid::layout::enum_values());
        members.extend(input::layout::enum_values());
        for (name, member, value) in members {
            let values = object(object(&json, name), "values");
            assert_eq!(number(values, member), value as i64, "{name}.{member}");
        }
    }

    #[test]
    fn the_scroll_structures_match_the_engine_header() {
        Term::assert_scroll_abi();
    }
}

fn term() -> Term {
    Term::new(80, 24, 1000)
}

fn frame_of(term: &Term) -> Frame {
    let mut renderer = Renderer::new();
    renderer.update(term);
    renderer.frame()
}

fn text_of(frame: &Frame) -> Vec<String> {
    frame
        .rows
        .iter()
        .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
        .collect()
}

mod keys {
    use super::*;
    use crate::mods::{ALT, CTRL, SHIFT};

    fn press(term: &mut Term, key: &str, mods: u8, text: Option<&str>) -> String {
        let bytes = term.encode_key(&KeyEvent { key, mods, text, action: KeyAction::Press });
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn control_letters_are_c0_bytes() {
        let mut term = term();
        assert_eq!(press(&mut term, "c", CTRL, None), "\x03");
        assert_eq!(press(&mut term, "d", CTRL, None), "\x04");
        assert_eq!(press(&mut term, "z", CTRL, None), "\x1a");
        assert_eq!(press(&mut term, "space", CTRL, None), "\x00");
        assert_eq!(press(&mut term, "c", CTRL | ALT, None), "\x1b\x03");
    }

    #[test]
    fn named_keys_in_the_legacy_protocol() {
        let mut term = term();
        for (key, expected) in [
            ("enter", "\r"),
            ("tab", "\t"),
            ("backspace", "\x7f"),
            ("escape", "\x1b"),
            ("space", " "),
            ("up", "\x1b[A"),
            ("down", "\x1b[B"),
            ("right", "\x1b[C"),
            ("left", "\x1b[D"),
            ("home", "\x1b[H"),
            ("end", "\x1b[F"),
            ("insert", "\x1b[2~"),
            ("delete", "\x1b[3~"),
            ("pageup", "\x1b[5~"),
            ("pagedown", "\x1b[6~"),
            ("f1", "\x1bOP"),
            ("f4", "\x1bOS"),
            ("f5", "\x1b[15~"),
            ("f12", "\x1b[24~"),
        ] {
            assert_eq!(press(&mut term, key, 0, None), expected, "{key}");
        }
        assert_eq!(press(&mut term, "tab", SHIFT, None), "\x1b[Z");
        assert_eq!(press(&mut term, "up", CTRL, None), "\x1b[1;5A");
        assert_eq!(press(&mut term, "f5", SHIFT, None), "\x1b[15;2~");
    }

    #[test]
    fn arrows_follow_application_cursor_mode() {
        let mut term = term();
        assert_eq!(press(&mut term, "up", 0, None), "\x1b[A");
        term.feed(b"\x1b[?1h");
        assert_eq!(press(&mut term, "up", 0, None), "\x1bOA");
        term.feed(b"\x1b[?1l");
        assert_eq!(press(&mut term, "up", 0, None), "\x1b[A");
    }

    #[test]
    fn text_is_typed_as_the_layout_produced_it() {
        let mut term = term();
        assert_eq!(press(&mut term, "a", 0, Some("a")), "a");
        assert_eq!(press(&mut term, "a", SHIFT, Some("A")), "A");
        assert_eq!(press(&mut term, ":", 0, Some(":")), ":");
        assert_eq!(press(&mut term, "1", 0, Some("1")), "1");
        // A Russian layout: GPUI names the key by its US position and carries
        // what it types in `key_char`.
        assert_eq!(press(&mut term, "z", 0, Some("я")), "я");
        assert_eq!(press(&mut term, "z", SHIFT, Some("Я")), "Я");
        assert_eq!(press(&mut term, "z", CTRL, Some("я")), "\x1a", "ctrl works whatever the layout");
        // Text with no key at all, which is how committed IME text looks.
        assert_eq!(press(&mut term, "", 0, Some("日本語")), "日本語");
    }

    #[test]
    fn alt_is_an_escape_prefix() {
        let mut term = term();
        assert_eq!(press(&mut term, "a", ALT, Some("a")), "\x1ba");
        assert_eq!(press(&mut term, "a", ALT, None), "\x1ba");
        assert_eq!(press(&mut term, "enter", ALT, None), "\x1b\r");
        assert_eq!(press(&mut term, "backspace", ALT, None), "\x1b\x7f");
    }

    #[test]
    fn a_program_that_asked_for_nothing_gets_no_csi_u() {
        let mut term = term();
        assert_eq!(press(&mut term, "t", CTRL | SHIFT, None), "\x14");
        assert_eq!(press(&mut term, "t", CTRL | SHIFT, Some("T")), "\x14");
        // The three letters whose control codes have names of their own.
        assert_eq!(press(&mut term, "i", CTRL, None), "\t");
        assert_eq!(press(&mut term, "m", CTRL, None), "\r");
        assert_eq!(press(&mut term, "[", CTRL, None), "\x1b");
        assert_eq!(press(&mut term, "[", CTRL | ALT, None), "\x1b\x1b");
        assert_eq!(press(&mut term, "_", CTRL, Some("_")), "\x1f");
    }

    #[test]
    fn a_kitty_keyboard_program_tells_the_keys_apart() {
        let mut term = term();
        // What a legacy program gets for these is ambiguous or nothing new.
        assert_eq!(press(&mut term, "enter", ALT, None), "\x1b\r");

        term.feed(b"\x1b[>1u");
        assert_eq!(press(&mut term, ";", CTRL, None), "\x1b[59;5u");
        assert_eq!(press(&mut term, "enter", ALT, None), "\x1b[13;3u");
        assert_eq!(press(&mut term, "t", CTRL | SHIFT, None), "\x1b[116;6u");
        assert_eq!(press(&mut term, "i", CTRL, None), "\x1b[105;5u");
        assert_eq!(press(&mut term, "escape", 0, None), "\x1b[27u");
        assert_eq!(press(&mut term, ":", CTRL, Some(":")), "\x1b[59;6u", "the unshifted key, with shift");
        // Plain typing is still plain.
        assert_eq!(press(&mut term, "a", 0, Some("a")), "a");
        assert_eq!(press(&mut term, "a", SHIFT, Some("A")), "A");
        assert_eq!(press(&mut term, "enter", 0, None), "\r");

        // Popping the flags brings the legacy encoding back.
        term.feed(b"\x1b[<u");
        assert_eq!(press(&mut term, "enter", ALT, None), "\x1b\r");
    }

    #[test]
    fn modify_other_keys_is_honoured() {
        let mut term = term();
        term.feed(b"\x1b[>4;2m");
        assert_eq!(press(&mut term, "t", CTRL | SHIFT, None), "\x1b[27;6;84~");
    }

    #[test]
    fn a_release_is_silent_unless_the_program_asked_for_events() {
        let mut term = term();
        let release = |term: &mut Term, key: &str| {
            term.encode_key(&KeyEvent { key, mods: 0, text: None, action: KeyAction::Release })
        };
        assert!(release(&mut term, "a").is_empty());
        assert!(release(&mut term, "up").is_empty());
        term.feed(b"\x1b[>1u");
        assert!(release(&mut term, "a").is_empty(), "disambiguate alone reports no events");

        // Disambiguate + report events + report all keys as escape codes.
        term.feed(b"\x1b[=11u");
        assert_eq!(String::from_utf8_lossy(&release(&mut term, "a")), "\x1b[97;1:3u");
        let repeat = term.encode_key(&KeyEvent { key: "a", mods: 0, text: Some("a"), action: KeyAction::Repeat });
        assert_eq!(String::from_utf8_lossy(&repeat), "\x1b[97;1:2u");
    }

    #[test]
    fn an_unknown_key_without_text_sends_nothing() {
        let mut term = term();
        assert_eq!(press(&mut term, "audiovolumeup", 0, None), "");
        assert_eq!(press(&mut term, "f99", 0, None), "");
    }
}

mod mouse {
    use super::*;

    fn event(action: MouseAction, button: MouseButton, col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            action,
            button,
            mods: 0,
            x: col as f32 * 8.0 + 3.0,
            y: row as f32 * 16.0 + 5.0,
            cell_width: 8.0,
            cell_height: 16.0,
        }
    }

    fn encode(term: &mut Term, event: MouseEvent) -> String {
        String::from_utf8_lossy(&term.encode_mouse(&event)).into_owned()
    }

    #[test]
    fn nothing_is_reported_until_a_program_asks() {
        let mut term = term();
        assert!(!term.mouse_reporting());
        assert_eq!(encode(&mut term, event(MouseAction::Press, MouseButton::Left, 2, 1)), "");

        term.feed(b"\x1b[?1000h\x1b[?1006h");
        assert!(term.mouse_reporting());
        assert_eq!(encode(&mut term, event(MouseAction::Press, MouseButton::Left, 2, 1)), "\x1b[<0;3;2M");
        assert_eq!(encode(&mut term, event(MouseAction::Release, MouseButton::Left, 2, 1)), "\x1b[<0;3;2m");
        assert_eq!(encode(&mut term, event(MouseAction::Press, MouseButton::Right, 0, 0)), "\x1b[<2;1;1M");
        assert_eq!(encode(&mut term, event(MouseAction::Press, MouseButton::Middle, 0, 0)), "\x1b[<1;1;1M");
        assert_eq!(encode(&mut term, event(MouseAction::Press, MouseButton::WheelUp, 4, 4)), "\x1b[<64;5;5M");
        assert_eq!(encode(&mut term, event(MouseAction::Press, MouseButton::WheelDown, 4, 4)), "\x1b[<65;5;5M");
        // Mode 1000 has no motion.
        assert_eq!(encode(&mut term, event(MouseAction::Motion, MouseButton::None, 5, 5)), "");

        term.feed(b"\x1b[?1000l");
        assert!(!term.mouse_reporting());
        assert_eq!(encode(&mut term, event(MouseAction::Press, MouseButton::Left, 2, 1)), "");
    }

    #[test]
    fn motion_is_reported_once_per_cell() {
        let mut term = term();
        term.feed(b"\x1b[?1003h\x1b[?1006h");
        assert_eq!(encode(&mut term, event(MouseAction::Motion, MouseButton::None, 5, 5)), "\x1b[<35;6;6M");
        let mut same_cell = event(MouseAction::Motion, MouseButton::None, 5, 5);
        same_cell.x += 2.0;
        assert_eq!(encode(&mut term, same_cell), "");
        assert_eq!(encode(&mut term, event(MouseAction::Motion, MouseButton::Left, 6, 5)), "\x1b[<32;7;6M");
    }

    #[test]
    fn modifiers_and_the_legacy_format() {
        let mut term = term();
        term.feed(b"\x1b[?1000h");
        let mut click = event(MouseAction::Press, MouseButton::Left, 0, 0);
        click.mods = mods::CTRL;
        assert_eq!(term.encode_mouse(&click), b"\x1b[M\x30\x21\x21");
    }
}

mod paste_and_focus {
    use super::*;

    #[test]
    fn a_paste_is_bracketed_only_for_a_program_that_enabled_it() {
        let mut term = term();
        assert_eq!(term.encode_paste(b"ls\necho hi"), b"ls\recho hi");

        term.feed(b"\x1b[?2004h");
        assert_eq!(term.encode_paste(b"ls\necho hi"), b"\x1b[200~ls\necho hi\x1b[201~");
        // The end marker inside the paste would let the rest run as typed.
        let hostile = term.encode_paste(b"a\x1b[201~rm -rf");
        assert!(hostile.starts_with(b"\x1b[200~") && hostile.ends_with(b"\x1b[201~"));
        assert_eq!(hostile.windows(6).filter(|w| w == b"\x1b[201~").count(), 1, "{hostile:?}");

        term.feed(b"\x1b[?2004l");
        assert_eq!(term.encode_paste("привет".as_bytes()), "привет".as_bytes());
        assert_eq!(term.encode_paste(b""), b"");
    }

    #[test]
    fn a_large_paste_comes_back_whole() {
        let mut term = term();
        term.feed(b"\x1b[?2004h");
        let data = vec![b'x'; 3 * 1024 * 1024];
        let out = term.encode_paste(&data);
        assert_eq!(out.len(), data.len() + 12);
    }

    #[test]
    fn focus_is_reported_only_to_a_program_that_asked() {
        let mut term = term();
        assert_eq!(term.encode_focus(true), b"");
        term.feed(b"\x1b[?1004h");
        assert_eq!(term.encode_focus(true), b"\x1b[I");
        assert_eq!(term.encode_focus(false), b"\x1b[O");
    }
}

mod frames {
    use super::*;

    #[test]
    fn runs_carry_attributes_and_split_where_they_change() {
        let mut term = term();
        term.feed(b"plain \x1b[1mbold\x1b[0m \x1b[3;4mitalic-underline\x1b[0m \x1b[9;2mstruck-faint\x1b[0m");
        let frame = frame_of(&term);
        let find = |text: &str| {
            frame.rows[0].iter().find(|span| span.text.contains(text)).unwrap_or_else(|| panic!("{text}")).clone()
        };
        assert_eq!(find("plain").attrs, 0);
        assert_eq!(find("bold").attrs, attrs::BOLD);
        assert_eq!(find("bold").text, "bold", "the run ends where the attribute does");
        assert_eq!(find("italic-underline").attrs, attrs::ITALIC | attrs::UNDERLINE);
        assert_eq!(find("struck-faint").attrs, attrs::STRIKETHROUGH | attrs::FAINT);
    }

    #[test]
    fn inverse_arrives_as_colours() {
        let mut term = term();
        term.set_default_colors(Rgb { r: 200, g: 200, b: 200 }, Rgb { r: 10, g: 10, b: 10 });
        term.feed(b"\x1b[7minv\x1b[0m \x1b[7;38;2;1;2;3;48;2;4;5;6mboth\x1b[0m \x1b[8;48;2;9;9;9mhid\x1b[0m");
        let frame = frame_of(&term);
        let find = |text: &str| frame.rows[0].iter().find(|span| span.text == text).unwrap().clone();
        let inv = find("inv");
        assert_eq!(inv.fg, Some(Rgb { r: 10, g: 10, b: 10 }));
        assert_eq!(inv.bg, Some(Rgb { r: 200, g: 200, b: 200 }));
        let both = find("both");
        assert_eq!(both.fg, Some(Rgb { r: 4, g: 5, b: 6 }));
        assert_eq!(both.bg, Some(Rgb { r: 1, g: 2, b: 3 }));
        let hid = find("hid");
        assert_eq!(hid.fg, hid.bg, "invisible text is its own background");
    }

    #[test]
    fn a_wide_character_is_one_piece_of_text_and_no_space_follows_it() {
        let mut term = Term::new(10, 4, 100);
        term.feed("日本語ab\r\n".as_bytes());
        term.feed("\x1b[44m日\x1b[0m\r\n".as_bytes());
        // Nine columns taken, and the wide character that does not fit the
        // tenth leaves a spacer there and goes to the next row.
        term.feed("123456789日".as_bytes());
        let frame = frame_of(&term);

        let row: String = frame.rows[0].iter().map(|span| span.text.as_str()).collect();
        assert_eq!(row.trim_end(), "日本語ab");
        assert!(row.starts_with("日本語ab") && row["日本語ab".len()..].chars().all(|c| c == ' '), "{row:?}");
        assert_eq!(row.chars().count(), 3 + 2 + 2, "six columns of glyphs, two letters, two blanks: {row:?}");

        // The tail carries the glyph's background; skipped, it must not
        // leave a second run behind.
        let blue: Vec<&Span> = frame.rows[1].iter().filter(|span| span.bg.is_some()).collect();
        assert_eq!(blue.len(), 1, "{:?}", frame.rows[1]);
        assert_eq!(blue[0].text, "日");

        let broken: String = frame.rows[2].iter().map(|span| span.text.as_str()).collect();
        assert_eq!(broken, "123456789", "the spacer at the end of the row is not text either");
        assert!(text_of(&frame)[3].starts_with('日'));
    }

    #[test]
    fn hyperlinks_come_with_the_run() {
        let mut term = term();
        term.feed(b"go \x1b]8;;https://example.com/a\x1b\\here\x1b]8;;\x1b\\ or \x1b]8;id=1;https://example.com/b\x07there\x1b]8;;\x07.");
        let frame = frame_of(&term);
        let links: Vec<(String, Option<String>)> =
            frame.rows[0].iter().map(|span| (span.text.trim().to_string(), span.link.clone())).collect();
        assert!(links.contains(&("here".into(), Some("https://example.com/a".into()))), "{links:?}");
        assert!(links.contains(&("there".into(), Some("https://example.com/b".into()))), "{links:?}");
        assert!(links.iter().any(|(text, link)| text == "go" && link.is_none()), "{links:?}");
    }

    #[test]
    fn the_cursor_has_a_shape() {
        let mut term = term();
        let frame = frame_of(&term);
        assert_eq!((frame.cursor, frame.cursor_shape, frame.cursor_blink), (Some((0, 0)), CursorShape::Block, false));

        term.feed(b"ab\x1b[5 q");
        let frame = frame_of(&term);
        assert_eq!((frame.cursor, frame.cursor_shape, frame.cursor_blink), (Some((2, 0)), CursorShape::Bar, true));

        term.feed(b"\x1b[4 q");
        let frame = frame_of(&term);
        assert_eq!((frame.cursor_shape, frame.cursor_blink), (CursorShape::Underline, false));

        term.feed(b"\x1b[?25l");
        assert_eq!(frame_of(&term).cursor, None);
    }

    #[test]
    fn the_ansi_colours_are_the_theme() {
        let mut term = term();
        let mut ansi = [Rgb::default(); 16];
        for (i, colour) in ansi.iter_mut().enumerate() {
            *colour = Rgb { r: i as u8, g: 100, b: 200 };
        }
        term.set_palette(ansi);
        term.feed(b"\x1b[31mred\x1b[0m \x1b[94mbright\x1b[0m \x1b[38;5;196mcube\x1b[0m");
        let frame = frame_of(&term);
        let find = |text: &str| frame.rows[0].iter().find(|span| span.text == text).unwrap().clone();
        assert_eq!(find("red").fg, Some(ansi[1]));
        assert_eq!(find("bright").fg, Some(ansi[12]));
        assert_eq!(find("cube").fg, Some(Rgb { r: 255, g: 0, b: 0 }), "the cube is not the theme's to change");
    }
}

mod grid_access {
    use super::*;

    /// `count` numbered lines, the cursor left on the line after the last.
    fn numbered(term: &mut Term, count: u32) {
        for n in 1..=count {
            term.feed(format!("line {n}\r\n").as_bytes());
        }
    }

    #[test]
    fn a_range_is_read_across_history_in_scrollbar_rows() {
        let mut term = Term::new(40, 10, 1000);
        numbered(&mut term, 100);
        let bar = term.scrollbar();
        assert_eq!(bar.total, 101);
        assert_eq!(term.read_text(Pos { row: 0, col: 0 }, Pos { row: 0, col: 39 }).as_deref(), Some("line 1"));
        assert_eq!(
            term.read_text(Pos { row: 49, col: 5 }, Pos { row: 51, col: 3 }).as_deref(),
            Some("50\nline 51\nline")
        );
        // Either order, and a column past the edge is the end of the row.
        assert_eq!(
            term.read_text(Pos { row: 51, col: 3 }, Pos { row: 49, col: 5 }).as_deref(),
            Some("50\nline 51\nline")
        );
        assert_eq!(term.read_text(Pos { row: 99, col: 0 }, Pos { row: 99, col: 500 }).as_deref(), Some("line 100"));
        assert_eq!(term.read_text(Pos { row: 0, col: 0 }, Pos { row: 101, col: 0 }), None);
        assert_eq!(term.read_text(Pos { row: 5000, col: 0 }, Pos { row: 5001, col: 0 }), None);
    }

    #[test]
    fn a_soft_wrapped_line_is_read_as_one_line() {
        let mut term = Term::new(20, 10, 1000);
        let long = "abcdefghij".repeat(5);
        term.feed(format!("{long}   \r\nshort   \r\n").as_bytes());
        let text = term.read_text(Pos { row: 0, col: 0 }, Pos { row: 3, col: 19 }).unwrap();
        assert_eq!(text, format!("{long}\nshort"), "no newline where the edge was, no trailing blanks");
    }

    #[test]
    fn search_walks_matches_in_both_directions_and_wraps() {
        let mut term = Term::new(40, 10, 10_000);
        numbered(&mut term, 5000);
        term.feed(b"\x1b[31mNeedle\x1b[0m in the middle\r\n");
        numbered(&mut term, 3000);
        term.feed(b"needle at the end");

        // A first search looks backwards from what is on screen.
        let first = term.search("needle", SearchAnchor::Viewport, Direction::Backward).expect("a match");
        assert_eq!((first.pos.row, first.col, first.len), (8001, 0, 6));
        assert!(term.scrollbar().at_bottom(), "a visible match moves nothing");
        assert_eq!(first.row, 9);

        let previous = term.search("needle", SearchAnchor::Past(first.pos), Direction::Backward).expect("previous");
        assert_eq!((previous.pos.row, previous.col, previous.len), (5000, 0, 6));
        let bar = term.scrollbar();
        assert!(!bar.at_bottom());
        assert_eq!(previous.row as u64, 5000 - bar.offset, "the viewport row is where the scroll left it");
        let shown = text_of(&frame_of(&term));
        assert_eq!(shown[previous.row as usize], "Needle in the middle");

        // Backwards again wraps around to the newest.
        let wrapped = term.search("needle", SearchAnchor::Past(previous.pos), Direction::Backward).expect("wrap");
        assert_eq!(wrapped.pos, first.pos);
        // And forwards from the newest wraps to the oldest.
        let forward = term.search("needle", SearchAnchor::Past(wrapped.pos), Direction::Forward).expect("forward");
        assert_eq!(forward.pos, previous.pos);

        // One more letter keeps the match it is standing on.
        let narrowed = term.search("needle in", SearchAnchor::At(forward.pos), Direction::Backward).expect("narrowed");
        assert_eq!((narrowed.pos, narrowed.len), (forward.pos, 9));

        assert_eq!(term.search("no such thing", SearchAnchor::Viewport, Direction::Backward), None);
        assert_eq!(term.search("", SearchAnchor::Viewport, Direction::Backward), None);
    }

    #[test]
    fn search_sees_through_case_wraps_and_wide_characters() {
        let mut term = Term::new(10, 10, 1000);
        // Ten columns: each of these lines is eleven cells or more, so each
        // takes two rows.
        term.feed("Привет, МИР\r\n".as_bytes());
        term.feed("日本語 text\r\n".as_bytes());
        term.feed(b"0123456wrapped word\r\n");

        let cyrillic = term.search("привет, мир", SearchAnchor::Viewport, Direction::Forward).expect("cyrillic");
        assert_eq!((cyrillic.pos, cyrillic.len), (Pos { row: 0, col: 0 }, 11));

        // Three wide characters are six cells; the match starts after them.
        let wide = term.search("TEXT", SearchAnchor::Viewport, Direction::Forward).expect("after wide");
        assert_eq!((wide.pos, wide.len), (Pos { row: 2, col: 7 }, 4));
        let kanji = term.search("本語", SearchAnchor::Viewport, Direction::Forward).expect("wide itself");
        assert_eq!((kanji.pos, kanji.len), (Pos { row: 2, col: 2 }, 4));

        // "wrapped" is broken by the right edge after "wra".
        let broken = term.search("wrapped", SearchAnchor::Viewport, Direction::Forward).expect("over the wrap");
        assert_eq!((broken.pos, broken.len), (Pos { row: 4, col: 7 }, 7));
    }

    #[test]
    fn several_matches_in_one_line_are_visited_in_order() {
        let mut term = Term::new(40, 5, 100);
        term.feed(b"ab ab ab");
        let first = term.search("ab", SearchAnchor::Viewport, Direction::Forward).unwrap();
        let second = term.search("ab", SearchAnchor::Past(first.pos), Direction::Forward).unwrap();
        let third = term.search("ab", SearchAnchor::Past(second.pos), Direction::Forward).unwrap();
        let again = term.search("ab", SearchAnchor::Past(third.pos), Direction::Forward).unwrap();
        assert_eq!([first.col, second.col, third.col, again.col], [0, 3, 6, 0]);
        let back = term.search("ab", SearchAnchor::Past(first.pos), Direction::Backward).unwrap();
        assert_eq!(back.col, 6);
    }

    #[test]
    fn the_revision_moves_when_row_numbers_stop_meaning_what_they_meant() {
        let mut term = Term::new(40, 10, 1000);
        let start = term.history_revision();
        numbered(&mut term, 500);
        assert_eq!(term.history_revision(), start, "history that only grows renumbers nothing");

        term.resize(30, 10);
        let resized = term.history_revision();
        assert!(resized > start, "a reflow renumbers");

        term.feed(b"\x1b[?1049h");
        let alternate = term.history_revision();
        assert!(alternate > resized, "the alternate screen is another grid");
        term.feed(b"\x1b[?1049l");
        let back = term.history_revision();
        assert!(back > alternate);

        assert!(term.scrollback_rows() > 0);
        term.clear_scrollback();
        assert_eq!(term.scrollback_rows(), 0);
        assert!(term.history_revision() > back, "a cleared scrollback renumbers");
    }

    #[test]
    fn a_program_clearing_its_own_scrollback_renumbers() {
        let mut term = Term::new(40, 10, 1000);
        numbered(&mut term, 100);
        let before = term.history_revision();
        // What `clear` sends, followed by more output in the same write.
        term.feed(b"\x1b[H\x1b[2J\x1b[3Jfresh\r\n");
        assert_eq!(term.scrollback_rows(), 0);
        assert!(term.history_revision() > before);
    }

    /// A full-screen program scrolls regions and deletes lines all the time.
    /// None of that renumbers anything, and a revision that moved with it
    /// would drop every selection made over such a program.
    #[test]
    fn scrolling_inside_the_screen_is_not_a_renumbering() {
        let mut term = Term::new(40, 10, 1000);
        numbered(&mut term, 30);
        let before = term.history_revision();
        for sequence in [
            &b"\x1b[H\x1b[M"[..],       // delete the top line
            b"\x1b[H\x1b[L",            // insert one there
            b"\x1b[3S",                  // scroll the screen up
            b"\x1b[2T",                  // and down
            b"\x1b[1;5r\x1b[5;1H\n\n\n", // a region, scrolled by line feeds
            b"\x1b[r\x1b[H\x1bM",       // reverse index at the top
            b"\x1b[2J",                  // erase the screen
        ] {
            term.feed(sequence);
            assert_eq!(term.history_revision(), before, "after {:?}", String::from_utf8_lossy(sequence));
        }

        term.feed(b"\x1b[?1049h");
        let alternate = term.history_revision();
        for sequence in [&b"\x1b[H\x1b[M"[..], b"\x1b[3S", b"\x1b[1;5r\x1b[5;1H\n\n\n", b"\x1b[2J"] {
            term.feed(sequence);
            assert_eq!(term.history_revision(), alternate, "after {:?}", String::from_utf8_lossy(sequence));
        }
    }

    #[test]
    fn the_revision_moves_when_old_history_is_evicted() {
        let mut term = Term::new(40, 10, 200);
        numbered(&mut term, 150);
        let before = term.history_revision();
        let first = term.read_text(Pos { row: 0, col: 0 }, Pos { row: 0, col: 39 }).unwrap();
        assert_eq!(first, "line 1");

        // The engine evicts by page, so push well past the limit.
        let mut evicted = false;
        for n in 0..5000 {
            term.feed(format!("more {n}\r\n").as_bytes());
            let top = term.read_text(Pos { row: 0, col: 0 }, Pos { row: 0, col: 39 }).unwrap();
            if top != first {
                evicted = true;
                assert!(term.history_revision() > before, "row 0 became {top:?} and nobody was told");
                break;
            }
        }
        assert!(evicted, "the scrollback limit never evicted anything");
    }

    #[test]
    fn a_clear_in_the_middle_of_a_sequence_waits_for_its_end() {
        let mut term = Term::new(40, 5, 1000);
        numbered(&mut term, 50);
        // An OSC title, cut before its terminator.
        term.feed(b"\x1b]0;half a ti");
        term.clear_scrollback();
        assert!(term.scrollback_rows() > 0, "nothing may be written into the program's sequence");
        term.feed(b"tle\x07");
        assert_eq!(term.title(), "half a title");
        assert_eq!(term.scrollback_rows(), 0);
    }

    #[test]
    fn the_content_dump_repaints_without_carrying_the_terminal_state() {
        let mut old = Term::new(20, 6, 1000);
        numbered(&mut old, 30);
        old.feed(b"\x1b[1;32mgreen bold\x1b[0m\r\n");
        old.feed("abcdefghij".repeat(5).as_bytes());
        old.feed(b"\r\n\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\r\n");
        // Everything a dying program may leave behind: the alternate screen,
        // the mouse, bracketed paste, application cursor keys, kitty keyboard
        // flags, a hidden cursor, a scroll region, and half a sequence.
        old.feed(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1h\x1b[>1u\x1b[?25l\x1b[2;4rALT SCREEN\x1b]0;unfini");

        let dump = old.dump_content_vt();
        let mut new = Term::new(20, 6, 1000);
        new.feed(&dump);

        assert!(!new.mouse_reporting());
        assert_eq!(new.encode_paste(b"x"), b"x", "bracketed paste is not inherited");
        assert_eq!(new.encode_key(&KeyEvent { key: "up", mods: 0, text: None, action: KeyAction::Press }), b"\x1b[A");
        assert_eq!(
            new.encode_key(&KeyEvent { key: "enter", mods: mods::ALT, text: None, action: KeyAction::Press }),
            b"\x1b\r",
            "kitty keyboard flags are not inherited"
        );
        assert!(frame_of(&new).cursor.is_some(), "the cursor is visible again");

        let total = new.scrollbar().total;
        let all = new.read_text(Pos { row: 0, col: 0 }, Pos { row: total - 1, col: 19 }).unwrap();
        assert!(all.starts_with("line 1\nline 2\n"), "{all}");
        assert!(all.contains(&format!("green bold\n{}\nlink", "abcdefghij".repeat(5))), "{all}");
        assert!(!all.contains("ALT SCREEN"), "{all}");
        assert!(!all.contains("unfini"), "{all}");

        // Styles are content and do come along.
        let frame = frame_of(&new);
        let spans: Vec<&Span> = frame.rows.iter().flatten().collect();
        let green = spans.iter().find(|span| span.text.starts_with("green bold")).expect("the styled run");
        assert_eq!(green.attrs, attrs::BOLD);
        assert!(green.fg.is_some());
        // Hyperlinks would be content too, but the engine's VT formatter
        // writes OSC 8 only for HTML. When this starts failing, it learned to.
        let link = spans.iter().find(|span| span.text.starts_with("link")).expect("the once-linked run");
        assert_eq!(link.link, None);

        // New output starts on a line of its own and the parser is between
        // sequences: a title sent now is a title, not the tail of the old one.
        new.feed(b"\r\n\x1b]0;fresh\x07next");
        assert_eq!(new.title(), "fresh");
    }

    #[test]
    fn a_dumped_soft_wrap_is_still_one_line_at_another_width() {
        let mut old = Term::new(20, 6, 1000);
        let long = "abcdefghij".repeat(5);
        old.feed(format!("{long}\r\nend").as_bytes());
        let dump = old.dump_content_vt();

        let mut new = Term::new(33, 6, 1000);
        new.feed(&dump);
        let total = new.scrollbar().total;
        let all = new.read_text(Pos { row: 0, col: 0 }, Pos { row: total - 1, col: 32 }).unwrap();
        assert_eq!(all, format!("{long}\nend"));
    }
}
