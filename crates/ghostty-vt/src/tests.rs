//! The engine through the facade, with no pty: bytes are fed straight in, so
//! every test here is about what the engine does, not about a shell.

use super::*;

mod layout {
    //! Every C struct mirrored in this crate and every enum member spelled as
    //! a number, against the engine's own account of itself. The engine
    //! exports its ABI as JSON (`ghostty_type_json`), so this compares with
    //! what was actually linked, not with a header that may have moved on.
    //! A wrong size here does not fail a call: it takes the process.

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
            ("GhosttySizeReportSize", std::mem::size_of::<SizeReportSize>()),
            ("GhosttyTerminalDesktopNotification", std::mem::size_of::<DesktopNotification>()),
            ("GhosttyClipboardContent", std::mem::size_of::<ClipboardContent>()),
            ("GhosttyClipboardWrite", std::mem::size_of::<ClipboardWrite>()),
            ("GhosttyClipboardWriteReply", std::mem::size_of::<ClipboardWriteReply>()),
            ("GhosttyColorRgb", std::mem::size_of::<Rgb>()),
            ("GhosttyBuffer", std::mem::size_of::<Buffer>()),
            ("GhosttyRenderStateOverscan", std::mem::size_of::<Overscan>()),
            ("GhosttyStyleColor", std::mem::size_of::<StyleColor>()),
            ("GhosttyStyle", std::mem::size_of::<Style>()),
        ];
        sizes.extend(grid::layout::sizes());
        sizes.extend(input::layout::sizes());
        sizes.extend(kitty::layout::sizes());
        sizes.extend(status::layout::sizes());
        for (name, size) in sizes {
            assert_eq!(number(object(&json, name), "size"), size as i64, "size of {name}");
        }

        let mut offsets = vec![
            ("GhosttyTerminalScrollViewport", "value", std::mem::offset_of!(ScrollViewport, value)),
            ("GhosttyTerminalModeConfig", "value", std::mem::offset_of!(ModeConfig, value)),
            ("GhosttySizeReportSize", "columns", std::mem::offset_of!(SizeReportSize, columns)),
            ("GhosttySizeReportSize", "cell_width", std::mem::offset_of!(SizeReportSize, cell_width)),
            ("GhosttySizeReportSize", "cell_height", std::mem::offset_of!(SizeReportSize, cell_height)),
            ("GhosttyClipboardContent", "data", std::mem::offset_of!(ClipboardContent, data)),
            ("GhosttyClipboardWrite", "location", std::mem::offset_of!(ClipboardWrite, location)),
            ("GhosttyClipboardWrite", "contents", std::mem::offset_of!(ClipboardWrite, contents)),
            ("GhosttyClipboardWrite", "contents_len", std::mem::offset_of!(ClipboardWrite, contents_len)),
            ("GhosttyClipboardWrite", "name", std::mem::offset_of!(ClipboardWrite, name)),
            ("GhosttyClipboardWrite", "granted", std::mem::offset_of!(ClipboardWrite, granted)),
            ("GhosttyClipboardWrite", "can_remember", std::mem::offset_of!(ClipboardWrite, can_remember)),
            ("GhosttyClipboardWrite", "ctx", std::mem::offset_of!(ClipboardWrite, ctx)),
            ("GhosttyClipboardWrite", "reply", std::mem::offset_of!(ClipboardWrite, reply)),
            ("GhosttyClipboardWriteReply", "result", std::mem::offset_of!(ClipboardWriteReply, result)),
            ("GhosttyClipboardWriteReply", "remember", std::mem::offset_of!(ClipboardWriteReply, remember)),
            ("GhosttyRenderStateOverscan", "below", std::mem::offset_of!(Overscan, below)),
            ("GhosttyStyleColor", "value", std::mem::offset_of!(StyleColor, value)),
            ("GhosttyStyle", "bg_color", std::mem::offset_of!(Style, bg_color)),
            ("GhosttyStyle", "flags", std::mem::offset_of!(Style, flags)),
        ];
        offsets.extend(grid::layout::offsets());
        offsets.extend(kitty::layout::offsets());
        offsets.extend(status::layout::offsets());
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
            ("GhosttyTerminalOption", "SIZE", OPT_SIZE),
            ("GhosttyTerminalOption", "PWD_CHANGED", OPT_PWD_CHANGED),
            ("GhosttyTerminalOption", "COLOR_FOREGROUND", OPT_COLOR_FOREGROUND),
            ("GhosttyTerminalOption", "COLOR_BACKGROUND", OPT_COLOR_BACKGROUND),
            ("GhosttyTerminalOption", "COLOR_PALETTE", OPT_COLOR_PALETTE),
            ("GhosttyTerminalOption", "KITTY_IMAGE_STORAGE_LIMIT", OPT_KITTY_IMAGE_STORAGE_LIMIT),
            ("GhosttyTerminalOption", "SCROLLBACK_MAX_LINES", OPT_SCROLLBACK_MAX_LINES),
            ("GhosttyTerminalOption", "SCROLLBACK_MAX_BYTES", OPT_SCROLLBACK_MAX_BYTES),
            ("GhosttyTerminalOption", "DESKTOP_NOTIFICATION", OPT_DESKTOP_NOTIFICATION),
            ("GhosttyTerminalOption", "CLIPBOARD_WRITE", OPT_CLIPBOARD_WRITE),
            ("GhosttyTerminalOption", "SEMANTIC_PROMPT", OPT_SEMANTIC_PROMPT),
            ("GhosttyTerminalOption", "PROGRAM_STATUS", OPT_PROGRAM_STATUS),
            ("GhosttyClipboardLocation", "STANDARD", CLIPBOARD_STANDARD),
            ("GhosttyClipboardLocation", "SELECTION", CLIPBOARD_SELECTION),
            ("GhosttyClipboardLocation", "PRIMARY", CLIPBOARD_PRIMARY),
            ("GhosttyClipboardWriteResult", "SUCCESS", CLIPBOARD_WRITE_SUCCESS),
            ("GhosttyClipboardWriteResult", "UNSUPPORTED", CLIPBOARD_WRITE_UNSUPPORTED),
            ("GhosttyTerminalData", "COLS", DATA_COLS),
            ("GhosttyTerminalData", "ROWS", DATA_ROWS),
            ("GhosttyTerminalData", "ACTIVE_SCREEN", DATA_ACTIVE_SCREEN),
            ("GhosttyTerminalData", "KITTY_KEYBOARD_FLAGS", DATA_KITTY_KEYBOARD_FLAGS),
            ("GhosttyTerminalData", "SCROLLBAR", DATA_SCROLLBAR),
            ("GhosttyTerminalData", "WIDTH_PX", DATA_WIDTH_PX),
            ("GhosttyTerminalData", "HEIGHT_PX", DATA_HEIGHT_PX),
            ("GhosttyTerminalData", "MOUSE_TRACKING", DATA_MOUSE_TRACKING),
            ("GhosttyTerminalData", "TITLE", DATA_TITLE),
            ("GhosttyTerminalData", "PWD", DATA_PWD),
            ("GhosttyTerminalData", "COLOR_PALETTE_DEFAULT", DATA_COLOR_PALETTE_DEFAULT),
            ("GhosttyTerminalData", "MODE", DATA_MODE),
            ("GhosttyTerminalData", "CURSOR_AT_PROMPT", DATA_CURSOR_AT_PROMPT),
            ("GhosttyTerminalCompressionMode", "INCREMENTAL", COMPRESS_INCREMENTAL),
            ("GhosttyTerminalCompressionResult", "UNSUPPORTED", COMPRESSION_UNSUPPORTED),
            ("GhosttyTerminalCompressionResult", "PENDING", COMPRESSION_PENDING),
            ("GhosttyTerminalCompressionResult", "COMPLETE", COMPRESSION_COMPLETE),
            ("GhosttyTerminalScrollViewportTag", "TOP", SCROLL_TOP),
            ("GhosttyTerminalScrollViewportTag", "BOTTOM", SCROLL_BOTTOM),
            ("GhosttyTerminalScrollViewportTag", "DELTA", SCROLL_DELTA),
            ("GhosttyTerminalScrollViewportTag", "ROW", SCROLL_ROW),
            ("GhosttyRenderStateData", "ROW_ITERATOR", RS_DATA_ROW_ITERATOR),
            ("GhosttyRenderStateData", "OVERSCAN", RS_DATA_OVERSCAN),
            ("GhosttyRenderStateOption", "OVERSCAN", RS_OPT_OVERSCAN),
            ("GhosttyRenderStateData", "CURSOR_VISUAL_STYLE", RS_DATA_CURSOR_VISUAL_STYLE),
            ("GhosttyRenderStateData", "CURSOR_VISIBLE", RS_DATA_CURSOR_VISIBLE),
            ("GhosttyRenderStateData", "CURSOR_BLINKING", RS_DATA_CURSOR_BLINKING),
            ("GhosttyRenderStateData", "CURSOR_VIEWPORT_HAS_VALUE", RS_DATA_CURSOR_VIEWPORT_HAS_VALUE),
            ("GhosttyRenderStateData", "CURSOR_VIEWPORT_X", RS_DATA_CURSOR_VIEWPORT_X),
            ("GhosttyRenderStateData", "CURSOR_VIEWPORT_Y", RS_DATA_CURSOR_VIEWPORT_Y),
            ("GhosttyCursorStyle", "BAR", CURSOR_STYLE_BAR),
            ("GhosttyCursorStyle", "UNDERLINE", CURSOR_STYLE_UNDERLINE),
            ("GhosttyRenderStateRowData", "CELLS", ROW_DATA_CELLS),
            ("GhosttyRenderStateRowCellsData", "RAW", CELLS_DATA_RAW),
            ("GhosttyRenderStateRowCellsData", "STYLE", CELLS_DATA_STYLE),
            ("GhosttyRenderStateRowCellsData", "HAS_STYLING", CELLS_DATA_HAS_STYLING),
            ("GhosttyRenderStateRowCellsData", "GRAPHEMES_UTF8", CELLS_DATA_GRAPHEMES_UTF8),
            ("GhosttyResult", "OUT_OF_SPACE", OUT_OF_SPACE),
        ];
        members.extend(grid::layout::enum_values());
        members.extend(input::layout::enum_values());
        members.extend(kitty::layout::enum_values());
        members.extend(status::layout::enum_values());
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
    frame_around(term, 0)
}

