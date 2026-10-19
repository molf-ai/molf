//! Input travelling towards the program: keys, the mouse, a paste, focus.
//!
//! All four are encoded by the engine, because all four depend on modes only
//! the engine knows — kitty keyboard flags, application cursor keys,
//! `modifyOtherKeys`, the mouse tracking mode and format, bracketed paste,
//! focus reporting. A host that kept its own table would be keeping a second
//! copy of that state, one escape sequence behind (T20).

use std::ffi::c_void;
use std::os::raw::c_int;

use crate::{OUT_OF_SPACE, Result_, SUCCESS, Term, Terminal};

/// Modifier bits of a key or mouse event. The values are the engine's own low
/// four bits, which is a convenience and not a contract: nothing outside this
/// module relies on it.
pub mod mods {
    pub const SHIFT: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const ALT: u8 = 4;
    /// `cmd` on macOS, `super` elsewhere.
    pub const SUPER: u8 = 8;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

/// A key as GPUI names it: `a`, `enter`, `f5`, `pageup`, `;`.
///
/// `text` is what the key would type with the current layout (`key_char`),
/// absent for keys that type nothing and for most `ctrl` combinations.
#[derive(Debug, Clone, Copy)]
pub struct KeyEvent<'a> {
    pub key: &'a str,
    pub mods: u8,
    pub text: Option<&'a str>,
    pub action: KeyAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// The wheel is four buttons, as it is on the wire of every mouse protocol: a
/// notch is a press with no release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    /// Motion with nothing held.
    None,
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// Position in pixels from the grid's top-left corner, plus the cell size the
/// window drew with: SGR-pixel reporting needs the former, every other format
/// the latter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouseEvent {
    pub action: MouseAction,
    pub button: MouseButton,
    pub mods: u8,
    pub x: f32,
    pub y: f32,
    pub cell_width: f32,
    pub cell_height: f32,
}

type KeyEncoder = *mut c_void;
type KeyEventHandle = *mut c_void;
type MouseEncoder = *mut c_void;
type MouseEventHandle = *mut c_void;

// GhosttyKeyAction
const KEY_ACTION_RELEASE: c_int = 0;
const KEY_ACTION_PRESS: c_int = 1;
const KEY_ACTION_REPEAT: c_int = 2;

// GhosttyMouseAction
const MOUSE_ACTION_PRESS: c_int = 0;
const MOUSE_ACTION_RELEASE: c_int = 1;
const MOUSE_ACTION_MOTION: c_int = 2;

// GhosttyMouseButton. Four to seven are the wheel: up, down, left, right.
const MOUSE_BUTTON_LEFT: c_int = 1;
const MOUSE_BUTTON_RIGHT: c_int = 2;
const MOUSE_BUTTON_MIDDLE: c_int = 3;
const MOUSE_BUTTON_FOUR: c_int = 4;
const MOUSE_BUTTON_FIVE: c_int = 5;
const MOUSE_BUTTON_SIX: c_int = 6;
const MOUSE_BUTTON_SEVEN: c_int = 7;

// GhosttyMouseEncoderOption
const MOUSE_OPT_SIZE: c_int = 2;
const MOUSE_OPT_ANY_BUTTON_PRESSED: c_int = 3;

// GhosttyFocusEvent
const FOCUS_GAINED: c_int = 0;
const FOCUS_LOST: c_int = 1;

/// `GhosttyMouseEncoderSize`.
#[repr(C)]
pub(crate) struct MouseEncoderSize {
    size: usize,
    screen_width: u32,
    screen_height: u32,
    cell_width: u32,
    cell_height: u32,
    padding_top: u32,
    padding_bottom: u32,
    padding_right: u32,
    padding_left: u32,
}

/// `GhosttyMousePosition`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct MousePosition {
    x: f32,
    y: f32,
}

