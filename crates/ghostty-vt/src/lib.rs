//! libghostty-vt behind hand-written declarations.
//!
//! Carried over from research/terminal-engine (hand-written on purpose: the
//! count of functions a host touches was part of that measurement) and extended
//! with what a workspace needs beyond a benchmark: the callbacks the engine
//! fires for a title, a working directory, a bell and a desktop notification,
//! the write-back channel for VT queries, and the semantic-prompt flag; the
//! encoders for keys, the mouse, a paste and focus (`input`); and reading the
//! grid by address — a range of text, a search, the content as a stream, the
//! hyperlinks of the viewport (`grid`).
//!
//! Nothing of the engine's leaves this crate: every type in the public
//! interface is declared here, and every C struct mirrored here is checked
//! against the engine's own description of its ABI (`tests::layout`).

#![allow(non_camel_case_types)]

use std::ffi::c_void;
use std::os::raw::c_int;

mod grid;
mod input;

pub use grid::{Direction, Pos, SearchAnchor, SearchMatch};
pub use input::{KeyAction, KeyEvent, MouseAction, MouseButton, MouseEvent, mods};

pub type Terminal = *mut c_void;
pub type Formatter = *mut c_void;
pub type Decoder = *mut c_void;
pub type Result_ = c_int;

pub const SUCCESS: Result_ = 0;
const OUT_OF_SPACE: Result_ = -3;

// GhosttyTerminalOption
const OPT_USERDATA: c_int = 0;
const OPT_WRITE_PTY: c_int = 1;
const OPT_BELL: c_int = 2;
const OPT_TITLE_CHANGED: c_int = 5;
const OPT_PWD_CHANGED: c_int = 25;
const OPT_COLOR_FOREGROUND: c_int = 11;
const OPT_COLOR_BACKGROUND: c_int = 12;
const OPT_COLOR_PALETTE: c_int = 14;
const OPT_SCROLLBACK_MAX_LINES: c_int = 28;
const OPT_SCROLLBACK_MAX_BYTES: c_int = 27;
const OPT_DESKTOP_NOTIFICATION: c_int = 29;
const OPT_CONTINUATION_MAX_BYTES: c_int = 31;

// GhosttyTerminalData
const DATA_COLS: c_int = 1;
const DATA_ROWS: c_int = 2;
const DATA_ACTIVE_SCREEN: c_int = 6;
const DATA_KITTY_KEYBOARD_FLAGS: c_int = 8;
const DATA_MOUSE_TRACKING: c_int = 11;
const DATA_COLOR_PALETTE_DEFAULT: c_int = 25;
const DATA_MODE: c_int = 37;
const DATA_VT_GROUND: c_int = 38;
const DATA_TITLE: c_int = 12;
const DATA_PWD: c_int = 13;
const DATA_TOTAL_ROWS: c_int = 14;
const DATA_SCROLLBACK_ROWS: c_int = 15;
const DATA_SCROLLBAR: c_int = 9;
const DATA_CURSOR_AT_PROMPT: c_int = 39;

/// A borrowed byte string, as the engine hands them out (`GhosttyString`).
#[repr(C)]
struct BorrowedString {
    ptr: *const u8,
    len: usize,
}

/// `GhosttyTerminalDesktopNotification`: two borrowed strings behind the
/// size every growable struct of the engine starts with. Mirrored without
/// it, the title was read from where the size is — found by the layout test,
/// before any program had sent OSC 9 to find it the other way.
#[repr(C)]
struct DesktopNotification {
    size: usize,
    title: BorrowedString,
    body: BorrowedString,
}

// GhosttyTerminalCompressionMode
const COMPRESSION_FULL: c_int = 1;

#[repr(C)]
#[derive(Default)]
struct ScreenExtra {
    size: usize,
    cursor: bool,
    style: bool,
    hyperlink: bool,
    protection: bool,
    kitty_keyboard: bool,
    charsets: bool,
}

#[repr(C)]
#[derive(Default)]
struct TerminalExtra {
    size: usize,
    palette: bool,
    modes: bool,
    scrolling_region: bool,
    tabstops: bool,
    pwd: bool,
    keyboard: bool,
    screen: ScreenExtra,
}

#[repr(C)]
struct FormatterOptions {
    size: usize,
    emit: c_int,
    unwrap: bool,
    trim: bool,
    extra: TerminalExtra,
    selection: *const c_void,
}