/// With so many rows beyond the viewport on either side.
fn frame_around(term: &Term, overscan: u16) -> Frame {
    let mut renderer = Renderer::new();
    renderer.update(term, overscan);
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
        // On macOS the escape needs asking for; on Linux this changes nothing.
        term.set_option_as_alt(OptionAsAlt::True);
        assert_eq!(press(&mut term, "a", ALT, Some("a")), "\x1ba");
        assert_eq!(press(&mut term, "a", ALT, None), "\x1ba");
        assert_eq!(press(&mut term, "enter", ALT, None), "\x1b\r");
        assert_eq!(press(&mut term, "backspace", ALT, None), "\x1b\x7f");
    }

    /// The engine's default on a Mac, and every Mac terminal's: Option
    /// composes the layout's character, and only a person who asked gets
    /// Alt. Where the sides can be told apart the engine takes one, but the
    /// window reports no side, so both of those read as "not Alt" here.
    #[cfg(target_os = "macos")]
    #[test]
    fn option_types_the_layouts_character_unless_asked_to_be_alt() {
        let mut term = term();
        assert_eq!(press(&mut term, "a", ALT, Some("å")), "å");
        term.set_option_as_alt(OptionAsAlt::True);
        assert_eq!(press(&mut term, "a", ALT, Some("å")), "\x1ba");
        term.set_option_as_alt(OptionAsAlt::False);
        assert_eq!(press(&mut term, "a", ALT, Some("å")), "å");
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
        MouseEvent { action, button, mods: 0, col: f32::from(col) + 0.4, row: f32::from(row) + 0.3 }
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

    /// A program that takes the mouse in pixels divides by the cell it asked
    /// for, as Claude Code does: every cell comes back as itself, whatever
    /// part of it the pointer is over.
    #[test]
    fn a_pixel_report_is_in_pixels_of_the_cell_the_program_was_told_of() {
        let mut term = term();
        let told = CellPixels { width: 18, height: 38 };
        term.resize(80, 24, told);
        term.feed(b"\x1b[?1000h\x1b[?1006h\x1b[?1016h");
        for (col, row) in [(0, 0), (60, 20), (79, 23)] {
            for part in [0.0, 0.5, 0.99] {
                let click = MouseEvent {
                    col: f32::from(col) + part,
                    row: f32::from(row) + part,
                    ..event(MouseAction::Press, MouseButton::Left, 0, 0)
                };
                let report = encode(&mut term, click);
                let fields: Vec<u16> = report
                    .trim_start_matches("\x1b[<")
                    .trim_end_matches('M')
                    .split(';')
                    .map(|field| field.parse().unwrap())
                    .collect();
                assert_eq!((fields[1] / told.width, fields[2] / told.height), (col, row), "{part}: {report:?}");
            }
        }
    }

    /// A drag that left the screen, or a client that says nonsense.
    #[test]
    fn a_place_off_the_screen_is_the_nearest_on_it() {
        let mut term = term();
        term.resize(80, 24, CellPixels { width: 9, height: 19 });
        term.feed(b"\x1b[?1002h\x1b[?1006h");
        let mut at =
            |col, row| encode(&mut term, MouseEvent { col, row, ..event(MouseAction::Press, MouseButton::Left, 0, 0) });
        assert_eq!(at(-3.0, 30.5), "\x1b[<0;1;24M");
        assert_eq!(at(80.0, -0.1), "\x1b[<0;80;1M");
        assert_eq!(at(f32::INFINITY, f32::NAN), "\x1b[<0;80;1M");
    }

    #[test]
    fn motion_is_reported_once_per_cell() {
        let mut term = term();
        term.feed(b"\x1b[?1003h\x1b[?1006h");
        assert_eq!(encode(&mut term, event(MouseAction::Motion, MouseButton::None, 5, 5)), "\x1b[<35;6;6M");
        let mut same_cell = event(MouseAction::Motion, MouseButton::None, 5, 5);
        same_cell.col += 0.25;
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

    /// Inverse arrives swapped, the default colours named rather than
    /// resolved: each client has its own.
    #[test]
    fn inverse_arrives_as_colours() {
        let mut term = term();
        term.set_default_colors(Rgb { r: 200, g: 200, b: 200 }, Rgb { r: 10, g: 10, b: 10 });
        term.feed(b"\x1b[7minv\x1b[0m \x1b[7;38;2;1;2;3;48;2;4;5;6mboth\x1b[0m \x1b[31;7mred\x1b[0m");
        term.feed(b" \x1b[8;48;2;9;9;9mhid\x1b[0m \x1b[8mbare\x1b[0m");
        let frame = frame_of(&term);
        let find = |text: &str| frame.rows[0].iter().find(|span| span.text == text).unwrap().clone();
        let inv = find("inv");
        assert_eq!((inv.fg, inv.bg), (Some(Colour::Background), Some(Colour::Foreground)));
        let both = find("both");
        assert_eq!(both.fg, Some(Colour::Rgb(Rgb { r: 4, g: 5, b: 6 })));
        assert_eq!(both.bg, Some(Colour::Rgb(Rgb { r: 1, g: 2, b: 3 })));
        let red = find("red");
        assert_eq!((red.fg, red.bg), (Some(Colour::Background), Some(Colour::Ansi(1))));
        let hid = find("hid");
        assert_eq!(hid.fg, hid.bg, "invisible text is its own background");
        assert_eq!(find("bare").fg, Some(Colour::Background), "the default one too");
    }

    /// A cell's text has no fixed limit: a letter under forty-odd bytes of
    /// combining marks overflows the first buffer and must not come out as
    /// a blank.
    #[test]
    fn a_grapheme_longer_than_the_first_buffer_is_drawn_whole() {
        let mut term = term();
        let cluster = format!("a{}", "\u{301}".repeat(20));
        assert!(cluster.len() > 32);
        term.feed(format!("[{cluster}]").as_bytes());
        assert_eq!(text_of(&frame_of(&term))[0], format!("[{cluster}]"));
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

    /// The engine's measure of each run travels with it: measured again by
    /// the window, every column past an emoji sequence would be drawn,
    /// selected and clicked off by the difference between the two.
    #[test]
    fn each_run_says_how_its_text_lies_on_the_grid() {
        let mut term = Term::new(40, 4, 100);
        let family = "👨\u{200d}👩\u{200d}👧";
        // Mode 2027: joined emoji are one cluster. Without it the engine
        // splits the family into three cells, and that is what travels then.
        term.feed(format!("\x1b[?2027hab日本{family}e\u{301}x").as_bytes());
        let frame = frame_of(&term);
        assert_eq!(frame.cols, 40);
        let runs: Vec<(&str, Cells)> = frame.rows[0].iter().take(5).map(|s| (s.text.as_str(), s.cells)).collect();
        assert_eq!(runs[0], ("ab", Cells::Narrow));
        assert_eq!(runs[1], ("日本", Cells::Wide), "a run of wide characters stays one run");
        assert!(matches!(runs[2], (text, Cells::Cluster { .. }) if text == family), "{runs:?}");
        assert_eq!(runs[3], ("e\u{301}", Cells::Cluster { wide: false }));
        assert!(runs[4].0.starts_with('x') && runs[4].1 == Cells::Narrow);
        let columns: u16 = frame.rows[0]
            .iter()
            .map(|s| match s.cells {
                Cells::Narrow => s.text.chars().count() as u16,
                Cells::Wide => 2 * s.text.chars().count() as u16,
                Cells::Cluster { wide } => 1 + wide as u16,
            })
            .sum();
        assert_eq!(columns, 40, "the runs cover the row exactly, as the engine laid it out");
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

    /// The sixteen leave as numbers, so that each client paints them in its
    /// own theme; whatever the theme is not asked about leaves
    /// as RGB.
    #[test]
    fn the_ansi_colours_leave_as_numbers_for_whoever_draws_them() {
        let mut term = term();
        let mut ansi = [Rgb::default(); 16];
        for (i, colour) in ansi.iter_mut().enumerate() {
            *colour = Rgb { r: i as u8, g: 100, b: 200 };
        }
        term.set_palette(ansi);
        term.feed(b"\x1b[31mred\x1b[0m \x1b[94mbright\x1b[0m \x1b[38;5;196mcube\x1b[0m \x1b[44m\x1b[Kerased");
        let frame = frame_of(&term);
        let find = |frame: &Frame, text: &str| frame.rows[0].iter().find(|span| span.text == text).unwrap().clone();
        assert_eq!(find(&frame, "red").fg, Some(Colour::Ansi(1)));
        assert_eq!(find(&frame, "bright").fg, Some(Colour::Ansi(12)));
        assert_eq!(find(&frame, "cube").fg, Some(Colour::Rgb(Rgb { r: 255, g: 0, b: 0 })), "the cube is no theme's");
        let painted = frame.rows[0].iter().rev().find(|span| span.bg.is_some()).unwrap();
        assert_eq!(painted.bg, Some(Colour::Ansi(4)), "the colour an erase leaves in the cell");

        // Another theme on the engine changes nothing on the wire.
        ansi[1] = Rgb { r: 9, g: 9, b: 9 };
        term.set_palette(ansi);
        assert_eq!(frame_of(&term).rows, frame.rows);

        // The program's own red is the program's, on every screen.
        term.feed(b"\x1b]4;1;rgb:11/22/33\x07");
        assert_eq!(find(&frame_of(&term), "red").fg, Some(Colour::Rgb(Rgb { r: 0x11, g: 0x22, b: 0x33 })));
        assert_eq!(find(&frame_of(&term), "bright").fg, Some(Colour::Ansi(12)), "and only that one");
    }

    /// The frame's colours are the program's own, and nothing while the
    /// program has set none — whatever the engine was told the theme is.
    /// The bits are macros in the header, and the manifest does not have
    /// them: each is asked for alone and must come back as itself.
    #[test]
    fn the_style_bits_are_the_engines() {
        for (sgr, expected) in [
            (1, attrs::BOLD),
            (2, attrs::FAINT),
            (3, attrs::ITALIC),
            (4, attrs::UNDERLINE),
            (5, 0),
            (9, attrs::STRIKETHROUGH),
            (21, attrs::UNDERLINE),
            (53, 0),
        ] {
            let mut term = term();
            term.feed(format!("\x1b[{sgr}mx").as_bytes());
            let span = &frame_of(&term).rows[0][0];
            assert_eq!((span.attrs, span.fg, span.bg), (expected, None, None), "SGR {sgr}");
        }
        for (sgr, fg, bg) in
            [(7, Some(Colour::Background), Some(Colour::Foreground)), (8, Some(Colour::Background), None)]
        {
            let mut term = term();
            term.feed(format!("\x1b[{sgr}mx").as_bytes());
            let span = &frame_of(&term).rows[0][0];
            assert_eq!((span.attrs, span.fg, span.bg), (0, fg, bg), "SGR {sgr}");
        }
    }

    #[test]
    fn the_frame_carries_only_the_programs_own_default_colours() {
        let mut term = term();
        assert_eq!((frame_of(&term).fg, frame_of(&term).bg), (None, None), "no theme yet");
        term.set_default_colors(Rgb { r: 1, g: 1, b: 1 }, Rgb { r: 2, g: 2, b: 2 });
        assert_eq!((frame_of(&term).fg, frame_of(&term).bg), (None, None), "the watcher's theme");
        term.feed(b"\x1b]11;rgb:aa/bb/cc\x07");
        let frame = frame_of(&term);
        assert_eq!((frame.fg, frame.bg), (None, Some(Rgb { r: 0xaa, g: 0xbb, b: 0xcc })));
        term.feed(b"\x1b]111\x07");
        assert_eq!(frame_of(&term).bg, None, "reset to the theme's");
    }
}

mod grid_access {
    use super::*;

    /// A shell waits only on the row its prompt began. The engine's
    /// own "at a prompt" stays true after Enter until 133;C, which cmd and
    /// our PowerShell never send.
    #[test]
    fn a_shell_waits_only_on_the_row_its_prompt_began() {
        let mut term = term();
        assert!(!term.at_prompt_line(), "no marks, no prompt");
        term.feed(b"\x1b]133;A\x07$ ");
        assert!(term.at_prompt_line());
        term.feed(b"long-script\r\n");
        assert!(term.cursor_at_prompt(), "the engine still says prompt");
        assert!(!term.at_prompt_line(), "Enter left the prompt's row");
        term.feed(b"working\r\n\x1b]133;A\x07$ ");
        assert!(term.at_prompt_line(), "a new prompt");
        term.feed(b"\r\n\x1b]133;A\x07two\r\nlines $ ");
        assert!(!term.at_prompt_line(), "a second prompt line reads as busy");
    }

    /// Rows of history above the screen.
    fn scrollback_rows(term: &Term) -> u64 {
        term.scrollbar().total - u64::from(term.size().1)
    }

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

    /// A row reads the same on the screen and beyond its edge, links and
    /// all: a client draws one next to the other while the picture moves.
    #[test]
    fn rows_beyond_the_viewport_read_as_the_renderer_draws_them() {
        let mut term = Term::new(40, 8, 1000);
        let mut ansi = [Rgb::default(); 16];
        for (i, colour) in ansi.iter_mut().enumerate() {
            *colour = Rgb { r: i as u8 * 10, g: 100, b: 200 };
        }
        term.set_palette(ansi);
        term.feed(b"\x1b[31mred\x1b[0m \x1b[1;94mbold bright\x1b[0m \x1b[38;5;196mcube\x1b[0m\r\n");
        term.feed(b"\x1b[38;2;1;2;3;48;2;4;5;6mtrue\x1b[0m \x1b[7minverse\x1b[0m \x1b[3;4;9;2mdeco\x1b[0m\r\n");
        term.feed("wide 日本 cluster 👨‍👩‍👧 end\r\n".as_bytes());
        term.feed(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ after\r\n");
        term.feed(b"\x1b[44m\x1b[K\x1b[0mpainted by an erase\r\n");
        term.feed(b"\x1b[8msecret\x1b[0m plain\r\n");

        let shown = frame_of(&term).rows;
        assert!(shown.iter().flatten().any(|span| span.link.is_some()), "a link among them");
        let top = term.scrollbar().offset;

        // The same rows once they have scrolled off into history.
        term.feed("\r\n".repeat(20).as_bytes());
        let moved = (term.scrollbar().offset - top) as usize;
        assert!(moved > shown.len(), "the rows are history now");
        let around = frame_around(&term, moved as u16);
        assert_eq!(around.above[..shown.len()], shown);
        assert!(around.below.is_empty(), "nothing below the bottom");

        // And with the viewport above them.
        term.scroll(Scroll::Top);
        let around = frame_around(&term, 100);
        assert!(around.above.is_empty(), "nothing above the top");
        let all = [around.rows, around.below].concat();
        assert_eq!(all[top as usize..][..shown.len()], shown);
    }

    #[test]
    fn rows_past_the_end_are_left_out() {
        let mut term = Term::new(20, 5, 1000);
        numbered(&mut term, 10);
        let total = term.scrollbar().total;
        // Eleven rows, five on the screen; two of them scrolled off it.
        term.scroll(Scroll::By(-2));
        let around = frame_around(&term, 5);
        assert_eq!((total, around.above.len(), around.rows.len(), around.below.len()), (11, 4, 5, 2));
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

    /// Compressed pages come back on their own. What was readable,
    /// searchable and reflowable before is exactly that after.
    #[test]
    fn compressed_history_reads_searches_and_reflows_as_before() {
        let mut term = Term::new(40, 10, 10_000);
        numbered(&mut term, 5000);
        term.feed(b"\x1b[31mNeedle\x1b[0m in the middle\r\n");
        numbered(&mut term, 3000);
        let everything = |term: &Term| term.read_text(Pos { row: 0, col: 0 }, Pos { row: 8000, col: 39 }).unwrap();
        let before = everything(&term);

        let mut result = term.compress_step();
        for _ in 0..10_000 {
            if result != Compression::Pending {
                break;
            }
            result = term.compress_step();
        }
        if cfg!(all(target_pointer_width = "64", any(target_os = "linux", target_os = "macos"))) {
            assert_eq!(result, Compression::Complete);
        }
        // Reading pages back leaves the token alone: whoever reads history
        // restarts the wait before compressing again (molf-server's compress).
        let compressed = term.compression_activity();
        assert_eq!(everything(&term), before);
        assert_eq!(term.compression_activity(), compressed);
        let found = term.search("needle", SearchAnchor::Viewport, Direction::Backward).expect("a match");
        assert_eq!((found.pos.row, found.col, found.len), (5000, 0, 6));
        term.resize(30, 10, CellPixels::NOMINAL);
        assert!(everything(&term).contains("Needle in the middle\nline 1\n"));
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

        term.resize(30, 10, CellPixels::NOMINAL);
        let resized = term.history_revision();
        assert!(resized > start, "a reflow renumbers");

        term.feed(b"\x1b[?1049h");
        let alternate = term.history_revision();
        assert!(alternate > resized, "the alternate screen is another grid");
        term.feed(b"\x1b[?1049l");
        let back = term.history_revision();
        assert!(back > alternate);

        assert!(scrollback_rows(&term) > 0);
        term.feed(b"\x1b[3J");
        assert_eq!(scrollback_rows(&term), 0);
        assert!(term.history_revision() > back, "a cleared scrollback renumbers");
    }

    #[test]
    fn a_program_clearing_its_own_scrollback_renumbers() {
        let mut term = Term::new(40, 10, 1000);
        numbered(&mut term, 100);
        let before = term.history_revision();
        // What `clear` sends, followed by more output in the same write.
        term.feed(b"\x1b[H\x1b[2J\x1b[3Jfresh\r\n");
        assert_eq!(scrollback_rows(&term), 0);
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
            &b"\x1b[H\x1b[M"[..],        // delete the top line
            b"\x1b[H\x1b[L",             // insert one there
            b"\x1b[3S",                  // scroll the screen up
            b"\x1b[2T",                  // and down
            b"\x1b[1;5r\x1b[5;1H\n\n\n", // a region, scrolled by line feeds
            b"\x1b[r\x1b[H\x1bM",        // reverse index at the top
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
}

/// Timings, not checks: run with
/// `cargo test -p ghostty-vt --release -- --ignored --nocapture bench`.
mod bench {
    use super::*;
    use std::time::Instant;

    /// A screen as busy as a build log: every cell used, colours changing
    /// every few words.
    fn busy(cols: u16, rows: u16, history: u32) -> Term {
        let mut term = Term::new(cols, rows, history as usize + rows as usize);
        for n in 0..history + rows as u32 {
            let mut line = String::new();
            let mut col = 0;
            let mut word = 0;
            while col + 12 < cols as usize {
                let text = format!("w{n:05}x{word:03} ");
                line.push_str(&format!("\x1b[3{}m{text}", word % 8));
                col += text.len();
                word += 1;
            }
            line.push_str("\x1b[0m\r\n");
            term.feed(line.as_bytes());
        }
        term
    }

    #[test]
    #[ignore]
    fn bench_frame_120x40() {
        let term = busy(120, 40, 0);
        let mut renderer = Renderer::new();
        let runs = 500;
        let started = Instant::now();
        for _ in 0..runs {
            renderer.update(&term, 0);
            std::hint::black_box(renderer.frame());
        }
        let each = started.elapsed() / runs;
        eprintln!("frame 120x40: {each:?} per update+frame");
    }

    #[test]
    #[ignore]
    fn bench_search_10k_lines() {
        let mut term = busy(120, 40, 10_000);
        let started = Instant::now();
        let found = term.search("no such text", SearchAnchor::Viewport, Direction::Backward);
        let miss = started.elapsed();
        assert!(found.is_none());
        let started = Instant::now();
        let found = term.search("w00003x", SearchAnchor::Viewport, Direction::Backward);
        let far = started.elapsed();
        assert!(found.is_some());
        eprintln!("search 10k x 120: miss {miss:?}, hit near the top {far:?}");
    }
}

/// Timing and memory, not a check: a full history of coloured build
/// output, before and after the engine compresses it.
/// `cargo test -p ghostty-vt --release -- --ignored --nocapture bench_compression`.
#[test]
#[ignore]
fn bench_compression_of_a_full_history() {
    fn rss_kib() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    }
    let words = ["fn", "let", "Compiling", "src/lib.rs:42:7", "warning:", "=>", "{", "}", "ok", "passed", "日本語"];
    let mut seed: u64 = 0x9e3779b97f4a7c15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut text = String::new();
    for _ in 0..10_000 {
        for _ in 0..(3 + next() % 14) {
            let word = words[(next() % words.len() as u64) as usize];
            match next() % 4 {
                0 => text.push_str(&format!("\x1b[1;3{}m{word}\x1b[0m ", 1 + next() % 6)),
                _ => text.push_str(&format!("{word} ")),
            }
        }
        text.push_str("\r\n");
    }
    let before = rss_kib();
    let mut term = Term::new(120, 40, 10_000);
    term.feed(text.as_bytes());
    let full = rss_kib();
    let started = std::time::Instant::now();
    let mut steps = 0;
    let mut slowest = std::time::Duration::ZERO;
    loop {
        let step = std::time::Instant::now();
        let result = term.compress_step();
        slowest = slowest.max(step.elapsed());
        steps += 1;
        if result != Compression::Pending {
            eprintln!("compression: {result:?}");
            break;
        }
    }
    let took = started.elapsed();
    let compressed = rss_kib();
    eprintln!(
        "10 000 lines at 120 columns: {:.1} MiB in the engine, {:.1} MiB compressed; {steps} steps in {took:?}, slowest {slowest:?}",
        (full - before) as f64 / 1024.0,
        (compressed - before) as f64 / 1024.0,
    );
    let started = std::time::Instant::now();
    term.scroll(Scroll::Top);
    let _ = term.scrollbar();
    eprintln!(
        "scrolling to the top after it: {:?}, rss {:.1} MiB",
        started.elapsed(),
        (rss_kib() - before) as f64 / 1024.0
    );
}

#[test]
#[ignore = "a measurement: cargo test --release -p ghostty-vt measure_overscan -- --ignored --nocapture"]
fn measure_overscan() {
    let mut term = Term::new(120, 50, 10_000);
    for n in 0..2000 {
        term.feed(
            format!(
                "\x1b[3{}mline {n}\x1b[0m some \x1b[1mbold\x1b[0m text and more text to fill the row out {n}\r\n",
                n % 8
            )
            .as_bytes(),
        );
    }
    let runs = 100;
    for overscan in [0, 100] {
        let mut renderer = Renderer::new();
        let start = std::time::Instant::now();
        for _ in 0..runs {
            renderer.update(&term, overscan);
            std::hint::black_box(renderer.frame());
        }
        eprintln!("a frame of 50 rows and {overscan} above: {:?}", start.elapsed() / runs);
    }
}

mod clipboard {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub(super) struct Seen {
        writes: Vec<(Clipboard, String)>,
        pub(super) replies: Vec<u8>,
    }

    struct Recorder(Arc<Mutex<Seen>>);

    impl Hooks for Recorder {
        fn write_pty(&self, bytes: &[u8]) {
            self.0.lock().unwrap().replies.extend_from_slice(bytes);
        }
        fn title_changed(&self, _: &str) {}
        fn pwd_changed(&self, _: &[u8]) {}
        fn bell(&self) {}
        fn notification(&self, _: &str, _: &str) {}
        fn program_status(&self, _: ProgramStatus) {}
        fn prompt_started(&self) {}
        fn clipboard_write(&self, clipboard: Clipboard, text: &str) {
            self.0.lock().unwrap().writes.push((clipboard, text.to_string()));
        }
    }

    pub(super) fn recording() -> (Term, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let mut term = term();
        term.set_hooks(Box::new(Recorder(seen.clone())));
        (term, seen)
    }

    fn osc52(target: &str, payload: &str) -> Vec<u8> {
        format!("\x1b]52;{target};{payload}\x07").into_bytes()
    }

    /// The minimal encoder a test needs; the engine's decoder is the one
    /// under test.
    pub(super) fn base64(data: &[u8]) -> String {
        const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
            }
        }
        out
    }

    #[test]
    fn osc52_writes_reach_the_hook_decoded() {
        let (mut term, seen) = recording();
        term.feed(&osc52("c", &base64("héllo, world".as_bytes())));
        term.feed(&osc52("p", &base64(b"primary")));
        term.feed(&osc52("s", &base64(b"selection")));
        assert_eq!(
            seen.lock().unwrap().writes,
            [
                (Clipboard::Standard, "héllo, world".to_string()),
                (Clipboard::Primary, "primary".to_string()),
                (Clipboard::Primary, "selection".to_string()),
            ]
        );
    }

    /// opencode copies a whole message at once: far past the 2 KiB an
    /// ordinary OSC is held to.
    #[test]
    fn a_long_write_arrives_whole() {
        let (mut term, seen) = recording();
        let text: String = (0..20_000).map(|n| char::from(b'a' + (n % 26) as u8)).collect();
        term.feed(&osc52("c", &base64(text.as_bytes())));
        assert_eq!(seen.lock().unwrap().writes, [(Clipboard::Standard, text)]);
    }

    #[test]
    fn an_empty_payload_clears_and_bad_base64_is_dropped() {
        let (mut term, seen) = recording();
        term.feed(&osc52("c", ""));
        term.feed(&osc52("c", "not base64!"));
        assert_eq!(seen.lock().unwrap().writes, [(Clipboard::Standard, String::new())]);
    }

    /// Reading is not offered: the program hears nothing back, and nothing
    /// of the clipboard leaves the machine through the pty.
    #[test]
    fn a_read_request_gets_no_answer() {
        let (mut term, seen) = recording();
        term.feed(&osc52("c", "?"));
        let seen = seen.lock().unwrap();
        assert!(seen.writes.is_empty());
        assert!(seen.replies.is_empty(), "{:?}", String::from_utf8_lossy(&seen.replies));
    }
}

mod snapshot {
    use super::*;

    const IMAGES: u64 = 1024 * 1024;

    fn round_trip(term: &Term) -> Term {
        Term::restore(&term.snapshot().expect("encode"), 1000, IMAGES).expect("decode")
    }

    #[test]
    fn the_screen_and_its_history_come_back_whole() {
        let mut term = term();
        for line in 0..3000 {
            term.feed(format!("line {line}\r\n").as_bytes());
        }
        term.feed(b"\x1b[31mred\x1b[0m tail");
        let back = round_trip(&term);
        assert_eq!(text_of(&frame_of(&back)), text_of(&frame_of(&term)));
        assert_eq!(back.scrollbar(), term.scrollbar());
        assert_eq!(frame_of(&back).rows, frame_of(&term).rows);
    }

    #[test]
    fn the_alternate_screen_comes_back_and_the_primary_waits_behind_it() {
        let mut term = term();
        term.feed(b"shell prompt $ vim\r\n");
        term.feed(b"\x1b[?1049h\x1b[2J\x1b[Hvim buffer");
        let mut back = round_trip(&term);
        assert_eq!(text_of(&frame_of(&back))[0], "vim buffer");
        back.feed(b"\x1b[?1049l");
        assert_eq!(text_of(&frame_of(&back))[0], "shell prompt $ vim");
    }

    #[test]
    fn an_escape_cut_in_half_finishes_after_the_restore() {
        let mut whole = term();
        whole.feed(b"\x1b[31mred");
        let mut cut = term();
        cut.feed(b"\x1b[3");
        let mut back = round_trip(&cut);
        back.feed(b"1mred");
        assert_eq!(frame_of(&back).rows, frame_of(&whole).rows);
    }

    /// A restored terminal is checkpointed again: the cut it carries must
    /// survive a second trip.
    #[test]
    fn a_snapshot_survives_another_snapshot() {
        let mut term = term();
        term.feed(b"one\r\n");
        let mut back = round_trip(&term);
        back.feed(b"two\r\n\x1b[3");
        let mut again = round_trip(&back);
        again.feed(b"2mgreen");
        term.feed(b"two\r\n\x1b[32mgreen");
        assert_eq!(frame_of(&again).rows, frame_of(&term).rows);
    }

    #[test]
    fn modes_a_program_set_survive() {
        let mut term = term();
        term.feed(b"\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b]0;the title\x07");
        let back = round_trip(&term);
        assert!(back.mouse_reporting());
        assert!(back.mode(2004));
        assert_eq!(back.title(), "the title");
    }

    #[test]
    fn compressed_history_comes_back_whole() {
        let mut term = Term::new(80, 24, 5000);
        for line in 0..4000 {
            term.feed(format!("compressed line {line}\r\n").as_bytes());
        }
        while term.compress_step() == Compression::Pending {}
        let mut back = Term::restore(&term.snapshot().unwrap(), 5000, IMAGES).unwrap();
        back.scroll(Scroll::Top);
        term.scroll(Scroll::Top);
        assert_eq!(text_of(&frame_of(&back)), text_of(&frame_of(&term)));
        assert_eq!(text_of(&frame_of(&back))[0], "compressed line 0");
    }

    #[test]
    fn garbage_is_refused_not_a_crash() {
        assert_eq!(Term::restore(b"", 1000, IMAGES).err(), Some(SnapshotError::Malformed));
        assert!(Term::restore(b"not a snapshot", 1000, IMAGES).is_err());
        let mut bytes = term().snapshot().unwrap();
        bytes.truncate(bytes.len() / 2);
        assert!(matches!(Term::restore(&bytes, 1000, IMAGES), Err(SnapshotError::Engine(_))));
    }

    /// The format promises nothing across commits: a blob of another engine
    /// is not handed to this one's decoder at all.
    #[test]
    fn a_snapshot_of_another_engine_is_refused() {
        let mut bytes = term().snapshot().unwrap();
        bytes[1] ^= 1;
        assert!(matches!(Term::restore(&bytes, 1000, IMAGES), Err(SnapshotError::OtherEngine(_))));
    }

    #[test]
    #[ignore = "measurement"]
    fn measure_ten_thousand_lines() {
        let mut term = Term::new(200, 50, 10_000);
        for line in 0..10_000 {
            term.feed(
                format!("\x1b[3{}mline {line} with some text to make it look like a build log\x1b[0m\r\n", line % 8)
                    .as_bytes(),
            );
        }
        let start = std::time::Instant::now();
        let bytes = term.snapshot().unwrap();
        let encoded = start.elapsed();
        let start = std::time::Instant::now();
        let back = Term::restore(&bytes, 10_000, IMAGES).unwrap();
        eprintln!("10k lines: {} KiB, encode {encoded:?}, decode {:?}", bytes.len() / 1024, start.elapsed());
        assert_eq!(back.scrollbar(), term.scrollbar());
    }

    #[test]
    #[ignore = "measurement"]
    fn measure_a_storage_full_of_pictures() {
        let mut term = Term::new(200, 50, 10_000);
        term.resize(200, 50, CellPixels { width: 10, height: 20 });
        term.set_image_storage_limit(64 * 1024 * 1024);
        // Fifteen of four megabytes each.
        let pixels = clipboard::base64(&vec![0x5a; 1024 * 1024 * 4]);
        for id in 1..=15 {
            term.feed(format!("\x1b_Ga=T,f=32,s=1024,v=1024,q=2,i={id},c=10,r=5;{pixels}\x1b\\\r\n").as_bytes());
        }
        assert_eq!(term.pictures().len(), 15);
        let start = std::time::Instant::now();
        let bytes = term.snapshot().unwrap();
        let encoded = start.elapsed();
        let start = std::time::Instant::now();
        let back = Term::restore(&bytes, 10_000, 64 * 1024 * 1024).unwrap();
        eprintln!("15 pictures: {} KiB, encode {encoded:?}, decode {:?}", bytes.len() / 1024, start.elapsed());
        assert_eq!(back.pictures().len(), 15);
    }
}

mod cell {
    //! The size of a cell, as a program hears of it.

    use super::clipboard::recording;
    use super::*;

    fn asked(term: &mut Term, seen: &std::sync::Mutex<super::clipboard::Seen>, query: &str) -> String {
        seen.lock().unwrap().replies.clear();
        term.feed(query.as_bytes());
        String::from_utf8_lossy(&seen.lock().unwrap().replies).into_owned()
    }

    #[test]
    fn a_program_that_asks_hears_the_cell_the_terminal_was_sized_with() {
        let (mut term, seen) = recording();
        assert_eq!(term.cell_pixels(), None);
        assert_eq!(asked(&mut term, &seen, "\x1b[16t"), "", "never sized: no cell to tell of");

        term.resize(100, 30, CellPixels { width: 9, height: 19 });
        assert_eq!(term.cell_pixels(), Some(CellPixels { width: 9, height: 19 }));
        assert_eq!(asked(&mut term, &seen, "\x1b[16t"), "\x1b[6;19;9t", "the cell: height, width");
        assert_eq!(asked(&mut term, &seen, "\x1b[14t"), "\x1b[4;570;900t", "the text area in pixels");
        assert_eq!(asked(&mut term, &seen, "\x1b[18t"), "\x1b[8;30;100t", "and in cells");

        // Another window's cell, the grid as it was.
        term.resize(100, 30, CellPixels { width: 12, height: 26 });
        assert_eq!(asked(&mut term, &seen, "\x1b[16t"), "\x1b[6;26;12t");
    }

    /// A cell of another size renumbers nothing: a selection, a search and
    /// the rows a client holds stay good across it.
    #[test]
    fn a_new_cell_alone_leaves_the_history_its_numbers() {
        let mut term = term();
        term.resize(80, 24, CellPixels::NOMINAL);
        let before = term.history_revision();
        term.resize(80, 24, CellPixels { width: 10, height: 20 });
        assert_eq!(term.history_revision(), before);
        term.resize(60, 24, CellPixels { width: 10, height: 20 });
        assert_ne!(term.history_revision(), before, "a reflow does");
    }
}

mod images {
    //! Pictures over the kitty graphics protocol.

    use super::clipboard::{base64, recording};
    use super::*;

    const CELL: CellPixels = CellPixels { width: 10, height: 20 };

    /// The pictures on the screen and in the history around it.
    fn placements(term: &Term) -> Vec<ImagePlacement> {
        frame_around(term, 1000).images
    }

    /// A terminal of 80 by 24 cells of ten by twenty pixels, and what it
    /// answers.
    fn sized() -> (Term, std::sync::Arc<std::sync::Mutex<super::clipboard::Seen>>) {
        let (mut term, seen) = recording();
        term.resize(80, 24, CELL);
        (term, seen)
    }

    fn replies(seen: &std::sync::Mutex<super::clipboard::Seen>) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut seen.lock().unwrap().replies)).into_owned()
    }

    /// `width` by `height` pixels of RGBA, each byte its own index, so that
    /// a byte read back says where it came from.
    fn rgba(width: usize, height: usize) -> Vec<u8> {
        (0..width * height * 4).map(|i| i as u8).collect()
    }

    fn png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(pixels).unwrap();
        out
    }

    /// One graphics command: its control keys and its payload, base64 as
    /// the protocol wants it.
    fn apc(control: &str, payload: &[u8]) -> Vec<u8> {
        format!("\x1b_G{control};{}\x1b\\", base64(payload)).into_bytes()
    }

    /// What a program does to learn whether it may draw: the query for one
    /// pixel, and the device attributes right behind it. A terminal that
    /// knows no pictures answers the second alone.
    fn asks_for_pictures() -> Vec<u8> {
        let mut bytes = apc("i=31,s=1,v=1,a=q,t=d,f=24", &[0, 0, 0]);
        bytes.extend_from_slice(b"\x1b[c");
        bytes
    }

    #[test]
    fn a_program_that_asks_is_told_there_are_pictures() {
        let (mut term, seen) = recording();
        term.feed(&asks_for_pictures());
        let replies = String::from_utf8_lossy(&seen.lock().unwrap().replies).into_owned();
        assert!(replies.starts_with("\x1b_Gi=31;OK\x1b\\"), "{replies:?}");
        assert!(replies.contains("\x1b[?"), "and the device attributes after it: {replies:?}");
    }

    /// `terminal.images.enabled: false` is a limit of zero: the query gets
    /// no answer at all — not an OK the screen would then fail to honour —
    /// and the device attributes behind it are answered as ever, which is
    /// the protocol's own way of saying no.
    #[test]
    fn with_no_storage_the_query_is_left_unanswered() {
        let (mut term, seen) = recording();
        term.set_image_storage_limit(0);
        term.feed(&asks_for_pictures());
        let replies = String::from_utf8_lossy(&seen.lock().unwrap().replies).into_owned();
        assert!(!replies.contains("\x1b_G"), "{replies:?}");
        assert!(replies.starts_with("\x1b[?"), "the device attributes alone: {replies:?}");

        // And back: the limit is live, not a property of a new terminal.
        seen.lock().unwrap().replies.clear();
        term.set_image_storage_limit(1024 * 1024);
        term.feed(&asks_for_pictures());
        let replies = String::from_utf8_lossy(&seen.lock().unwrap().replies).into_owned();
        assert!(replies.starts_with("\x1b_Gi=31;OK\x1b\\"), "{replies:?}");
    }

    /// The picture stands where the cursor stood, over the cells the
    /// program asked for, and its pixels come back as they were sent.
    #[test]
    fn a_picture_stands_where_the_cursor_stood() {
        let (mut term, seen) = sized();
        term.feed(b"one\r\ntwo\x1b[2;5H");
        let pixels = rgba(2, 2);
        term.feed(&apc("a=T,f=32,s=2,v=2,i=7,c=3,r=2", &pixels));
        assert_eq!(replies(&seen), "\x1b_Gi=7;OK\x1b\\");

        let placements = placements(&term);
        let [placement] = placements.as_slice() else { panic!("one placement: {placements:?}") };
        assert_ne!(placement.image, 0);
        assert_eq!(
            *placement,
            ImagePlacement {
                image: placement.image,
                row: 1,
                col: 4,
                cols: 3,
                rows: 2,
                x_offset: 0,
                y_offset: 0,
                width: 30,
                height: 40,
                source: SourceRect { x: 0, y: 0, width: 2, height: 2 },
                z: 0,
            }
        );
        let read = term.image(placement.image, |info, bytes| (info, bytes.to_vec()));
        assert_eq!(read, Some((ImageInfo { width: 2, height: 2, format: PixelFormat::Rgba }, pixels)));
        assert_eq!(term.image(placement.image + 1000, |_, _| ()), None, "no such picture");
    }

    /// A picture placed at its own size covers the cells its pixels need
    /// in the cell the terminal was sized with; an offset into the first
    /// cell, a part of the picture and a layer come through as asked.
    #[test]
    fn the_geometry_is_the_engines_in_the_terminals_cell() {
        let (mut term, _) = sized();
        // 12 by 21 pixels of grey in cells of 10 by 20: two cells each way.
        term.feed(&apc("a=T,f=24,s=12,v=21,i=1", &vec![7u8; 12 * 21 * 3]));
        let native = placements(&term)[0];
        assert_eq!((native.cols, native.rows, native.width, native.height), (2, 2, 12, 21));
        assert_eq!(term.image(native.image, |info, _| info.format), Some(PixelFormat::Rgb));

        term.feed(b"\x1b[5;1H");
        term.feed(&apc("a=T,f=32,s=8,v=8,i=2,c=4,r=1,X=3,Y=5,x=1,y=2,w=4,h=3,z=-7", &rgba(8, 8)));
        let placements = placements(&term);
        assert_eq!(placements.len(), 2);
        // Below the text first.
        let part = placements[0];
        assert_eq!((part.row, part.col, part.z), (4, 0, -7));
        assert_eq!((part.x_offset, part.y_offset), (3, 5));
        assert_eq!((part.cols, part.rows), (4, 1));
        assert_eq!((part.width, part.height), (40 - 3, 20 - 5), "the cells asked for, less the offset");
        assert_eq!(part.source, SourceRect { x: 1, y: 2, width: 4, height: 3 });
        assert_eq!(placements[1], native);
    }

    /// PNG is decoded here, by the callback the engine asks for: colour
    /// gets its alpha, grey is widened, and what comes back is always RGBA.
    #[test]
    fn png_is_decoded_into_rgba() {
        let (mut term, seen) = sized();
        let rgb = png(2, 1, png::ColorType::Rgb, &[10, 20, 30, 40, 50, 60]);
        term.feed(&apc("a=T,f=100,i=3", &rgb));
        assert_eq!(replies(&seen), "\x1b_Gi=3;OK\x1b\\");
        let key = placements(&term)[0].image;
        assert_eq!(
            term.image(key, |info, bytes| (info, bytes.to_vec())),
            Some((
                ImageInfo { width: 2, height: 1, format: PixelFormat::Rgba },
                vec![10, 20, 30, 255, 40, 50, 60, 255]
            ))
        );

        let grey = png(3, 1, png::ColorType::GrayscaleAlpha, &[1, 2, 3, 4, 5, 6]);
        term.feed(&apc("a=T,f=100,i=4", &grey));
        let key = placements(&term).iter().map(|p| p.image).max().unwrap();
        assert_eq!(
            term.image(key, |_, bytes| bytes.to_vec()),
            Some(vec![1, 1, 1, 2, 3, 3, 3, 4, 5, 5, 5, 6]),
            "grey with alpha, widened in place"
        );

        // A single grey pixel: the narrowest case of widening in place.
        term.feed(&apc("a=T,f=100,i=5", &png(1, 1, png::ColorType::Grayscale, &[9])));
        let key = placements(&term).iter().map(|p| p.image).max().unwrap();
        assert_eq!(term.image(key, |_, bytes| bytes.to_vec()), Some(vec![9, 9, 9, 255]));
    }

    /// Bytes from a program are not trusted: what is not PNG, and a PNG
    /// larger than any screen here keeps, is refused before its pixels are
    /// allocated — the program is told, and nothing is placed.
    #[test]
    fn a_png_that_cannot_be_kept_is_refused() {
        let (mut term, seen) = sized();
        term.feed(&apc("a=T,f=100,i=8", b"not a png at all"));
        assert!(replies(&seen).starts_with("\x1b_Gi=8;E"), "refused");
        // Cut in the middle of its pixels.
        let whole = png(4, 4, png::ColorType::Rgba, &rgba(4, 4));
        term.feed(&apc("a=T,f=100,i=9", &whole[..whole.len() - 20]));
        assert!(replies(&seen).starts_with("\x1b_Gi=9;E"), "refused");
        assert!(placements(&term).is_empty());

        // The header alone says twenty thousand pixels a side.
        let mut huge = Vec::new();
        png::Encoder::new(&mut huge, 20_000, 20_000).write_header().unwrap();
        term.feed(&apc("a=T,f=100,i=10", &huge));
        assert!(replies(&seen).starts_with("\x1b_Gi=10;E"), "refused");
        // Sixteen megabytes of pixels, where no terminal of this test
        // binary keeps more than the engine's ten: the decoder reads that
        // off the header and decodes nothing.
        let mut large = Vec::new();
        png::Encoder::new(&mut large, 2_000, 2_000).write_header().unwrap();
        term.feed(&apc("a=T,f=100,i=11", &large));
        assert!(replies(&seen).starts_with("\x1b_Gi=11;E"), "refused");
        assert!(placements(&term).is_empty());
    }

    /// Only pixels sent in the stream are taken. A file, a temporary file
    /// or shared memory would be read by the daemon, as itself and on its
    /// own machine — which over `ssh` is not where the program runs.
    #[test]
    fn a_picture_named_by_a_file_is_refused() {
        let (mut term, seen) = sized();
        let file = std::env::temp_dir().join(format!("molf-picture-{}.rgba", std::process::id()));
        std::fs::write(&file, rgba(2, 2)).unwrap();
        for (id, medium) in [(1, "f"), (2, "t"), (3, "s")] {
            term.feed(&apc(&format!("a=T,f=32,s=2,v=2,i={id},t={medium}"), file.to_string_lossy().as_bytes()));
            assert!(replies(&seen).starts_with(&format!("\x1b_Gi={id};E")), "medium {medium} refused");
        }
        let _ = std::fs::remove_file(&file);
        assert!(placements(&term).is_empty());
    }

    /// The row of a placement is absolute: output that scrolls it up and a
    /// viewport that moves over the history leave it its number — also
    /// when the picture is wholly outside the viewport, above or below,
    /// where the engine's header promises nothing and its code is held to
    /// what it does.
    #[test]
    fn a_placement_keeps_its_row_wherever_the_viewport_is() {
        let (mut term, _) = sized();
        term.feed(b"\x1b[3;1H");
        term.feed(&apc("a=T,f=32,s=2,v=2,i=1,c=2,r=2", &rgba(2, 2)));
        assert_eq!(placements(&term)[0].row, 2);

        // A hundred lines push it into the history: far above the viewport.
        for line in 0..100 {
            term.feed(format!("\r\nline {line}").as_bytes());
        }
        let bar = term.scrollbar();
        assert!(bar.offset > 50, "{bar:?}");
        let above = placements(&term);
        assert_eq!(above.len(), 1, "told of although the viewport does not show it");
        assert_eq!(above[0].row, 2, "the same row, counted from the top of the history");

        // The viewport on top of it, partly over it, and past it again.
        term.scroll(Scroll::Row(0));
        assert_eq!(placements(&term)[0].row, 2);
        term.scroll(Scroll::Row(3));
        assert_eq!(placements(&term)[0].row, 2, "its top row is above the viewport now");
        term.scroll(Scroll::Top);
        // A second one at the bottom of the screen: below a viewport that
        // looks at the top of the history.
        term.scroll(Scroll::Bottom);
        term.feed(&apc("a=T,f=32,s=2,v=2,i=2,c=1,r=1", &rgba(2, 2)));
        let low = placements(&term).iter().map(|p| p.row).max().unwrap();
        term.scroll(Scroll::Top);
        let rows: Vec<i64> = placements(&term).iter().map(|p| p.row).collect();
        assert_eq!(rows.len(), 2);
        assert!(rows.contains(&2) && rows.contains(&low), "{rows:?} with {low} below the viewport");
        assert!(low as u64 >= term.scrollbar().len, "it is below what the viewport shows");
    }

    /// Each screen has its pictures: a full-screen program hides the
    /// shell's and shows its own, and leaving it brings the shell's back
    /// as they were — the same stamps, so nobody fetches them again.
    #[test]
    fn the_alternate_screen_has_pictures_of_its_own() {
        let (mut term, _) = sized();
        term.feed(&apc("a=T,f=32,s=2,v=2,i=1", &rgba(2, 2)));
        let main = placements(&term);
        assert_eq!(main.len(), 1);

        term.feed(b"\x1b[?1049h");
        assert!(placements(&term).is_empty());
        assert_eq!(term.image(main[0].image, |_, _| ()), None, "not on this screen");
        term.feed(&apc("a=T,f=32,s=2,v=2,i=1", &rgba(2, 2)));
        let alternate = placements(&term);
        assert_eq!(alternate.len(), 1);
        assert_ne!(alternate[0].image, main[0].image, "the same number, another screen, another stamp");

        term.feed(b"\x1b[?1049l");
        assert_eq!(placements(&term), main);
    }

    /// The stamp names pixels, not the program's number: sent again under
    /// the same number, the picture is another one, and the old stamp names
    /// nothing. Deleted, it is gone.
    #[test]
    fn a_picture_sent_again_has_another_stamp() {
        let (mut term, _) = sized();
        term.feed(&apc("a=T,f=32,s=2,v=2,i=5,p=1", &rgba(2, 2)));
        let before = placements(&term)[0].image;
        term.feed(b"\x1b[1;1H");
        term.feed(&apc("a=T,f=32,s=2,v=2,i=5,p=1", &[9u8; 16]));
        let standing = placements(&term);
        assert_eq!(standing.len(), 1);
        let after = standing[0].image;
        assert!(after > before, "stamps only grow");
        assert_eq!(term.image(before, |_, _| ()), None);
        assert_eq!(term.image(after, |_, bytes| bytes.to_vec()), Some(vec![9u8; 16]));

        term.feed(b"\x1b_Ga=d,d=I,i=5\x1b\\");
        assert!(placements(&term).is_empty());
        assert_eq!(term.image(after, |_, _| ()), None);
    }

    /// The diacritics that number the rows and columns of a picture, from
    /// zero (kitty's `rowcolumn-diacritics.txt`).
    const NUMBERS: [char; 5] = ['\u{305}', '\u{30d}', '\u{30e}', '\u{310}', '\u{312}'];

    /// What a program prints on row `row` of picture `id` for `cols` cells.
    fn placeholders(id: u8, row: usize, cols: usize) -> String {
        let cells: String = (0..cols).map(|col| format!("\u{10eeee}{}{}", NUMBERS[row], NUMBERS[col])).collect();
        format!("\x1b[38;5;{id}m{cells}\x1b[39m")
    }

    /// Picture `id` of 40 by 60 pixels on four cells by three, which it
    /// fills exactly, printed from the third column of the current row on.
    fn by_placeholders(id: u8) -> Vec<u8> {
        let mut bytes = apc(&format!("a=T,U=1,q=2,f=32,s=40,v=60,i={id},c=4,r=3"), &rgba(40, 60));
        for row in 0..3 {
            bytes.extend_from_slice(format!("a {}b\r\n", placeholders(id, row, 4)).as_bytes());
        }
        bytes
    }

    /// A picture placed by Unicode placeholders, as Claude Code places its
    /// own, stands where its cells are, whole; the cells read as blanks,
    /// and it can be asked for as any other.
    #[test]
    fn a_picture_by_placeholders_stands_where_its_cells_are() {
        let (mut term, _) = sized();
        term.feed(b"one\r\n");
        term.feed(&by_placeholders(6));
        let shown = placements(&term);
        let [placement] = shown.as_slice() else { panic!("one picture: {shown:?}") };
        assert_eq!(
            *placement,
            ImagePlacement {
                image: placement.image,
                row: 1,
                col: 2,
                cols: 4,
                rows: 3,
                x_offset: 0,
                y_offset: 0,
                width: 40,
                height: 60,
                source: SourceRect { x: 0, y: 0, width: 40, height: 60 },
                z: -1,
            }
        );
        assert_eq!(text_of(&frame_of(&term))[1..4], ["a     b"; 3]);
        let copied = term.read_text(Pos { row: 0, col: 0 }, Pos { row: 3, col: 79 }).unwrap();
        assert_eq!(copied, "one\na     b\na     b\na     b");
        let picture_only = term.read_text(Pos { row: 1, col: 0 }, Pos { row: 1, col: 5 }).unwrap();
        assert_eq!(picture_only, "a", "no blanks at the end of a line");
        assert_eq!(term.pictures(), [placement.image]);
        assert_eq!(term.image(placement.image, |_, bytes| bytes.to_vec()), Some(rgba(40, 60)));
    }

    /// It scrolls with its cells, and what of it is beyond the rows asked
    /// about is left out; deleted, it is gone though the cells stay.
    #[test]
    fn a_picture_by_placeholders_goes_with_its_cells() {
        let (mut term, _) = sized();
        term.feed(&by_placeholders(6));
        let whole = placements(&term);
        term.feed("\r\n".repeat(22).as_bytes());
        assert_eq!(term.scrollbar().offset, 2);
        assert_eq!(placements(&term), whole, "the row it had, half of it in the history");

        let [part] = frame_of(&term).images[..] else { panic!("one part on the screen") };
        assert_eq!((part.row, part.rows, part.height), (2, 1, 20));
        assert_eq!(part.source, SourceRect { x: 0, y: 40, width: 40, height: 20 });
        assert_eq!(term.pictures(), [part.image], "one picture, wherever it stands");

        term.feed(b"\x1b_Ga=d,d=I,i=6,q=2\x1b\\");
        assert!(placements(&term).is_empty());
        assert!(term.pictures().is_empty());
    }

    /// The same rows of a picture printed one under the other, or two
    /// pictures, are not one.
    #[test]
    fn only_what_continues_is_joined() {
        let (mut term, _) = sized();
        term.feed(&by_placeholders(6));
        term.feed(&by_placeholders(7));
        term.feed(format!("a {}\r\n", placeholders(7, 1, 4)).as_bytes());
        term.feed(format!("a {}\r\n", placeholders(7, 1, 4)).as_bytes());
        let shown = placements(&term);
        let rows: Vec<(i64, u32)> = shown.iter().map(|p| (p.row, p.rows)).collect();
        assert_eq!(rows, [(0, 3), (3, 3), (6, 1), (7, 1)]);
        assert_eq!(term.pictures().len(), 2);
    }

    /// A picture that does not fill its cells is centred in them, with
    /// whole rows of blanks and strips of uneven pixels: still one.
    #[test]
    fn a_centred_picture_is_one_piece() {
        let (mut term, _) = sized();
        term.feed(&apc("a=T,U=1,q=2,f=24,s=37,v=11,i=6,c=5,r=5", &[7; 37 * 11 * 3]));
        for row in 0..5 {
            term.feed(format!("{}\r\n", placeholders(6, row, 5)).as_bytes());
        }
        let shown = placements(&term);
        let [placement] = shown.as_slice() else { panic!("one picture: {shown:?}") };
        assert_eq!((placement.width, placement.source.width, placement.source.height), (50, 37, 11));
        assert!(placement.height.abs_diff(15) <= 1, "{placement:?}");
        let top = placement.row as u32 * 20 + placement.y_offset;
        assert!((top + placement.height / 2).abs_diff(50) <= 1, "in the middle of five rows: {placement:?}");
    }

    /// Both kinds come back from a snapshot, pixels and all.
    #[test]
    fn pictures_come_back_from_a_snapshot() {
        let (mut term, _) = sized();
        term.feed(&by_placeholders(6));
        term.feed(&apc("a=T,f=32,s=2,v=2,i=7,c=3,r=2", &rgba(2, 2)));
        let blob = term.snapshot().unwrap();
        let back = Term::restore(&blob, 1000, 1024 * 1024).unwrap();
        let place = |p: &ImagePlacement| ImagePlacement { image: 0, ..*p };
        let (was, is) = (placements(&term), placements(&back));
        assert_eq!(is.iter().map(place).collect::<Vec<_>>(), was.iter().map(place).collect::<Vec<_>>());
        assert_eq!(back.image(is[0].image, |_, bytes| bytes.to_vec()), Some(rgba(40, 60)));

        let none = Term::restore(&blob, 1000, 0).unwrap();
        assert!(placements(&none).is_empty(), "no storage, no pictures");
    }

    /// Two walks over the same pictures give the same list: the engine
    /// keeps placements in a hash map, and a set that reordered itself
    /// would read as news on every frame.
    #[test]
    fn the_order_of_placements_does_not_change_between_walks() {
        let (mut term, _) = sized();
        for id in 1..=20 {
            term.feed(format!("\x1b[{};{}H", id, id).as_bytes());
            term.feed(&apc(&format!("a=T,f=32,s=1,v=1,i={id},z={}", id % 3 - 1), &[1, 2, 3, 4]));
        }
        let first = placements(&term);
        assert_eq!(first.len(), 20);
        assert!(first.windows(2).all(|pair| pair[0].z <= pair[1].z), "lower layers first");
        for _ in 0..5 {
            assert_eq!(placements(&term), first);
        }
    }

    /// Turned off, the pictures there were are gone with it.
    #[test]
    fn no_storage_keeps_no_pictures() {
        let (mut term, _) = sized();
        term.feed(&apc("a=T,f=32,s=2,v=2,i=1", &rgba(2, 2)));
        assert_eq!(placements(&term).len(), 1);
        term.set_image_storage_limit(0);
        assert!(placements(&term).is_empty());
    }
}