unsafe extern "C" {
    fn ghostty_key_encoder_new(allocator: *const c_void, encoder: *mut KeyEncoder) -> Result_;
    fn ghostty_key_encoder_free(encoder: KeyEncoder);
    fn ghostty_key_encoder_setopt(encoder: KeyEncoder, option: c_int, value: *const c_void);
    fn ghostty_key_encoder_setopt_from_terminal(encoder: KeyEncoder, terminal: Terminal);
    fn ghostty_key_encoder_encode(
        encoder: KeyEncoder,
        event: KeyEventHandle,
        out_buf: *mut u8,
        out_buf_size: usize,
        out_len: *mut usize,
    ) -> Result_;

    fn ghostty_key_event_new(allocator: *const c_void, event: *mut KeyEventHandle) -> Result_;
    fn ghostty_key_event_free(event: KeyEventHandle);
    fn ghostty_key_event_set_action(event: KeyEventHandle, action: c_int);
    fn ghostty_key_event_set_key(event: KeyEventHandle, key: c_int);
    fn ghostty_key_event_set_mods(event: KeyEventHandle, mods: u16);
    fn ghostty_key_event_set_consumed_mods(event: KeyEventHandle, mods: u16);
    fn ghostty_key_event_set_composing(event: KeyEventHandle, composing: bool);
    fn ghostty_key_event_set_utf8(event: KeyEventHandle, utf8: *const u8, len: usize);
    fn ghostty_key_event_set_unshifted_codepoint(event: KeyEventHandle, codepoint: u32);

    fn ghostty_mouse_encoder_new(allocator: *const c_void, encoder: *mut MouseEncoder) -> Result_;
    fn ghostty_mouse_encoder_free(encoder: MouseEncoder);
    fn ghostty_mouse_encoder_setopt(encoder: MouseEncoder, option: c_int, value: *const c_void);
    fn ghostty_mouse_encoder_setopt_from_terminal(encoder: MouseEncoder, terminal: Terminal);
    fn ghostty_mouse_encoder_encode(
        encoder: MouseEncoder,
        event: MouseEventHandle,
        out_buf: *mut u8,
        out_buf_size: usize,
        out_len: *mut usize,
    ) -> Result_;

    fn ghostty_mouse_event_new(allocator: *const c_void, event: *mut MouseEventHandle) -> Result_;
    fn ghostty_mouse_event_free(event: MouseEventHandle);
    fn ghostty_mouse_event_set_action(event: MouseEventHandle, action: c_int);
    fn ghostty_mouse_event_set_button(event: MouseEventHandle, button: c_int);
    fn ghostty_mouse_event_clear_button(event: MouseEventHandle);
    fn ghostty_mouse_event_set_mods(event: MouseEventHandle, mods: u16);
    fn ghostty_mouse_event_set_position(event: MouseEventHandle, position: MousePosition);

    fn ghostty_paste_encode(
        data: *mut u8,
        data_len: usize,
        bracketed: bool,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> Result_;
    fn ghostty_focus_encode(event: c_int, buf: *mut u8, buf_len: usize, out_written: *mut usize) -> Result_;
}

/// `GHOSTTY_KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT`: the one encoder option the
/// terminal's modes cannot tell, so it is set after them on every press.
const KEY_OPT_MACOS_OPTION_AS_ALT: c_int = 6;

/// What the Option key is on macOS (`GhosttyOptionAsAlt`): Alt, which puts an
/// escape before the key, or the layout's dead key and special characters,
/// as everywhere else on a Mac. Read on macOS only; Alt is Alt elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum OptionAsAlt {
    #[default]
    False = 0,
    True = 1,
    Left = 2,
    Right = 3,
}

/// The encoders and the two reusable event objects, made once: a key press
/// should not cost four allocations.
pub(crate) struct Encoders {
    key: KeyEncoder,
    option_as_alt: OptionAsAlt,
    key_event: KeyEventHandle,
    mouse: MouseEncoder,
    mouse_event: MouseEventHandle,
    /// The cell of the last mouse report, so a drag reports a cell once and
    /// not at every pixel. The engine's encoder can keep this itself, but it
    /// forgets on every `setopt_from_terminal` and every size it is given —
    /// and both are needed per event, there being no notice of a mode change.
    last_cell: Option<(u32, u32)>,
}

impl Encoders {
    pub(crate) fn new() -> Self {
        let mut encoders = Self {
            key: std::ptr::null_mut(),
            option_as_alt: OptionAsAlt::default(),
            key_event: std::ptr::null_mut(),
            mouse: std::ptr::null_mut(),
            mouse_event: std::ptr::null_mut(),
            last_cell: None,
        };
        unsafe {
            assert_eq!(ghostty_key_encoder_new(std::ptr::null(), &mut encoders.key), SUCCESS, "key encoder");
            assert_eq!(ghostty_key_event_new(std::ptr::null(), &mut encoders.key_event), SUCCESS, "key event");
            assert_eq!(ghostty_mouse_encoder_new(std::ptr::null(), &mut encoders.mouse), SUCCESS, "mouse encoder");
            assert_eq!(ghostty_mouse_event_new(std::ptr::null(), &mut encoders.mouse_event), SUCCESS, "mouse event");
        }
        encoders
    }
}

impl Drop for Encoders {
    fn drop(&mut self) {
        unsafe {
            ghostty_mouse_event_free(self.mouse_event);
            ghostty_mouse_encoder_free(self.mouse);
            ghostty_key_event_free(self.key_event);
            ghostty_key_encoder_free(self.key);
        }
    }
}