unsafe extern "C" {
    fn ghostty_terminal_new(
        allocator: *const c_void,
        terminal: *mut Terminal,
        cols: u16,
        rows: u16,
    ) -> Result_;
    fn ghostty_terminal_free(terminal: Terminal);
    fn ghostty_terminal_set(terminal: Terminal, option: c_int, value: *const c_void) -> Result_;
    fn ghostty_terminal_get(terminal: Terminal, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_terminal_vt_write(terminal: Terminal, data: *const u8, len: usize);
    fn ghostty_terminal_scroll_viewport(terminal: Terminal, behavior: ScrollViewport);
    fn ghostty_terminal_resize(
        terminal: Terminal,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> Result_;
    fn ghostty_terminal_compress(
        terminal: Terminal,
        mode: c_int,
        out_result: *mut c_int,
    ) -> Result_;

    fn ghostty_snapshot_encode_alloc(
        terminal: Terminal,
        allocator: *const c_void,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> Result_;
    fn ghostty_snapshot_decoder_new_buf(
        allocator: *const c_void,
        decoder: *mut Decoder,
        ptr: *const u8,
        len: usize,
    ) -> Result_;
    fn ghostty_snapshot_decoder_decode(decoder: Decoder, terminal: *mut Terminal) -> Result_;
    fn ghostty_snapshot_decoder_free(decoder: Decoder);

    fn ghostty_formatter_terminal_new(
        allocator: *const c_void,
        formatter: *mut Formatter,
        terminal: Terminal,
        options: FormatterOptions,
    ) -> Result_;
    fn ghostty_formatter_format_alloc(
        formatter: Formatter,
        allocator: *const c_void,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> Result_;
    fn ghostty_formatter_free(formatter: Formatter);

    fn ghostty_free(allocator: *const c_void, ptr: *mut u8, len: usize);
}

/// Where the viewport should go. The engine owns the scroll position, which
/// is the only place it can live: history is its pages, and a copy of the
/// picture on the other side of a socket has nothing to scroll through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scroll {
    Top,
    Bottom,
    /// Rows, negative for up. Anything the program prints while the viewport
    /// is off the bottom leaves it where it is, which is what makes reading
    /// history under a running build possible at all.
    By(i32),
    /// Absolute row from the top of the scrollable area — the same row space
    /// as the scrollbar's `offset`, so dragging a thumb round-trips.
    Row(u64),
}

/// What a scrollbar needs, and what tells a client it is not at the bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

impl Scrollbar {
    pub fn at_bottom(&self) -> bool {
        self.offset + self.len >= self.total
    }
}

/// The engine's union is not two words wide by accident: it carries an
/// explicit `uint64_t _padding[2]`, so the whole value is sixteen bytes and
/// the struct around it twenty-four. Building it eight bytes wide compiles,
/// links, and hands the callee a third of a structure — which does not panic,
/// it takes the process. A `scroll` from a real window killed the daemon
/// silently until a test in this crate reproduced it.
#[repr(C)]
#[derive(Clone, Copy)]
union ScrollValue {
    delta: isize,
    row: usize,
    _padding: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ScrollViewport {
    tag: c_int,
    value: ScrollValue,
}

const SCROLL_TOP: c_int = 0;
const SCROLL_BOTTOM: c_int = 1;
const SCROLL_DELTA: c_int = 2;
const SCROLL_ROW: c_int = 3;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawScrollbar {
    total: u64,
    offset: u64,
    len: u64,
}

/// `GhosttyTerminalModeConfig`: a mode number going in, its value coming out.
#[repr(C)]
struct ModeConfig {
    mode: u16,
    value: bool,
}

pub struct Term {
    raw: Terminal,
    /// Owned here so the userdata pointer the engine holds stays valid for
    /// exactly as long as the terminal does.
    hooks: Option<Box<Box<dyn Hooks>>>,
    encoders: input::Encoders,
    history: grid::HistoryWatch,
    /// A scrollback clear that arrived while the parser was inside a
    /// sequence, waiting for the first `feed` that ends outside one.
    pending_clear: bool,
}

/// What the engine tells the host while it parses. Every call happens inside
/// `feed`, on the thread that called it, with the terminal borrowed — so a hook
/// must not touch the terminal and should return quickly.
pub trait Hooks: Send {
    /// A reply the program asked for (device attributes, cursor position, mode
    /// reports). Without this a TUI that queries the terminal waits forever.
    fn write_pty(&self, bytes: &[u8]);
    fn title_changed(&self, title: &str);
    /// The raw value of OSC 7 / OSC 9;9 / OSC 1337: usually a `file://` URI,
    /// sometimes a bare path, empty when the shell cleared it.
    fn pwd_changed(&self, pwd: &str);
    fn bell(&self);
    fn notification(&self, title: &str, body: &str);
}

impl Term {
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let mut raw: Terminal = std::ptr::null_mut();
        let rc = unsafe { ghostty_terminal_new(std::ptr::null(), &mut raw, cols, rows) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_new");

        // Both limits are live by default; the byte limit would cut history
        // long before the line limit we are comparing against, so it is lifted
        // and only the line limit stays.
        let lines = scrollback_lines;
        let rc = unsafe {
            ghostty_terminal_set(
                raw,
                OPT_SCROLLBACK_MAX_LINES,
                &lines as *const usize as *const c_void,
            )
        };
        assert_eq!(rc, SUCCESS, "set scrollback lines");
        let rc =
            unsafe { ghostty_terminal_set(raw, OPT_SCROLLBACK_MAX_BYTES, std::ptr::null()) };
        assert_eq!(rc, SUCCESS, "clear scrollback bytes");

        Self::wrap(raw)
    }

    fn wrap(raw: Terminal) -> Self {
        Self {
            raw,
            hooks: None,
            encoders: input::Encoders::new(),
            history: grid::HistoryWatch::new(raw),
            pending_clear: false,
        }
    }

    /// Install the callbacks. The engine keeps one userdata pointer for all of
    /// them, so they are installed together.
    pub fn set_hooks(&mut self, hooks: Box<dyn Hooks>) {
        let boxed: Box<Box<dyn Hooks>> = Box::new(hooks);
        let userdata = &*boxed as *const Box<dyn Hooks> as *const c_void;
        // The value for a callback option is the function pointer itself,
        // not a pointer to it (example/c-vt-effects/src/main.c:162).
        let write_pty: unsafe extern "C" fn(Terminal, *mut c_void, *const u8, usize) = hook_write_pty;
        let bell: unsafe extern "C" fn(Terminal, *mut c_void) = hook_bell;
        let title: unsafe extern "C" fn(Terminal, *mut c_void) = hook_title;
        let pwd: unsafe extern "C" fn(Terminal, *mut c_void) = hook_pwd;
        let notification: unsafe extern "C" fn(Terminal, *mut c_void, *const DesktopNotification) =
            hook_notification;
        unsafe {
            ghostty_terminal_set(self.raw, OPT_USERDATA, userdata);
            ghostty_terminal_set(self.raw, OPT_WRITE_PTY, write_pty as *const () as *const c_void);
            ghostty_terminal_set(self.raw, OPT_BELL, bell as *const () as *const c_void);
            ghostty_terminal_set(self.raw, OPT_TITLE_CHANGED, title as *const () as *const c_void);
            ghostty_terminal_set(self.raw, OPT_PWD_CHANGED, pwd as *const () as *const c_void);
            ghostty_terminal_set(
                self.raw,
                OPT_DESKTOP_NOTIFICATION,
                notification as *const () as *const c_void,
            );
        }
        self.hooks = Some(boxed);
    }

    /// The colours a program gets when it asks for none — the theme's, so a
    /// light interface does not hold a black terminal. OSC 10/11 overrides
    /// from the program still win, as they should.
    pub fn set_default_colors(&mut self, fg: Rgb, bg: Rgb) {
        unsafe {
            ghostty_terminal_set(self.raw, OPT_COLOR_FOREGROUND, &fg as *const Rgb as *const c_void);
            ghostty_terminal_set(self.raw, OPT_COLOR_BACKGROUND, &bg as *const Rgb as *const c_void);
        }
    }

    /// The sixteen ANSI colours, from the theme (T12). The engine takes a
    /// whole 256-entry palette or nothing, so the other 240 — the colour cube
    /// and the grey ramp, which no theme restyles — are read back from its
    /// own default and sent along. Colours a program set with OSC 4 stay its
    /// own until it resets them, the same way OSC 10/11 survive
    /// `set_default_colors`.
    pub fn set_palette(&mut self, ansi: [Rgb; 16]) {
        let mut palette = [Rgb::default(); 256];
        let rc = unsafe {
            ghostty_terminal_get(
                self.raw,
                DATA_COLOR_PALETTE_DEFAULT,
                palette.as_mut_ptr() as *mut c_void,
            )
        };
        assert_eq!(rc, SUCCESS, "default palette");
        palette[..16].copy_from_slice(&ansi);
        let rc =
            unsafe { ghostty_terminal_set(self.raw, OPT_COLOR_PALETTE, palette.as_ptr() as *const c_void) };
        assert_eq!(rc, SUCCESS, "set palette");
    }

    /// True while the program has any mouse tracking mode on — the moment the
    /// mouse stops belonging to the window (T5).
    pub fn mouse_reporting(&self) -> bool {
        let mut out = false;
        let rc = unsafe {
            ghostty_terminal_get(self.raw, DATA_MOUSE_TRACKING, &mut out as *mut bool as *mut c_void)
        };
        rc == SUCCESS && out
    }

    /// A DEC private mode by its number.
    fn mode(&self, number: u16) -> bool {
        let mut config = ModeConfig { mode: number & 0x7fff, value: false };
        let rc = unsafe {
            ghostty_terminal_get(self.raw, DATA_MODE, &mut config as *mut ModeConfig as *mut c_void)
        };
        rc == SUCCESS && config.value
    }

    fn kitty_keyboard_flags(&self) -> u8 {
        let mut out = 0u8;
        unsafe {
            ghostty_terminal_get(self.raw, DATA_KITTY_KEYBOARD_FLAGS, &mut out as *mut u8 as *mut c_void)
        };
        out
    }

    /// True between sequences: the only moment bytes of our own can be
    /// written without landing inside the program's.
    fn at_ground(&self) -> bool {
        let mut out = true;
        unsafe { ghostty_terminal_get(self.raw, DATA_VT_GROUND, &mut out as *mut bool as *mut c_void) };
        out
    }

    /// Columns and rows, as the engine has them.
    pub fn size(&self) -> (u16, u16) {
        let (mut cols, mut rows) = (0u16, 0u16);
        unsafe {
            ghostty_terminal_get(self.raw, DATA_COLS, &mut cols as *mut u16 as *mut c_void);
            ghostty_terminal_get(self.raw, DATA_ROWS, &mut rows as *mut u16 as *mut c_void);
        }
        (cols, rows)
    }

    /// The title the program set with OSC 0/2; empty if it never did.
    pub fn title(&self) -> String {
        read_string(self.raw, DATA_TITLE)
    }

    /// The working directory the shell reported (OSC 7 and friends), raw.
    pub fn pwd(&self) -> String {
        read_string(self.raw, DATA_PWD)
    }

    /// True when semantic prompt marks (OSC 133) say the cursor sits at a
    /// prompt — a shell with integration is waiting for a human.
    pub fn cursor_at_prompt(&self) -> bool {
        let mut out = false;
        let rc = unsafe {
            ghostty_terminal_get(
                self.raw,
                DATA_CURSOR_AT_PROMPT,
                &mut out as *mut bool as *mut c_void,
            )
        };
        rc == SUCCESS && out
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.feed_own(data);
        if self.pending_clear {
            self.clear_scrollback();
        }
    }

    /// Bytes of our own making, which need no second look for a deferred
    /// clear — one of them is that clear.
    fn feed_own(&mut self, data: &[u8]) {
        unsafe { ghostty_terminal_vt_write(self.raw, data.as_ptr(), data.len()) };
        self.history.check(self.raw);
    }

    /// Without this a snapshot taken mid-sequence is refused: the engine only
    /// keeps the parser's unfinished input if it was told to before that input
    /// arrived. This is the whole difference between "detach when the output
    /// happens to be idle" and "detach at any byte".
    pub fn track_continuation(&mut self, max_bytes: usize) {
        let value = max_bytes;
        let rc = unsafe {
            ghostty_terminal_set(
                self.raw,
                OPT_CONTINUATION_MAX_BYTES,
                &value as *const usize as *const c_void,
            )
        };
        assert_eq!(rc, SUCCESS, "set continuation max bytes");
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let rc = unsafe { ghostty_terminal_resize(self.raw, cols, rows, 8, 16) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_resize");
        self.history.invalidate(self.raw);
    }

    /// Moves the viewport. Cheap: it is an offset, not a copy.
    pub fn scroll(&mut self, scroll: Scroll) {
        let behavior = match scroll {
            Scroll::Top => {
                ScrollViewport { tag: SCROLL_TOP, value: ScrollValue { _padding: [0, 0] } }
            }
            Scroll::Bottom => {
                ScrollViewport { tag: SCROLL_BOTTOM, value: ScrollValue { _padding: [0, 0] } }
            }
            Scroll::By(delta) => ScrollViewport {
                tag: SCROLL_DELTA,
                value: ScrollValue { delta: delta as isize },
            },
            Scroll::Row(row) => {
                ScrollViewport { tag: SCROLL_ROW, value: ScrollValue { row: row as usize } }
            }
        };
        unsafe { ghostty_terminal_scroll_viewport(self.raw, behavior) };
    }

    /// Guards against the layout drifting under us again: the engine's header
    /// says twenty-four bytes, and anything else is a crash rather than an
    /// error.
    #[cfg(test)]
    fn assert_scroll_abi() {
        assert_eq!(std::mem::size_of::<ScrollViewport>(), 24, "scroll struct size");
        assert_eq!(std::mem::size_of::<ScrollValue>(), 16, "scroll value size");
        assert_eq!(std::mem::size_of::<RawScrollbar>(), 24, "scrollbar size");
    }

    pub fn scrollbar(&self) -> Scrollbar {
        let mut raw = RawScrollbar::default();
        let rc = unsafe {
            ghostty_terminal_get(self.raw, DATA_SCROLLBAR, &mut raw as *mut RawScrollbar as *mut c_void)
        };
        if rc != SUCCESS {
            return Scrollbar::default();
        }
        Scrollbar { total: raw.total, offset: raw.offset, len: raw.len }
    }

    pub fn scrollback_rows(&self) -> usize {
        let mut out: usize = 0;
        let rc = unsafe {
            ghostty_terminal_get(
                self.raw,
                DATA_SCROLLBACK_ROWS,
                &mut out as *mut usize as *mut c_void,
            )
        };
        assert_eq!(rc, SUCCESS, "scrollback rows");
        out
    }

    pub fn total_rows(&self) -> usize {
        let mut out: usize = 0;
        let rc = unsafe {
            ghostty_terminal_get(
                self.raw,
                DATA_TOTAL_ROWS,
                &mut out as *mut usize as *mut c_void,
            )
        };
        assert_eq!(rc, SUCCESS, "total rows");
        out
    }

    /// LZ4-compress every cold history page. Returns the scheduling result.
    pub fn compress(&mut self) -> c_int {
        let mut result: c_int = 0;
        let rc = unsafe { ghostty_terminal_compress(self.raw, COMPRESSION_FULL, &mut result) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_compress");
        result
    }

    pub fn snapshot(&self) -> Vec<u8> {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 0;
        let rc =
            unsafe { ghostty_snapshot_encode_alloc(self.raw, std::ptr::null(), &mut ptr, &mut len) };
        assert_eq!(rc, SUCCESS, "ghostty_snapshot_encode_alloc");
        let out = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        unsafe { ghostty_free(std::ptr::null(), ptr, len) };
        out
    }

    pub fn restore(bytes: &[u8]) -> Self {
        let mut decoder: Decoder = std::ptr::null_mut();
        let rc = unsafe {
            ghostty_snapshot_decoder_new_buf(
                std::ptr::null(),
                &mut decoder,
                bytes.as_ptr(),
                bytes.len(),
            )
        };
        assert_eq!(rc, SUCCESS, "ghostty_snapshot_decoder_new_buf");
        let mut raw: Terminal = std::ptr::null_mut();
        let rc = unsafe { ghostty_snapshot_decoder_decode(decoder, &mut raw) };
        assert_eq!(rc, SUCCESS, "ghostty_snapshot_decoder_decode");
        unsafe { ghostty_snapshot_decoder_free(decoder) };
        Self::wrap(raw)
    }

    /// Plain-text dump of the active screen, used to cross-check the engines.
    pub fn dump(&self) -> String {
        String::from_utf8_lossy(&self.format_bytes(0, false, false)).into_owned()
    }

    /// The same screen as VT sequences: colors, styles and hyperlinks included.
    /// This is what a remote client could be handed to reproduce the screen
    /// without knowing anything about the engine.
    pub fn dump_vt(&self) -> String {
        String::from_utf8_lossy(&self.format_bytes(1, true, false)).into_owned()
    }

    /// `extras` is everything that is state of the terminal rather than
    /// content: palette, modes, scrolling region, tab stops, pwd, keyboard
    /// flags, cursor. Cell styles and hyperlinks are content and are emitted
    /// either way.
    fn format_bytes(&self, emit: c_int, extras: bool, unwrap: bool) -> Vec<u8> {
        let options = FormatterOptions {
            size: std::mem::size_of::<FormatterOptions>(),
            emit,
            unwrap,
            trim: false,
            extra: TerminalExtra {
                size: std::mem::size_of::<TerminalExtra>(),
                palette: extras,
                modes: extras,
                scrolling_region: extras,
                tabstops: extras,
                pwd: extras,
                keyboard: extras,
                screen: ScreenExtra {
                    size: std::mem::size_of::<ScreenExtra>(),
                    cursor: extras,
                    style: extras,
                    hyperlink: extras,
                    protection: extras,
                    kitty_keyboard: extras,
                    charsets: extras,
                },
            },
            selection: std::ptr::null(),
        };
        let mut formatter: Formatter = std::ptr::null_mut();
        let rc = unsafe {
            ghostty_formatter_terminal_new(
                std::ptr::null(),
                &mut formatter,
                self.raw,
                options,
            )
        };
        assert_eq!(rc, SUCCESS, "ghostty_formatter_terminal_new");

        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 0;
        let rc =
            unsafe { ghostty_formatter_format_alloc(formatter, std::ptr::null(), &mut ptr, &mut len) };
        assert_eq!(rc, SUCCESS, "ghostty_formatter_format_alloc");
        let bytes = if ptr.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec() };
        unsafe {
            if !ptr.is_null() {
                ghostty_free(std::ptr::null(), ptr, len);
            }
            ghostty_formatter_free(formatter);
        }
        bytes
    }
}

/// Copy out a string the engine lends: the pointer is valid only until the
/// next mutating call, so nothing keeps it.
fn read_string(raw: Terminal, data: c_int) -> String {
    let mut out = BorrowedString { ptr: std::ptr::null(), len: 0 };
    let rc = unsafe { ghostty_terminal_get(raw, data, &mut out as *mut BorrowedString as *mut c_void) };
    if rc != SUCCESS || out.ptr.is_null() || out.len == 0 {
        return String::new();
    }
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(out.ptr, out.len) }).into_owned()
}

unsafe fn hooks<'a>(userdata: *mut c_void) -> Option<&'a Box<dyn Hooks>> {
    unsafe { (userdata as *const Box<dyn Hooks>).as_ref() }
}

unsafe extern "C" fn hook_write_pty(_: Terminal, userdata: *mut c_void, data: *const u8, len: usize) {
    if let Some(hooks) = unsafe { hooks(userdata) } {
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        hooks.write_pty(bytes);
    }
}

unsafe extern "C" fn hook_bell(_: Terminal, userdata: *mut c_void) {
    if let Some(hooks) = unsafe { hooks(userdata) } {
        hooks.bell();
    }
}

unsafe extern "C" fn hook_title(terminal: Terminal, userdata: *mut c_void) {
    if let Some(hooks) = unsafe { hooks(userdata) } {
        hooks.title_changed(&read_string(terminal, DATA_TITLE));
    }
}

unsafe extern "C" fn hook_pwd(terminal: Terminal, userdata: *mut c_void) {
    if let Some(hooks) = unsafe { hooks(userdata) } {
        hooks.pwd_changed(&read_string(terminal, DATA_PWD));
    }
}

unsafe extern "C" fn hook_notification(
    _: Terminal,
    userdata: *mut c_void,
    notification: *const DesktopNotification,
) {
    let (Some(hooks), Some(notification)) = (unsafe { hooks(userdata) }, unsafe { notification.as_ref() }) else {
        return;
    };
    let text = |s: &BorrowedString| {
        if s.ptr.is_null() || s.len == 0 {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(s.ptr, s.len) }).into_owned()
        }
    };
    hooks.notification(&text(&notification.title), &text(&notification.body));
}

// The handle is an opaque pointer, so Rust refuses to move it across threads
// on its own. libghostty-vt documents the terminal as not thread-safe and puts
// the duty of serialising access on the caller — a Mutex does exactly that,
// and this is the assertion that we are the caller who took that duty. Note
// what is *not* claimed: no Sync, so two threads still cannot read it at once.
unsafe impl Send for Term {}

impl Term {
    /// For the renderer, which needs the handle but must not own it.
    pub fn raw(&self) -> Terminal {
        self.raw
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        // The pin first: freed while its terminal lives, it unregisters
        // itself; the other order works too, but only by the engine's grace.
        self.history.free();
        unsafe { ghostty_terminal_free(self.raw) };
    }
}

// ---------------------------------------------------------------------------
// Reading the grid for a renderer.
//
// The renderer never touches the terminal itself: it updates a render state
// from it (that call is the only one needing the terminal lock), then walks
// rows and cells off that snapshot.
// ---------------------------------------------------------------------------

pub type RenderState = *mut c_void;
pub type RowIterator = *mut c_void;
pub type RowCells = *mut c_void;

// GhosttyRenderStateData
const RS_DATA_ROW_ITERATOR: c_int = 4;
const RS_DATA_COLOR_BACKGROUND: c_int = 5;
const RS_DATA_COLOR_FOREGROUND: c_int = 6;
const RS_DATA_CURSOR_VISUAL_STYLE: c_int = 10;
const RS_DATA_CURSOR_VISIBLE: c_int = 11;
const RS_DATA_CURSOR_BLINKING: c_int = 12;
const RS_DATA_CURSOR_VIEWPORT_HAS_VALUE: c_int = 14;
const RS_DATA_CURSOR_VIEWPORT_X: c_int = 15;
const RS_DATA_CURSOR_VIEWPORT_Y: c_int = 16;

// GhosttyRenderStateCursorVisualStyle
const CURSOR_STYLE_BAR: c_int = 0;
const CURSOR_STYLE_UNDERLINE: c_int = 2;

// GhosttyRenderStateRowData
const ROW_DATA_CELLS: c_int = 3;

// GhosttyRenderStateRowCellsData
const CELLS_DATA_RAW: c_int = 1;
const CELLS_DATA_STYLE: c_int = 2;
const CELLS_DATA_BG_COLOR: c_int = 5;
const CELLS_DATA_FG_COLOR: c_int = 6;
const CELLS_DATA_HAS_STYLING: c_int = 8;
const CELLS_DATA_GRAPHEMES_UTF8: c_int = 9;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[repr(C)]
struct Buffer {
    ptr: *mut u8,
    cap: usize,
    len: usize,
}

/// `GhosttyStyleColor`. The value is a union of a palette index, an RGB
/// triple and eight bytes of padding; only its size matters here, because the
/// colours are read already resolved and this struct is never looked into.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct StyleColor {
    tag: c_int,
    value: u64,
}

/// `GhosttyStyle`, read for its flags.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Style {
    size: usize,
    fg_color: StyleColor,
    bg_color: StyleColor,
    underline_color: StyleColor,
    bold: bool,
    italic: bool,
    faint: bool,
    blink: bool,
    inverse: bool,
    invisible: bool,
    strikethrough: bool,
    overline: bool,
    /// `GHOSTTY_SGR_UNDERLINE_*`: zero is none, the rest are kinds of line.
    underline: c_int,
}

unsafe extern "C" {
    fn ghostty_render_state_new(allocator: *const c_void, state: *mut RenderState) -> Result_;
    fn ghostty_render_state_free(state: RenderState);
    fn ghostty_render_state_update(state: RenderState, terminal: Terminal) -> Result_;
    fn ghostty_render_state_get(state: RenderState, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_render_state_row_iterator_new(
        allocator: *const c_void,
        out_iterator: *mut RowIterator,
    ) -> Result_;
    fn ghostty_render_state_row_iterator_free(iterator: RowIterator);
    fn ghostty_render_state_row_iterator_next(iterator: RowIterator) -> bool;
    fn ghostty_render_state_row_get(iterator: RowIterator, data: c_int, out: *mut c_void)
        -> Result_;
    fn ghostty_render_state_row_cells_new(
        allocator: *const c_void,
        out_cells: *mut RowCells,
    ) -> Result_;
    fn ghostty_render_state_row_cells_next(cells: RowCells) -> bool;
    fn ghostty_render_state_row_cells_get(cells: RowCells, data: c_int, out: *mut c_void)
        -> Result_;
    fn ghostty_render_state_row_cells_free(cells: RowCells);
}

/// Attribute bits of a [`Span`]. Inverse and invisible are not among them:
/// both are only colours, and the colours of a span are already final.
pub mod attrs {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    /// Any kind of underline; the kinds are not told apart.
    pub const UNDERLINE: u8 = 4;
    pub const STRIKETHROUGH: u8 = 8;
    pub const FAINT: u8 = 16;
}

/// One run of cells that look alike — what a renderer actually wants, since
/// drawing 80 separate one-character elements per row is how a terminal ends
/// up slower than the program printing into it. A run ends where a colour, an
/// attribute or the hyperlink changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    /// Bits of [`attrs`].
    pub attrs: u8,
    /// The address of the OSC 8 hyperlink the run belongs to (T9).
    pub link: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Bar,
    Underline,
}