/// What the engine's key event is built from.
struct Resolved {
    key: c_int,
    /// The character the key types with no modifier held; zero for keys that
    /// type nothing. The kitty protocol reports this one, never the shifted.
    unshifted: u32,
    mods: u16,
    consumed: u16,
    text: Option<String>,
}

impl Term {
    /// Bytes for the pty, possibly none: a release means nothing to a program
    /// that did not ask for the kitty protocol's event reporting.
    pub fn encode_key(&mut self, event: &KeyEvent) -> Vec<u8> {
        let resolved = resolve(event);
        let action = match event.action {
            KeyAction::Press => KEY_ACTION_PRESS,
            KeyAction::Repeat => KEY_ACTION_REPEAT,
            KeyAction::Release => KEY_ACTION_RELEASE,
        };
        let bytes = self.encode_resolved(&resolved, action, resolved.mods);

        // The engine follows kitty and fixterms even for a program that asked
        // for neither: `ctrl-shift-t` comes out as `CSI 116;6 u` and `ctrl-[`
        // as `CSI 91;5 u`, which a legacy readline prints as text. Every
        // terminal before kitty sent `ctrl-t` and `ESC` there, and a program
        // that wants the distinction has a way to ask — kitty flags or
        // `modifyOtherKeys`, both of which take other branches of the encoder
        // and never reach this one. What the engine says about any other key
        // is left as it is.
        if self.kitty_keyboard_flags() != 0 || !is_csi_u(&bytes) {
            return bytes;
        }
        let shift = mods::SHIFT as u16;
        if resolved.mods & shift != 0 {
            let unshifted = self.encode_resolved(&resolved, action, resolved.mods & !shift);
            if !is_csi_u(&unshifted) {
                return unshifted;
            }
        }
        let held = resolved.mods & !shift;
        let c0 = match char::from_u32(resolved.unshifted) {
            Some('i') => Some(b'\t'),
            Some('m') => Some(b'\r'),
            Some('[') => Some(0x1b),
            _ => None,
        };
        match c0 {
            Some(byte) if held == mods::CTRL as u16 => vec![byte],
            Some(byte) if held == (mods::CTRL | mods::ALT) as u16 => vec![0x1b, byte],
            _ => bytes,
        }
    }

    /// Whether Option is Alt on macOS; nothing changes elsewhere.
    pub fn set_option_as_alt(&mut self, option_as_alt: OptionAsAlt) {
        self.encoders.option_as_alt = option_as_alt;
    }

    fn encode_resolved(&mut self, resolved: &Resolved, action: c_int, mods: u16) -> Vec<u8> {
        let encoders = &self.encoders;
        let option_as_alt = encoders.option_as_alt as c_int;
        // With shift taken away the text has to be what the key types without
        // it, or the engine would still see an upper-case letter.
        let lowered;
        let text = match &resolved.text {
            Some(text) if mods != resolved.mods => {
                lowered = text.to_lowercase();
                Some(lowered.as_str())
            }
            Some(text) => Some(text.as_str()),
            None => None,
        };
        unsafe {
            // Every time, not on a change notification: there is none, and
            // reading five flags is cheaper than being one mode behind.
            ghostty_key_encoder_setopt_from_terminal(encoders.key, self.raw);
            // Reset by the call above, which cannot know it (encoder.h).
            ghostty_key_encoder_setopt(
                encoders.key,
                KEY_OPT_MACOS_OPTION_AS_ALT,
                &option_as_alt as *const c_int as *const c_void,
            );
            ghostty_key_event_set_action(encoders.key_event, action);
            ghostty_key_event_set_key(encoders.key_event, resolved.key);
            ghostty_key_event_set_mods(encoders.key_event, mods);
            ghostty_key_event_set_consumed_mods(encoders.key_event, resolved.consumed & mods);
            ghostty_key_event_set_composing(encoders.key_event, false);
            ghostty_key_event_set_unshifted_codepoint(encoders.key_event, resolved.unshifted);
            // The event borrows the text; `text` outlives the encode below.
            match text {
                Some(text) => ghostty_key_event_set_utf8(encoders.key_event, text.as_ptr(), text.len()),
                None => ghostty_key_event_set_utf8(encoders.key_event, std::ptr::null(), 0),
            }
            let out = encode_with(|buf, cap, len| {
                ghostty_key_encoder_encode(encoders.key, encoders.key_event, buf, cap, len)
            });
            // Do not leave a pointer to a dead string inside a live object.
            ghostty_key_event_set_utf8(encoders.key_event, std::ptr::null(), 0);
            out
        }
    }

    /// Bytes for the pty; none unless the program turned a mouse mode on, and
    /// none for a motion inside the cell already reported.
    pub fn encode_mouse(&mut self, event: &MouseEvent) -> Vec<u8> {
        let encoders = &self.encoders;
        let (cols, rows) = self.size();
        // The encoder takes whole-pixel cells, as Ghostty's own grid has, but
        // the window's cell is the font's advance, 7.8 px for Lilex at 13.
        // Truncated, the error adds up along the row — three columns by the
        // 27th — so the position is rescaled into a grid of whole cells
        // instead: the cell under the pointer stays the one it is drawn on.
        let (x, cell_width) = whole_cells(event.x, event.cell_width);
        let (y, cell_height) = whole_cells(event.y, event.cell_height);
        let size = MouseEncoderSize {
            size: std::mem::size_of::<MouseEncoderSize>(),
            screen_width: cols as u32 * cell_width,
            screen_height: rows as u32 * cell_height,
            cell_width,
            cell_height,
            padding_top: 0,
            padding_bottom: 0,
            padding_right: 0,
            padding_left: 0,
        };
        let action = match event.action {
            MouseAction::Press => MOUSE_ACTION_PRESS,
            MouseAction::Release => MOUSE_ACTION_RELEASE,
            MouseAction::Motion => MOUSE_ACTION_MOTION,
        };
        let button = match event.button {
            MouseButton::None => None,
            MouseButton::Left => Some(MOUSE_BUTTON_LEFT),
            MouseButton::Middle => Some(MOUSE_BUTTON_MIDDLE),
            MouseButton::Right => Some(MOUSE_BUTTON_RIGHT),
            MouseButton::WheelUp => Some(MOUSE_BUTTON_FOUR),
            MouseButton::WheelDown => Some(MOUSE_BUTTON_FIVE),
            MouseButton::WheelLeft => Some(MOUSE_BUTTON_SIX),
            MouseButton::WheelRight => Some(MOUSE_BUTTON_SEVEN),
        };
        // A drag that leaves the grid is still reported while a button is
        // held; the event itself says whether one is.
        let pressed = button.is_some() && event.action != MouseAction::Release;

        // Pixel reporting is the one format where a move inside a cell is news.
        let cell = ((x.max(0.0) as u32) / cell_width, (y.max(0.0) as u32) / cell_height);
        if event.action == MouseAction::Motion
            && self.encoders.last_cell == Some(cell)
            && !self.mode(MODE_SGR_PIXELS_MOUSE)
        {
            return Vec::new();
        }

        let bytes = unsafe {
            ghostty_mouse_encoder_setopt_from_terminal(encoders.mouse, self.raw);
            ghostty_mouse_encoder_setopt(
                encoders.mouse,
                MOUSE_OPT_SIZE,
                &size as *const MouseEncoderSize as *const c_void,
            );
            ghostty_mouse_encoder_setopt(
                encoders.mouse,
                MOUSE_OPT_ANY_BUTTON_PRESSED,
                &pressed as *const bool as *const c_void,
            );
            ghostty_mouse_event_set_action(encoders.mouse_event, action);
            match button {
                Some(button) => ghostty_mouse_event_set_button(encoders.mouse_event, button),
                None => ghostty_mouse_event_clear_button(encoders.mouse_event),
            }
            ghostty_mouse_event_set_mods(encoders.mouse_event, (event.mods & 0x0f) as u16);
            ghostty_mouse_event_set_position(encoders.mouse_event, MousePosition { x, y });
            encode_with(|buf, cap, len| {
                ghostty_mouse_encoder_encode(encoders.mouse, encoders.mouse_event, buf, cap, len)
            })
        };
        if !bytes.is_empty() {
            self.encoders.last_cell = Some(cell);
        }
        bytes
    }

    /// The paste as the program must receive it: between the bracketed-paste
    /// markers if it enabled mode 2004, and with newlines as carriage returns
    /// if it did not. Control bytes that could end the bracket early or run a
    /// command are blanked by the engine either way.
    pub fn encode_paste(&self, data: &[u8]) -> Vec<u8> {
        let bracketed = self.bracketed_paste();
        // The encoder edits its input in place.
        let mut data = data.to_vec();
        let mut out = vec![0u8; data.len() + 16];
        let mut written = 0usize;
        let mut rc = unsafe {
            ghostty_paste_encode(data.as_mut_ptr(), data.len(), bracketed, out.as_mut_ptr(), out.len(), &mut written)
        };
        if rc == OUT_OF_SPACE {
            out.resize(written, 0);
            rc = unsafe {
                ghostty_paste_encode(
                    data.as_mut_ptr(),
                    data.len(),
                    bracketed,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                )
            };
        }
        assert_eq!(rc, SUCCESS, "ghostty_paste_encode");
        out.truncate(written);
        out
    }