#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub rows: Vec<Vec<Span>>,
    pub fg: Rgb,
    pub bg: Rgb,
    /// `None` when the program hid it or it is scrolled out of view.
    pub cursor: Option<(u16, u16)>,
    /// What the program chose with DECSCUSR, or the engine's default: a
    /// block that does not blink (T13).
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
}

pub struct Renderer {
    state: RenderState,
    iterator: RowIterator,
    cells: RowCells,
    /// Hyperlinks of the viewport, taken together with the render state: the
    /// render API does not carry them, and the grid they are read from is
    /// only the same grid while the terminal is still borrowed.
    links: Vec<grid::LinkRun>,
}

impl Renderer {
    pub fn new() -> Self {
        let mut state: RenderState = std::ptr::null_mut();
        let rc = unsafe { ghostty_render_state_new(std::ptr::null(), &mut state) };
        assert_eq!(rc, SUCCESS, "ghostty_render_state_new");
        let mut iterator: RowIterator = std::ptr::null_mut();
        let rc = unsafe { ghostty_render_state_row_iterator_new(std::ptr::null(), &mut iterator) };
        assert_eq!(rc, SUCCESS, "row_iterator_new");
        let mut cells: RowCells = std::ptr::null_mut();
        let rc = unsafe { ghostty_render_state_row_cells_new(std::ptr::null(), &mut cells) };
        assert_eq!(rc, SUCCESS, "row_cells_new");
        Self { state, iterator, cells, links: Vec::new() }
    }

    /// Consumes the terminal's dirty state. Everything after this call reads
    /// the render state, not the terminal — which is what lets the terminal
    /// lock be released immediately.
    pub fn update(&mut self, term: &Term) {
        let rc = unsafe { ghostty_render_state_update(self.state, term.raw()) };
        assert_eq!(rc, SUCCESS, "render_state_update");
        self.links = term.viewport_links();
    }

    pub fn frame(&mut self) -> Frame {
        let mut frame = Frame::default();
        unsafe {
            ghostty_render_state_get(
                self.state,
                RS_DATA_COLOR_FOREGROUND,
                &mut frame.fg as *mut Rgb as *mut c_void,
            );
            ghostty_render_state_get(
                self.state,
                RS_DATA_COLOR_BACKGROUND,
                &mut frame.bg as *mut Rgb as *mut c_void,
            );

            let mut visible = false;
            let mut has_pos = false;
            ghostty_render_state_get(
                self.state,
                RS_DATA_CURSOR_VISIBLE,
                &mut visible as *mut bool as *mut c_void,
            );
            ghostty_render_state_get(
                self.state,
                RS_DATA_CURSOR_VIEWPORT_HAS_VALUE,
                &mut has_pos as *mut bool as *mut c_void,
            );
            if visible && has_pos {
                let (mut x, mut y): (u16, u16) = (0, 0);
                ghostty_render_state_get(
                    self.state,
                    RS_DATA_CURSOR_VIEWPORT_X,
                    &mut x as *mut u16 as *mut c_void,
                );
                ghostty_render_state_get(
                    self.state,
                    RS_DATA_CURSOR_VIEWPORT_Y,
                    &mut y as *mut u16 as *mut c_void,
                );
                frame.cursor = Some((x, y));
            }

            let mut shape: c_int = 1;
            ghostty_render_state_get(
                self.state,
                RS_DATA_CURSOR_VISUAL_STYLE,
                &mut shape as *mut c_int as *mut c_void,
            );
            // The hollow block is how an unfocused cursor is drawn, which is
            // the window's knowledge, not the engine's; here it is a block.
            frame.cursor_shape = match shape {
                CURSOR_STYLE_BAR => CursorShape::Bar,
                CURSOR_STYLE_UNDERLINE => CursorShape::Underline,
                _ => CursorShape::Block,
            };
            ghostty_render_state_get(
                self.state,
                RS_DATA_CURSOR_BLINKING,
                &mut frame.cursor_blink as *mut bool as *mut c_void,
            );

            // The handle is passed by address, not by value: the call fills
            // in a pre-allocated iterator rather than taking ownership of one
            // (example/c-vt-render does the same).
            let rc = ghostty_render_state_get(
                self.state,
                RS_DATA_ROW_ITERATOR,
                &mut self.iterator as *mut RowIterator as *mut c_void,
            );
            assert_eq!(rc, SUCCESS, "row iterator");

            let mut utf8 = [0u8; 32];
            let mut y: u16 = 0;
            while ghostty_render_state_row_iterator_next(self.iterator) {
                let rc = ghostty_render_state_row_get(
                    self.iterator,
                    ROW_DATA_CELLS,
                    &mut self.cells as *mut RowCells as *mut c_void,
                );
                assert_eq!(rc, SUCCESS, "row cells");

                let mut spans: Vec<Span> = Vec::new();
                let mut x: u16 = 0;
                while ghostty_render_state_row_cells_next(self.cells) {
                    // A wide character is one piece of text two columns
                    // wide, and whoever draws the run places it by that
                    // width. The cell behind it is not a space after it: put
                    // into the text, it would push everything that follows
                    // one column to the right.
                    let mut raw = 0u64;
                    let rc = ghostty_render_state_row_cells_get(
                        self.cells,
                        CELLS_DATA_RAW,
                        &mut raw as *mut u64 as *mut c_void,
                    );
                    if rc == SUCCESS && grid::is_spacer(raw) {
                        x += 1;
                        continue;
                    }

                    let mut fg = Rgb::default();
                    let mut fg = (ghostty_render_state_row_cells_get(
                        self.cells,
                        CELLS_DATA_FG_COLOR,
                        &mut fg as *mut Rgb as *mut c_void,
                    ) == SUCCESS)
                        .then_some(fg);
                    let mut bg = Rgb::default();
                    let mut bg = (ghostty_render_state_row_cells_get(
                        self.cells,
                        CELLS_DATA_BG_COLOR,
                        &mut bg as *mut Rgb as *mut c_void,
                    ) == SUCCESS)
                        .then_some(bg);

                    // Most cells of most screens have no style at all, and a
                    // flag is cheaper to ask for than seventy-two bytes.
                    let mut styled = false;
                    ghostty_render_state_row_cells_get(
                        self.cells,
                        CELLS_DATA_HAS_STYLING,
                        &mut styled as *mut bool as *mut c_void,
                    );
                    let mut attrs = 0u8;
                    if styled {
                        let mut style = Style { size: std::mem::size_of::<Style>(), ..Style::default() };
                        let rc = ghostty_render_state_row_cells_get(
                            self.cells,
                            CELLS_DATA_STYLE,
                            &mut style as *mut Style as *mut c_void,
                        );
                        if rc == SUCCESS {
                            for (on, bit) in [
                                (style.bold, attrs::BOLD),
                                (style.italic, attrs::ITALIC),
                                (style.underline != 0, attrs::UNDERLINE),
                                (style.strikethrough, attrs::STRIKETHROUGH),
                                (style.faint, attrs::FAINT),
                            ] {
                                if on {
                                    attrs |= bit;
                                }
                            }
                            // The engine resolves palette indices but leaves
                            // inverse to the renderer. It is resolved here so
                            // that no client has to know the rule: swapped,
                            // with the screen's own colours standing in for
                            // "default".
                            if style.inverse {
                                (fg, bg) = (Some(bg.unwrap_or(frame.bg)), Some(fg.unwrap_or(frame.fg)));
                            }
                            if style.invisible {
                                fg = Some(bg.unwrap_or(frame.bg));
                            }
                        }
                    }

                    let mut buffer = Buffer { ptr: utf8.as_mut_ptr(), cap: utf8.len(), len: 0 };
                    let rc = ghostty_render_state_row_cells_get(
                        self.cells,
                        CELLS_DATA_GRAPHEMES_UTF8,
                        &mut buffer as *mut Buffer as *mut c_void,
                    );
                    // An empty cell is not an error: it is a space.
                    let text = if rc == SUCCESS && buffer.len > 0 {
                        String::from_utf8_lossy(&utf8[..buffer.len]).into_owned()
                    } else {
                        " ".to_string()
                    };

                    let link = self
                        .links
                        .iter()
                        .find(|run| run.row == y && run.first <= x && x <= run.last)
                        .map(|run| run.uri.as_str());

                    match spans.last_mut() {
                        Some(last)
                            if last.fg == fg
                                && last.bg == bg
                                && last.attrs == attrs
                                && last.link.as_deref() == link =>
                        {
                            last.text.push_str(&text)
                        }
                        _ => spans.push(Span { text, fg, bg, attrs, link: link.map(str::to_string) }),
                    }
                    x += 1;
                }
                frame.rows.push(spans);
                y += 1;
            }
        }
        frame
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

// Same reasoning as for `Term`: an opaque handle that one thread at a time may
// use, and a mutex is how that duty is discharged.
unsafe impl Send for Renderer {}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            ghostty_render_state_row_cells_free(self.cells);
            ghostty_render_state_row_iterator_free(self.iterator);
            ghostty_render_state_free(self.state);
        }
    }
}

#[cfg(test)]
mod tests;