    /// True while the program has bracketed paste on (mode 2004): what
    /// [`encode_paste`](Self::encode_paste) frames, and what a frame carries
    /// so that a window knows whether a paste of several lines can run
    /// anything ([`Frame::bracketed_paste`](crate::Frame::bracketed_paste)).
    pub fn bracketed_paste(&self) -> bool {
        self.mode(MODE_BRACKETED_PASTE)
    }

    /// `CSI I` / `CSI O`, and only for a program that asked (mode 1004).
    pub fn encode_focus(&self, focused: bool) -> Vec<u8> {
        if !self.mode(MODE_FOCUS_EVENT) {
            return Vec::new();
        }
        let event = if focused { FOCUS_GAINED } else { FOCUS_LOST };
        unsafe { encode_with(|buf, cap, len| ghostty_focus_encode(event, buf, cap, len)) }
    }
}

// GhosttyMode: the number, with the top bit set for ANSI modes. Both are DEC.
const MODE_FOCUS_EVENT: u16 = 1004;
const MODE_SGR_PIXELS_MOUSE: u16 = 1016;
const MODE_BRACKETED_PASTE: u16 = 2004;

/// Run one of the engine's "write into my buffer" encoders. Almost every
/// sequence fits the stack buffer; the ones that do not say how much they need.
unsafe fn encode_with(mut encode: impl FnMut(*mut u8, usize, *mut usize) -> Result_) -> Vec<u8> {
    let mut buf = [0u8; 128];
    let mut len = 0usize;
    match encode(buf.as_mut_ptr(), buf.len(), &mut len) {
        SUCCESS => buf[..len].to_vec(),
        OUT_OF_SPACE => {
            let mut big = vec![0u8; len];
            let mut written = 0usize;
            if encode(big.as_mut_ptr(), big.len(), &mut written) == SUCCESS {
                big.truncate(written);
                big
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

/// `ESC [ digits ; digits u` — the fixterms form the legacy encoder falls back
/// to. Kitty sequences have the same shape, which is why the caller checks
/// the kitty flags first.
fn is_csi_u(bytes: &[u8]) -> bool {
    bytes.len() > 3
        && bytes.starts_with(b"\x1b[")
        && bytes.ends_with(b"u")
        && bytes[2..bytes.len() - 1].iter().all(|b| b.is_ascii_digit() || *b == b';')
}

/// GPUI's vocabulary into the engine's.
///
/// GPUI names a key by what it types on a US layout, lower-cased, and drops
/// `shift` from the modifiers when the name is already the shifted symbol
/// (`:` and not `shift-;`). The engine wants the physical key, the modifiers
/// actually held and which of them were spent producing the text. Going from
/// one to the other takes the same assumption GPUI made: a US layout. For a
/// symbol the layout puts elsewhere this reports a different physical key
/// than the one pressed, which only kitty's `report_alternates` can notice.
fn resolve(event: &KeyEvent) -> Resolved {
    let mut mods = (event.mods & 0x0f) as u16;
    let shift = mods::SHIFT as u16;
    // Control characters are never text: the engine derives them from the
    // key and the modifiers, and says so in its header.
    let text = event.text.filter(|text| !text.is_empty() && !text.chars().any(char::is_control));

    if let Some(key) = named_key(event.key) {
        // `space` is the one named key that types something.
        let unshifted = if key == KEY_SPACE { ' ' as u32 } else { 0 };
        let text = text.map(str::to_string).or_else(|| (key == KEY_SPACE).then(|| " ".to_string()));
        return Resolved { key, unshifted, mods, consumed: 0, text };
    }

    let mut chars = event.key.chars();
    let (Some(name), None) = (chars.next(), chars.next()) else {
        // A name we do not know, or no name at all (committed IME text): the
        // text, if any, goes through as text.
        return Resolved { key: KEY_UNIDENTIFIED, unshifted: 0, mods, consumed: 0, text: text.map(str::to_string) };
    };

    let (key, base) = match printable_key(name) {
        Some((key, base)) => {
            if base != name {
                // `:` arrives without `shift`; it was held, and it was spent.
                mods |= shift;
            }
            (key, base)
        }
        None => (KEY_UNIDENTIFIED, name),
    };

    // What the layout types without shift: the text itself when shift is not
    // held (`я` for the key GPUI calls `z`), its lower case when it is. On
    // macOS the text under Option is what Option composed (`å` for alt-a),
    // and the key's own character is the name GPUI gave: that stays the
    // unshifted codepoint, which is what the escape prefix is put before.
    let option_composed = cfg!(target_os = "macos") && mods & mods::ALT as u16 != 0;
    let typed = text.filter(|_| !option_composed).and_then(|text| {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    });
    let unshifted = match typed {
        Some(c) if base == name && mods & shift == 0 => c,
        Some(c) if base == name => single_lowercase(c).unwrap_or(base),
        _ => base,
    };

    // The engine needs the unmodified character even when the platform gave
    // none, which is the usual case under `ctrl`.
    let text = match text {
        Some(text) => text.to_string(),
        None if mods & shift != 0 && base == name => name.to_uppercase().collect(),
        None => name.to_string(),
    };

    // Shift was spent if it changed what was typed; `shift-space` types the
    // same space and stays a modifier, which kitty reports.
    let consumed = if mods & shift != 0 && text.chars().ne(std::iter::once(unshifted)) { shift } else { 0 };

    Resolved { key, unshifted: unshifted as u32, mods, consumed, text: Some(text) }
}

/// A pixel coordinate and a fractional cell size, restated in a grid whose
/// cell is the nearest whole pixel: the column is the same, and a pixel report
/// is off by less than a pixel per cell.
fn whole_cells(at: f32, cell: f32) -> (f32, u32) {
    let cell = cell.max(1.0);
    let whole = cell.round();
    (at * whole / cell, whole as u32)
}

fn single_lowercase(c: char) -> Option<char> {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

// GhosttyKey. The enum is sequential in the header, so the numbers are
// positions; `the_key_numbers_match_the_engine` checks them against the
// engine's own manifest, and the encoding tests against its behaviour.
const KEY_UNIDENTIFIED: c_int = 0;
const KEY_BACKQUOTE: c_int = 1;
const KEY_BACKSLASH: c_int = 2;
const KEY_BRACKET_LEFT: c_int = 3;
const KEY_BRACKET_RIGHT: c_int = 4;
const KEY_COMMA: c_int = 5;
const KEY_DIGIT_0: c_int = 6;
const KEY_EQUAL: c_int = 16;
const KEY_A: c_int = 20;
const KEY_MINUS: c_int = 46;
const KEY_PERIOD: c_int = 47;
const KEY_QUOTE: c_int = 48;
const KEY_SEMICOLON: c_int = 49;
const KEY_SLASH: c_int = 50;
const KEY_BACKSPACE: c_int = 53;
const KEY_CAPS_LOCK: c_int = 54;
const KEY_CONTEXT_MENU: c_int = 55;
const KEY_ENTER: c_int = 58;
const KEY_SPACE: c_int = 63;
const KEY_TAB: c_int = 64;
const KEY_DELETE: c_int = 68;
const KEY_END: c_int = 69;
const KEY_HELP: c_int = 70;
const KEY_HOME: c_int = 71;
const KEY_INSERT: c_int = 72;
const KEY_PAGE_DOWN: c_int = 73;
const KEY_PAGE_UP: c_int = 74;
const KEY_ARROW_DOWN: c_int = 75;
const KEY_ARROW_LEFT: c_int = 76;
const KEY_ARROW_RIGHT: c_int = 77;
const KEY_ARROW_UP: c_int = 78;
const KEY_NUM_LOCK: c_int = 79;
const KEY_NUMPAD_ADD: c_int = 90;
const KEY_NUMPAD_DECIMAL: c_int = 95;
const KEY_NUMPAD_DIVIDE: c_int = 96;
const KEY_NUMPAD_MULTIPLY: c_int = 104;
const KEY_NUMPAD_SUBTRACT: c_int = 107;
const KEY_NUMPAD_SEPARATOR: c_int = 108;
const KEY_NUMPAD_BEGIN: c_int = 113;
const KEY_ESCAPE: c_int = 120;
const KEY_F1: c_int = 121;
const KEY_PRINT_SCREEN: c_int = 148;
const KEY_SCROLL_LOCK: c_int = 149;
const KEY_PAUSE: c_int = 150;

/// Keys GPUI names with a word. The keypad is mostly absent on purpose: GPUI
/// strips the `kp_` prefix, so keypad `enter` and `1` arrive as the main
/// keys and application keypad mode cannot tell them apart. The few names
/// only a keypad produces are kept.
fn named_key(name: &str) -> Option<c_int> {
    Some(match name {
        "enter" => KEY_ENTER,
        "tab" => KEY_TAB,
        "backspace" => KEY_BACKSPACE,
        "escape" => KEY_ESCAPE,
        "space" => KEY_SPACE,
        "delete" => KEY_DELETE,
        "insert" => KEY_INSERT,
        "home" => KEY_HOME,
        "end" => KEY_END,
        "pageup" => KEY_PAGE_UP,
        "pagedown" => KEY_PAGE_DOWN,
        "up" => KEY_ARROW_UP,
        "down" => KEY_ARROW_DOWN,
        "left" => KEY_ARROW_LEFT,
        "right" => KEY_ARROW_RIGHT,
        "help" => KEY_HELP,
        "menu" => KEY_CONTEXT_MENU,
        "print" => KEY_PRINT_SCREEN,
        "pause" => KEY_PAUSE,
        "scroll_lock" => KEY_SCROLL_LOCK,
        "caps_lock" => KEY_CAPS_LOCK,
        "num_lock" => KEY_NUM_LOCK,
        "add" => KEY_NUMPAD_ADD,
        "subtract" => KEY_NUMPAD_SUBTRACT,
        "multiply" => KEY_NUMPAD_MULTIPLY,
        "divide" => KEY_NUMPAD_DIVIDE,
        "decimal" => KEY_NUMPAD_DECIMAL,
        "separator" => KEY_NUMPAD_SEPARATOR,
        "begin" => KEY_NUMPAD_BEGIN,
        _ => {
            let number: c_int = name.strip_prefix('f')?.parse().ok()?;
            // The engine knows F1 to F25.
            if !(1..=25).contains(&number) || name.len() > 3 || name.starts_with("f0") {
                return None;
            }
            KEY_F1 + number - 1
        }
    })
}

/// The physical key and the unshifted character for a printable ASCII name,
/// by the US layout.
fn printable_key(name: char) -> Option<(c_int, char)> {
    const SHIFTED_DIGITS: &str = ")!@#$%^&*(";
    Some(match name {
        'a'..='z' => (KEY_A + (name as c_int - 'a' as c_int), name),
        '0'..='9' => (KEY_DIGIT_0 + (name as c_int - '0' as c_int), name),
        '`' | '~' => (KEY_BACKQUOTE, '`'),
        '\\' | '|' => (KEY_BACKSLASH, '\\'),
        '[' | '{' => (KEY_BRACKET_LEFT, '['),
        ']' | '}' => (KEY_BRACKET_RIGHT, ']'),
        ',' | '<' => (KEY_COMMA, ','),
        '=' | '+' => (KEY_EQUAL, '='),
        '-' | '_' => (KEY_MINUS, '-'),
        '.' | '>' => (KEY_PERIOD, '.'),
        '\'' | '"' => (KEY_QUOTE, '\''),
        ';' | ':' => (KEY_SEMICOLON, ';'),
        '/' | '?' => (KEY_SLASH, '/'),
        _ => {
            let digit = SHIFTED_DIGITS.find(name)?;
            (KEY_DIGIT_0 + digit as c_int, char::from(b'0' + digit as u8))
        }
    })
}

#[cfg(test)]
pub(crate) mod layout {
    use super::*;

    pub(crate) fn sizes() -> Vec<(&'static str, usize)> {
        vec![
            ("GhosttyMouseEncoderSize", std::mem::size_of::<MouseEncoderSize>()),
            ("GhosttyMousePosition", std::mem::size_of::<MousePosition>()),
        ]
    }

    /// Enum members this module spells as numbers, as `(enum, member, value)`.
    pub(crate) fn enum_values() -> Vec<(&'static str, &'static str, c_int)> {
        vec![
            ("GhosttyKey", "UNIDENTIFIED", KEY_UNIDENTIFIED),
            ("GhosttyKey", "BACKQUOTE", KEY_BACKQUOTE),
            ("GhosttyKey", "BACKSLASH", KEY_BACKSLASH),
            ("GhosttyKey", "BRACKET_LEFT", KEY_BRACKET_LEFT),
            ("GhosttyKey", "BRACKET_RIGHT", KEY_BRACKET_RIGHT),
            ("GhosttyKey", "COMMA", KEY_COMMA),
            ("GhosttyKey", "DIGIT_0", KEY_DIGIT_0),
            ("GhosttyKey", "DIGIT_9", KEY_DIGIT_0 + 9),
            ("GhosttyKey", "EQUAL", KEY_EQUAL),
            ("GhosttyKey", "A", KEY_A),
            ("GhosttyKey", "Z", KEY_A + 25),
            ("GhosttyKey", "MINUS", KEY_MINUS),
            ("GhosttyKey", "PERIOD", KEY_PERIOD),
            ("GhosttyKey", "QUOTE", KEY_QUOTE),
            ("GhosttyKey", "SEMICOLON", KEY_SEMICOLON),
            ("GhosttyKey", "SLASH", KEY_SLASH),
            ("GhosttyKey", "BACKSPACE", KEY_BACKSPACE),
            ("GhosttyKey", "CAPS_LOCK", KEY_CAPS_LOCK),
            ("GhosttyKey", "CONTEXT_MENU", KEY_CONTEXT_MENU),
            ("GhosttyKey", "ENTER", KEY_ENTER),
            ("GhosttyKey", "SPACE", KEY_SPACE),
            ("GhosttyKey", "TAB", KEY_TAB),
            ("GhosttyKey", "DELETE", KEY_DELETE),
            ("GhosttyKey", "END", KEY_END),
            ("GhosttyKey", "HELP", KEY_HELP),
            ("GhosttyKey", "HOME", KEY_HOME),
            ("GhosttyKey", "INSERT", KEY_INSERT),
            ("GhosttyKey", "PAGE_DOWN", KEY_PAGE_DOWN),
            ("GhosttyKey", "PAGE_UP", KEY_PAGE_UP),
            ("GhosttyKey", "ARROW_DOWN", KEY_ARROW_DOWN),
            ("GhosttyKey", "ARROW_LEFT", KEY_ARROW_LEFT),
            ("GhosttyKey", "ARROW_RIGHT", KEY_ARROW_RIGHT),
            ("GhosttyKey", "ARROW_UP", KEY_ARROW_UP),
            ("GhosttyKey", "NUM_LOCK", KEY_NUM_LOCK),
            ("GhosttyKey", "NUMPAD_ADD", KEY_NUMPAD_ADD),
            ("GhosttyKey", "NUMPAD_DECIMAL", KEY_NUMPAD_DECIMAL),
            ("GhosttyKey", "NUMPAD_DIVIDE", KEY_NUMPAD_DIVIDE),
            ("GhosttyKey", "NUMPAD_MULTIPLY", KEY_NUMPAD_MULTIPLY),
            ("GhosttyKey", "NUMPAD_SUBTRACT", KEY_NUMPAD_SUBTRACT),
            ("GhosttyKey", "NUMPAD_SEPARATOR", KEY_NUMPAD_SEPARATOR),
            ("GhosttyKey", "NUMPAD_BEGIN", KEY_NUMPAD_BEGIN),
            ("GhosttyKey", "ESCAPE", KEY_ESCAPE),
            ("GhosttyKey", "F1", KEY_F1),
            ("GhosttyKey", "F25", KEY_F1 + 24),
            ("GhosttyKey", "PRINT_SCREEN", KEY_PRINT_SCREEN),
            ("GhosttyKey", "SCROLL_LOCK", KEY_SCROLL_LOCK),
            ("GhosttyKey", "PAUSE", KEY_PAUSE),
            ("GhosttyKeyAction", "RELEASE", KEY_ACTION_RELEASE),
            ("GhosttyKeyAction", "PRESS", KEY_ACTION_PRESS),
            ("GhosttyKeyAction", "REPEAT", KEY_ACTION_REPEAT),
            ("GhosttyMouseAction", "PRESS", MOUSE_ACTION_PRESS),
            ("GhosttyMouseAction", "RELEASE", MOUSE_ACTION_RELEASE),
            ("GhosttyMouseAction", "MOTION", MOUSE_ACTION_MOTION),
            ("GhosttyMouseButton", "LEFT", MOUSE_BUTTON_LEFT),
            ("GhosttyMouseButton", "RIGHT", MOUSE_BUTTON_RIGHT),
            ("GhosttyMouseButton", "MIDDLE", MOUSE_BUTTON_MIDDLE),
            ("GhosttyMouseButton", "FOUR", MOUSE_BUTTON_FOUR),
            ("GhosttyMouseButton", "FIVE", MOUSE_BUTTON_FIVE),
            ("GhosttyMouseButton", "SIX", MOUSE_BUTTON_SIX),
            ("GhosttyMouseButton", "SEVEN", MOUSE_BUTTON_SEVEN),
            ("GhosttyMouseEncoderOption", "SIZE", MOUSE_OPT_SIZE),
            ("GhosttyMouseEncoderOption", "ANY_BUTTON_PRESSED", MOUSE_OPT_ANY_BUTTON_PRESSED),
            ("GhosttyFocusEvent", "GAINED", FOCUS_GAINED),
            ("GhosttyFocusEvent", "LOST", FOCUS_LOST),
        ]
    }
}
