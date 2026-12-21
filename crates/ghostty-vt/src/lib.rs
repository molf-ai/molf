//! libghostty-vt behind hand-written declarations.
//!
//! First written for a terminal-engine benchmark (hand-written on purpose: the
//! count of functions a host touches was part of that measurement) and extended
//! with what a workspace needs beyond a benchmark: the callbacks the engine
//! fires for a title, a working directory, a bell and a desktop notification, a
//! write to the clipboard, the write-back channel for VT queries, and the
//! semantic-prompt flag; the encoders for keys, the mouse, a paste and focus
//! (`input`); reading the grid by address — a range of text, a search, the
//! hyperlinks of the viewport (`grid`); and the pictures of the kitty graphics
//! protocol, with the PNG decoder the engine asks its host for (`kitty`).
//!
//! Nothing of the engine's leaves this crate: every type in the public
//! interface is declared here, and every C struct mirrored here is checked
//! against the engine's own description of its ABI (`tests::layout`).

#![allow(non_camel_case_types)]

use std::ffi::c_void;
use std::os::raw::c_int;
use std::ptr::NonNull;

mod grid;
mod input;
mod kitty;
mod snapshot;
mod status;
mod unwind;

pub use grid::TrackedRow;
pub use grid::{Capture, SavedOutput};
pub use grid::{Direction, Pos, SearchAnchor, SearchMatch};
pub use input::{KeyAction, KeyEvent, MouseAction, MouseButton, MouseEvent, OptionAsAlt, mods};
pub use kitty::{ImageInfo, ImagePlacement, PixelFormat, SourceRect};
pub use snapshot::SnapshotError;
pub use status::{ProgramStatus, StatusKind, StatusState};
pub use unwind::{contained, panic_is_contained};

pub(crate) type Terminal = *mut c_void;
pub(crate) type Result_ = c_int;

pub(crate) const SUCCESS: Result_ = 0;
const OUT_OF_SPACE: Result_ = -3;

// GhosttyTerminalOption
const OPT_USERDATA: c_int = 1;
const OPT_WRITE_PTY: c_int = 2;
const OPT_BELL: c_int = 3;
const OPT_TITLE_CHANGED: c_int = 6;
const OPT_SIZE: c_int = 7;
const OPT_PWD_CHANGED: c_int = 26;
const OPT_CLIPBOARD_WRITE: c_int = 27;
const OPT_COLOR_FOREGROUND: c_int = 12;
const OPT_COLOR_BACKGROUND: c_int = 13;
const OPT_COLOR_PALETTE: c_int = 15;
const OPT_KITTY_IMAGE_STORAGE_LIMIT: c_int = 16;
const OPT_SCROLLBACK_MAX_LINES: c_int = 29;
const OPT_SCROLLBACK_MAX_BYTES: c_int = 28;
const OPT_DESKTOP_NOTIFICATION: c_int = 30;
const OPT_SEMANTIC_PROMPT: c_int = 43;
const OPT_PROGRAM_STATUS: c_int = 47;

// GhosttyTerminalData
const DATA_COLS: c_int = 1;
const DATA_ROWS: c_int = 2;
const DATA_ACTIVE_SCREEN: c_int = 6;
const DATA_KITTY_KEYBOARD_FLAGS: c_int = 8;
const DATA_MOUSE_TRACKING: c_int = 11;
const DATA_COLOR_PALETTE_DEFAULT: c_int = 25;
const DATA_MODE: c_int = 37;
const DATA_TITLE: c_int = 12;
const DATA_PWD: c_int = 13;
const DATA_SCROLLBAR: c_int = 9;
const DATA_WIDTH_PX: c_int = 16;
const DATA_HEIGHT_PX: c_int = 17;
const DATA_CURSOR_AT_PROMPT: c_int = 39;

/// A borrowed byte string, as the engine hands them out (`GhosttyString`).
#[repr(C)]
struct BorrowedString {
    ptr: *const u8,
    len: usize,
}

/// `GhosttyTerminalDesktopNotification`: two borrowed strings.
#[repr(C)]
struct DesktopNotification {
    title: BorrowedString,
    body: BorrowedString,
}

/// `GhosttyClipboardContent`: one MIME representation of what a program
/// copied, already decoded from base64. A frozen layout, without a size.
#[repr(C)]
struct ClipboardContent {
    mime: BorrowedString,
    data: BorrowedString,
}

// GhosttyClipboardLocation
const CLIPBOARD_STANDARD: c_int = 0;
const CLIPBOARD_SELECTION: c_int = 1;
const CLIPBOARD_PRIMARY: c_int = 2;

// GhosttyClipboardWriteResult
const CLIPBOARD_WRITE_SUCCESS: c_int = 0;
const CLIPBOARD_WRITE_UNSUPPORTED: c_int = 2;

/// `GhosttyClipboardWrite`: one request, borrowed for the callback. It must
/// be answered through `reply` before the callback returns; returning
/// without an answer denies it.
#[repr(C)]
struct ClipboardWrite {
    location: c_int,
    contents: *const ClipboardContent,
    /// Zero asks for the clipboard to be cleared — not the same as one
    /// representation with no bytes.
    contents_len: usize,
    name: BorrowedString,
    granted: bool,
    can_remember: bool,
    ctx: *const c_void,
    reply: Option<unsafe extern "C" fn(*const ClipboardWrite, *const ClipboardWriteReply)>,
}

/// `GhosttyClipboardWriteReply`, a sized struct.
#[repr(C)]
struct ClipboardWriteReply {
    size: usize,
    result: c_int,
    remember: bool,
}

unsafe extern "C" {
    fn ghostty_terminal_new(allocator: *const c_void, terminal: *mut Terminal, cols: u16, rows: u16) -> Result_;
    fn ghostty_terminal_free(terminal: Terminal);
    fn ghostty_terminal_set(terminal: Terminal, option: c_int, value: *const c_void) -> Result_;
    fn ghostty_terminal_get(terminal: Terminal, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_terminal_vt_write(terminal: Terminal, data: *const u8, len: usize);
    fn ghostty_terminal_scroll_viewport(terminal: Terminal, behavior: ScrollViewport) -> Result_;
    fn ghostty_terminal_resize(
        terminal: Terminal,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> Result_;
    fn ghostty_free(allocator: *const c_void, ptr: *mut u8, len: usize);
    fn ghostty_terminal_compression_activity(terminal: Terminal, out: *mut u64) -> Result_;
    fn ghostty_terminal_compress(terminal: Terminal, mode: c_int, out: *mut c_int) -> Result_;
}

/// The size of a cell in device pixels: what a program is told when it asks
/// (XTWINOPS, the pty's `ws_xpixel`), and what the engine sizes a picture
/// by — how many cells it covers, how far the cursor moves past it.
/// The daemon draws nothing and knows no font: the number is the window's,
/// and comes with its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellPixels {
    pub width: u16,
    pub height: u16,
}

impl CellPixels {
    /// The cell until a window has said its own: a session nobody has
    /// shown, or one shown by a client that draws nothing. Named once, so
    /// that the engine and the pty tell a program the same thing.
    pub const NOMINAL: CellPixels = CellPixels { width: 8, height: 16 };
}

impl Default for CellPixels {
    fn default() -> Self {
        Self::NOMINAL
    }
}

/// `GhosttySizeReportSize`: what a size report is made of.
#[repr(C)]
struct SizeReportSize {
    rows: u16,
    columns: u16,
    cell_width: u32,
    cell_height: u32,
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

const COMPRESS_INCREMENTAL: c_int = 0;
const COMPRESSION_UNSUPPORTED: c_int = 0;
const COMPRESSION_PENDING: c_int = 1;
const COMPRESSION_COMPLETE: c_int = 2;

/// Where compressing the history stands after a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// More pages are waiting: another step, while the terminal stays idle.
    Pending,
    /// Nothing more to do until the activity token changes.
    Complete,
    /// This platform has no compressed pages (only 64-bit Linux and macOS).
    Unsupported,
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
    /// The userdata the engine holds, from `Box::into_raw` and freed in
    /// `Drop` after the terminal. Kept as a raw pointer rather than a `Box`:
    /// a `Box` asserts unique ownership, and the engine reads through its copy
    /// of the pointer while `feed` holds `&mut self` — under Stacked Borrows
    /// that is a live alias of a unique reference. Doubly boxed because a
    /// `dyn` pointer is two words and userdata is one.
    hooks: Option<NonNull<Box<dyn Hooks>>>,
    encoders: input::Encoders,
    history: grid::HistoryWatch,
    placements: kitty::Placements,
}

/// What the engine tells the host while it parses. Every call happens inside
/// `feed`, on the thread that called it, with the terminal borrowed — so a hook
/// must not touch the terminal, should return quickly, and must not panic: it
/// runs inside a C callback, where unwinding aborts the process.
pub trait Hooks: Send {
    /// A reply the program asked for (device attributes, cursor position, mode
    /// reports). Without this a TUI that queries the terminal waits forever.
    fn write_pty(&self, bytes: &[u8]);
    fn title_changed(&self, title: &str);
    /// The raw value of OSC 7 / OSC 9;9 / OSC 1337: usually a `file://` URI,
    /// sometimes a bare path, empty when the shell cleared it. Bytes, because
    /// a path need not be UTF-8.
    fn pwd_changed(&self, pwd: &[u8]);
    fn bell(&self);
    fn notification(&self, title: &str, body: &str);
    /// A program put text on a clipboard: OSC 52, OSC 1337 `Copy`, or the
    /// text half of an OSC 5522 write. Empty text is a request to clear it.
    /// Reading the clipboard back is never offered: no read hook is
    /// installed, so the engine answers such a request with nothing.
    fn clipboard_write(&self, clipboard: Clipboard, text: &str);
    /// A program reported its state (OSC 7501).
    fn program_status(&self, report: ProgramStatus);
    /// A shell began a prompt (OSC 133 A).
    fn prompt_started(&self);
}

/// Which clipboard a program wrote to. X11's third, the `s` of OSC 52, is
/// the primary selection here, as in Ghostty's own GTK build: no desktop
/// this runs on keeps a separate one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clipboard {
    Standard,
    Primary,
}

impl Term {
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let mut raw: Terminal = std::ptr::null_mut();
        let rc = unsafe { ghostty_terminal_new(std::ptr::null(), &mut raw, cols, rows) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_new");
        // Kept from birth: a snapshot taken in the middle of an escape
        // sequence carries the half it has seen (`snapshot`).
        let limit = snapshot::CONTINUATION_LIMIT;
        let rc = unsafe {
            ghostty_terminal_set(raw, snapshot::OPT_CONTINUATION_MAX_BYTES, &limit as *const usize as *const c_void)
        };
        assert_eq!(rc, SUCCESS, "track continuation");
        Self::from_raw(raw, scrollback_lines)
    }

    /// A terminal the engine made — new or restored — under our limits.
    fn from_raw(raw: Terminal, scrollback_lines: usize) -> Self {
        // Both limits are live by default; the byte limit would cut history
        // long before the line limit asked for, so it is lifted and only the
        // line limit stays.
        let lines = scrollback_lines;
        let rc =
            unsafe { ghostty_terminal_set(raw, OPT_SCROLLBACK_MAX_LINES, &lines as *const usize as *const c_void) };
        assert_eq!(rc, SUCCESS, "set scrollback lines");
        let unlimited = usize::MAX;
        let rc =
            unsafe { ghostty_terminal_set(raw, OPT_SCROLLBACK_MAX_BYTES, &unlimited as *const usize as *const c_void) };
        assert_eq!(rc, SUCCESS, "no limit of scrollback bytes");

        kitty::prepare(raw);
        Self {
            raw,
            hooks: None,
            encoders: input::Encoders::new(),
            history: grid::HistoryWatch::new(raw),
            placements: kitty::Placements::new(),
        }
    }

    /// Install the callbacks. The engine keeps one userdata pointer for all of
    /// them, so they are installed together.
    pub fn set_hooks(&mut self, hooks: Box<dyn Hooks>) {
        let installed = NonNull::from(Box::leak(Box::new(hooks)));
        let userdata = installed.as_ptr() as *const c_void;
        // The value for a callback option is the function pointer itself,
        // not a pointer to it (example/c-vt-effects/src/main.c:162).
        let write_pty: unsafe extern "C" fn(Terminal, *mut c_void, *const u8, usize) = hook_write_pty;
        let bell: unsafe extern "C" fn(Terminal, *mut c_void) = hook_bell;
        let title: unsafe extern "C" fn(Terminal, *mut c_void) = hook_title;
        let pwd: unsafe extern "C" fn(Terminal, *mut c_void) = hook_pwd;
        let notification: unsafe extern "C" fn(Terminal, *mut c_void, *const DesktopNotification) = hook_notification;
        let clipboard: unsafe extern "C" fn(Terminal, *mut c_void, *const ClipboardWrite) = hook_clipboard_write;
        let size: unsafe extern "C" fn(Terminal, *mut c_void, *mut SizeReportSize) -> bool = hook_size;
        let status: unsafe extern "C" fn(Terminal, *mut c_void, *const status::Report) = status::hook_status;
        let prompt: unsafe extern "C" fn(Terminal, *mut c_void, *const status::SemanticPrompt) = status::hook_prompt;
        // Every one of these can only fail on a wrong option number, which
        // is our bug and the same on every run; a terminal missing its
        // write-back channel would leave a program waiting for replies
        // forever, which is worse than stopping here.
        for (option, value) in [
            (OPT_USERDATA, userdata),
            (OPT_WRITE_PTY, write_pty as *const () as *const c_void),
            (OPT_BELL, bell as *const () as *const c_void),
            (OPT_TITLE_CHANGED, title as *const () as *const c_void),
            (OPT_PWD_CHANGED, pwd as *const () as *const c_void),
            (OPT_DESKTOP_NOTIFICATION, notification as *const () as *const c_void),
            (OPT_CLIPBOARD_WRITE, clipboard as *const () as *const c_void),
            (OPT_PROGRAM_STATUS, status as *const () as *const c_void),
            (OPT_SEMANTIC_PROMPT, prompt as *const () as *const c_void),
            // Needs none of the hooks, and is installed with them all the
            // same: its answer leaves through `write_pty`.
            (OPT_SIZE, size as *const () as *const c_void),
        ] {
            let rc = unsafe { ghostty_terminal_set(self.raw, option, value) };
            assert_eq!(rc, SUCCESS, "install hook option {option}");
        }
        // The engine points at the new hooks now; the old ones, if any, are
        // nobody's.
        if let Some(old) = self.hooks.replace(installed) {
            drop(unsafe { Box::from_raw(old.as_ptr()) });
        }
    }

    /// The colours the program is told it has when it asks (OSC 10/11) —
    /// one watcher's theme, while every watcher draws in its own.
    /// Its own OSC 10/11 overrides stay its own.
    pub fn set_default_colors(&mut self, fg: Rgb, bg: Rgb) {
        // A wrong option number or layout is caught here in tests; in a
        // running daemon a theme that did not apply is not worth a session.
        for (option, colour) in [(OPT_COLOR_FOREGROUND, &fg), (OPT_COLOR_BACKGROUND, &bg)] {
            let rc = unsafe { ghostty_terminal_set(self.raw, option, colour as *const Rgb as *const c_void) };
            debug_assert_eq!(rc, SUCCESS, "set default colour option {option}");
        }
    }

    /// The sixteen ANSI colours the program is told of when it asks (OSC 4),
    /// as `set_default_colors`. The engine takes a
    /// whole 256-entry palette or nothing, so the other 240 — the colour cube
    /// and the grey ramp, which no theme restyles — are read back from its
    /// own default and sent along. Colours a program set with OSC 4 stay its
    /// own until it resets them, the same way OSC 10/11 survive
    /// `set_default_colors`.
    pub fn set_palette(&mut self, ansi: [Rgb; 16]) {
        let mut palette = [Rgb::default(); 256];
        let rc =
            unsafe { ghostty_terminal_get(self.raw, DATA_COLOR_PALETTE_DEFAULT, palette.as_mut_ptr() as *mut c_void) };
        assert_eq!(rc, SUCCESS, "default palette");
        palette[..16].copy_from_slice(&ansi);
        let rc = unsafe { ghostty_terminal_set(self.raw, OPT_COLOR_PALETTE, palette.as_ptr() as *const c_void) };
        assert_eq!(rc, SUCCESS, "set palette");
    }

    /// How many bytes of pictures each screen keeps for the kitty graphics
    /// protocol; past it the engine drops the oldest that nothing shows.
    /// Zero turns the protocol off and drops what is kept: the engine then
    /// answers no graphics command at all, the query included, which is how
    /// a program learns there are no pictures here — it asks for the device
    /// attributes right after the query, and gets only those.
    pub fn set_image_storage_limit(&mut self, bytes: u64) {
        let rc = unsafe {
            ghostty_terminal_set(self.raw, OPT_KITTY_IMAGE_STORAGE_LIMIT, &bytes as *const u64 as *const c_void)
        };
        assert_eq!(rc, SUCCESS, "set image storage limit");
        kitty::storage_limit_is(bytes);
    }

    /// True while the program has any mouse tracking mode on — the moment the
    /// mouse stops belonging to the window.
    pub fn mouse_reporting(&self) -> bool {
        let mut out = false;
        let rc = unsafe { ghostty_terminal_get(self.raw, DATA_MOUSE_TRACKING, &mut out as *mut bool as *mut c_void) };
        rc == SUCCESS && out
    }

    /// A DEC private mode by its number.
    fn mode(&self, number: u16) -> bool {
        let mut config = ModeConfig { mode: number & 0x7fff, value: false };
        let rc = unsafe { ghostty_terminal_get(self.raw, DATA_MODE, &mut config as *mut ModeConfig as *mut c_void) };
        rc == SUCCESS && config.value
    }

    fn kitty_keyboard_flags(&self) -> u8 {
        let mut out = 0u8;
        unsafe { ghostty_terminal_get(self.raw, DATA_KITTY_KEYBOARD_FLAGS, &mut out as *mut u8 as *mut c_void) };
        out
    }

    /// The window title the program set last (OSC 0/2).
    pub fn title(&self) -> String {
        read_string(self.raw, DATA_TITLE)
    }

    /// The raw working directory the program reported last (OSC 7), as
    /// [`Hooks::pwd_changed`] hands it out.
    pub fn pwd(&self) -> Vec<u8> {
        unsafe { borrow_string(self.raw, DATA_PWD) }.to_vec()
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

    /// True when semantic prompt marks (OSC 133) say the cursor sits at a
    /// prompt — a shell with integration is waiting for a human.
    pub fn cursor_at_prompt(&self) -> bool {
        let mut out = false;
        let rc = unsafe { ghostty_terminal_get(self.raw, DATA_CURSOR_AT_PROMPT, &mut out as *mut bool as *mut c_void) };
        rc == SUCCESS && out
    }

    pub fn feed(&mut self, data: &[u8]) {
        unsafe { ghostty_terminal_vt_write(self.raw, data.as_ptr(), data.len()) };
        self.history.check(self.raw);
    }

    /// The grid's size and the size of a cell of whoever shows it. A cell
    /// of another size alone moves no row: the history keeps its numbers.
    pub fn resize(&mut self, cols: u16, rows: u16, cell: CellPixels) {
        let reflows = self.size() != (cols, rows);
        let rc =
            unsafe { ghostty_terminal_resize(self.raw, cols, rows, u32::from(cell.width), u32::from(cell.height)) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_resize");
        if reflows {
            self.history.invalidate(self.raw);
        }
    }

    /// The cell the terminal was last sized with; `None` for one that
    /// never was.
    pub fn cell_pixels(&self) -> Option<CellPixels> {
        cell_pixels(self.raw)
    }

    /// Changes whenever something that compression cares about changes:
    /// history grew, or a compressed page was read back. Opaque; only
    /// equality means anything.
    pub fn compression_activity(&self) -> u64 {
        let mut activity = 0u64;
        let rc = unsafe { ghostty_terminal_compression_activity(self.raw, &mut activity) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_compression_activity");
        activity
    }

    /// One bounded step of compressing history that is off screen: LZ4 per
    /// page, the physical memory handed back to the kernel. The engine keeps
    /// no timer of its own; whoever holds the terminal calls this when it has
    /// been idle. Reading a compressed page — scrolling to it, a search, a
    /// resize — brings it back transparently.
    pub fn compress_step(&mut self) -> Compression {
        let mut result = COMPRESSION_UNSUPPORTED;
        let rc = unsafe { ghostty_terminal_compress(self.raw, COMPRESS_INCREMENTAL, &mut result) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_compress");
        match result {
            COMPRESSION_PENDING => Compression::Pending,
            COMPRESSION_COMPLETE => Compression::Complete,
            _ => Compression::Unsupported,
        }
    }

    /// Moves the viewport. Cheap: it is an offset, not a copy.
    pub fn scroll(&mut self, scroll: Scroll) {
        let behavior = match scroll {
            Scroll::Top => ScrollViewport { tag: SCROLL_TOP, value: ScrollValue { _padding: [0, 0] } },
            Scroll::Bottom => ScrollViewport { tag: SCROLL_BOTTOM, value: ScrollValue { _padding: [0, 0] } },
            Scroll::By(delta) => ScrollViewport { tag: SCROLL_DELTA, value: ScrollValue { delta: delta as isize } },
            Scroll::Row(row) => ScrollViewport { tag: SCROLL_ROW, value: ScrollValue { row: row as usize } },
        };
        let rc = unsafe { ghostty_terminal_scroll_viewport(self.raw, behavior) };
        debug_assert_eq!(rc, SUCCESS, "ghostty_terminal_scroll_viewport");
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
        let rc =
            unsafe { ghostty_terminal_get(self.raw, DATA_SCROLLBAR, &mut raw as *mut RawScrollbar as *mut c_void) };
        if rc != SUCCESS {
            return Scrollbar::default();
        }
        Scrollbar { total: raw.total, offset: raw.offset, len: raw.len }
    }
}

/// A byte string the engine lends. C hands out a null pointer for an empty
/// string, and `slice::from_raw_parts` on null is undefined even at length
/// zero, so every borrowed slice comes through here.
///
/// # Safety
/// A non-null `ptr` must be valid for `len` bytes for as long as `'a`.
pub(crate) unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(ptr, len) } }
}

/// Copy out a string the engine lends: the pointer is valid only until the
/// next mutating call, so nothing keeps it.
fn read_string(raw: Terminal, data: c_int) -> String {
    String::from_utf8_lossy(unsafe { borrow_string(raw, data) }).into_owned()
}

/// The string itself, valid until the next call that changes the terminal.
///
/// # Safety
/// The slice must be dropped before `raw` is used mutably again.
unsafe fn borrow_string<'a>(raw: Terminal, data: c_int) -> &'a [u8] {
    let mut out = BorrowedString { ptr: std::ptr::null(), len: 0 };
    let rc = unsafe { ghostty_terminal_get(raw, data, &mut out as *mut BorrowedString as *mut c_void) };
    if rc != SUCCESS {
        return &[];
    }
    unsafe { bytes(out.ptr, out.len) }
}

unsafe fn hooks<'a>(userdata: *mut c_void) -> Option<&'a dyn Hooks> {
    unsafe { (userdata as *const Box<dyn Hooks>).as_ref() }.map(|boxed| &**boxed)
}

unsafe extern "C" fn hook_write_pty(_: Terminal, userdata: *mut c_void, data: *const u8, len: usize) {
    if let Some(hooks) = unsafe { hooks(userdata) } {
        hooks.write_pty(unsafe { bytes(data, len) });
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
        hooks.pwd_changed(unsafe { borrow_string(terminal, DATA_PWD) });
    }
}

/// The cell as the engine has it: it keeps the grid's size in pixels, which
/// `resize` gave it as a cell.
fn cell_pixels(raw: Terminal) -> Option<CellPixels> {
    let (mut cols, mut rows) = (0u16, 0u16);
    let (mut width, mut height) = (0u32, 0u32);
    unsafe {
        ghostty_terminal_get(raw, DATA_COLS, &mut cols as *mut u16 as *mut c_void);
        ghostty_terminal_get(raw, DATA_ROWS, &mut rows as *mut u16 as *mut c_void);
        ghostty_terminal_get(raw, DATA_WIDTH_PX, &mut width as *mut u32 as *mut c_void);
        ghostty_terminal_get(raw, DATA_HEIGHT_PX, &mut height as *mut u32 as *mut c_void);
    }
    let per = |pixels: u32, cells: u16| u16::try_from(pixels.checked_div(u32::from(cells))?).ok().filter(|&n| n > 0);
    Some(CellPixels { width: per(width, cols)?, height: per(height, rows)? })
}

/// XTWINOPS (`CSI 14/16/18 t`) and in-band size reports (mode 2048): the
/// grid and the cell as `resize` last gave them. A terminal never sized has
/// no cell, and says nothing rather than zero.
unsafe extern "C" fn hook_size(terminal: Terminal, _: *mut c_void, out: *mut SizeReportSize) -> bool {
    let (Some(cell), Some(out)) = (cell_pixels(terminal), unsafe { out.as_mut() }) else { return false };
    let (mut cols, mut rows) = (0u16, 0u16);
    unsafe {
        ghostty_terminal_get(terminal, DATA_COLS, &mut cols as *mut u16 as *mut c_void);
        ghostty_terminal_get(terminal, DATA_ROWS, &mut rows as *mut u16 as *mut c_void);
    }
    *out =
        SizeReportSize { rows, columns: cols, cell_width: u32::from(cell.width), cell_height: u32::from(cell.height) };
    true
}

unsafe extern "C" fn hook_notification(_: Terminal, userdata: *mut c_void, notification: *const DesktopNotification) {
    let (Some(hooks), Some(notification)) = (unsafe { hooks(userdata) }, unsafe { notification.as_ref() }) else {
        return;
    };
    let text = |s: &BorrowedString| String::from_utf8_lossy(unsafe { bytes(s.ptr, s.len) }).into_owned();
    hooks.notification(&text(&notification.title), &text(&notification.body));
}

unsafe extern "C" fn hook_clipboard_write(_: Terminal, userdata: *mut c_void, write: *const ClipboardWrite) {
    let Some(write) = (unsafe { write.as_ref() }) else { return };
    let result = match unsafe { hooks(userdata) }.and_then(|hooks| clipboard_text(write).map(|text| (hooks, text))) {
        Some((hooks, (clipboard, text))) => {
            hooks.clipboard_write(clipboard, &text);
            CLIPBOARD_WRITE_SUCCESS
        }
        None => CLIPBOARD_WRITE_UNSUPPORTED,
    };
    // Only OSC 5522 tells the program the result; OSC 52 has no way to.
    // Unanswered is denied, so the answer is given either way.
    if let Some(reply) = write.reply {
        let answer = ClipboardWriteReply { size: std::mem::size_of::<ClipboardWriteReply>(), result, remember: false };
        unsafe { reply(write, &answer) };
    }
}

/// The clipboard and the text of a write, or `None` when it carries no
/// text: an image alone over OSC 5522 has no place in a text clipboard.
fn clipboard_text(write: &ClipboardWrite) -> Option<(Clipboard, String)> {
    let clipboard = match write.location {
        CLIPBOARD_STANDARD => Clipboard::Standard,
        CLIPBOARD_SELECTION | CLIPBOARD_PRIMARY => Clipboard::Primary,
        _ => return None,
    };
    if write.contents_len == 0 {
        return Some((clipboard, String::new()));
    }
    let contents = unsafe { std::slice::from_raw_parts(write.contents, write.contents_len) };
    // All representations are one value; the text one is what a text
    // clipboard can hold. The names are the engine's own (`isTextMime` in
    // `terminal/clipboard.zig`), so a read and a write agree on what text is.
    const TEXT: [&[u8]; 5] = [b"text/plain", b"text/plain;charset=utf-8", b"UTF8_STRING", b"TEXT", b"STRING"];
    let text = contents.iter().find(|content| TEXT.contains(&unsafe { bytes(content.mime.ptr, content.mime.len) }))?;
    Some((clipboard, String::from_utf8_lossy(unsafe { bytes(text.data.ptr, text.data.len) }).into_owned()))
}

// The handle is an opaque pointer, so Rust refuses to move it across threads
// on its own. libghostty-vt documents the terminal as not thread-safe and puts
// the duty of serialising access on the caller — a Mutex does exactly that,
// and this is the assertion that we are the caller who took that duty. Note
// what is *not* claimed: no Sync, so two threads still cannot read it at once.
unsafe impl Send for Term {}

impl Drop for Term {
    fn drop(&mut self) {
        // The pin first: freed while its terminal lives, it unregisters
        // itself; the other order works too, but only by the engine's grace.
        self.history.free();
        self.placements.free();
        unsafe { ghostty_terminal_free(self.raw) };
        // After the terminal, which is the only other holder of the pointer.
        if let Some(hooks) = self.hooks.take() {
            drop(unsafe { Box::from_raw(hooks.as_ptr()) });
        }
    }
}

// ---------------------------------------------------------------------------
// Reading the grid for a renderer.
//
// The renderer never touches the terminal itself: it updates a render state
// from it (that call is the only one needing the terminal lock), then walks
// rows and cells off that snapshot.
// ---------------------------------------------------------------------------

type RenderState = *mut c_void;
type RowIterator = *mut c_void;
type RowCells = *mut c_void;

// GhosttyRenderStateData
const RS_DATA_ROW_ITERATOR: c_int = 4;
const RS_DATA_CURSOR_VISUAL_STYLE: c_int = 10;
const RS_DATA_CURSOR_VISIBLE: c_int = 11;
const RS_DATA_CURSOR_BLINKING: c_int = 12;
const RS_DATA_CURSOR_VIEWPORT_HAS_VALUE: c_int = 14;
const RS_DATA_CURSOR_VIEWPORT_X: c_int = 15;
const RS_DATA_CURSOR_VIEWPORT_Y: c_int = 16;
const RS_DATA_OVERSCAN: c_int = 20;

// GhosttyRenderStateOption
const RS_OPT_OVERSCAN: c_int = 2;

// GhosttyCursorStyle
const CURSOR_STYLE_BAR: c_int = 0;
const CURSOR_STYLE_UNDERLINE: c_int = 2;

// GhosttyRenderStateRowData
const ROW_DATA_CELLS: c_int = 3;

// GhosttyRenderStateRowCellsData
const CELLS_DATA_RAW: c_int = 1;
const CELLS_DATA_STYLE: c_int = 2;
const CELLS_DATA_HAS_STYLING: c_int = 8;
const CELLS_DATA_GRAPHEMES_UTF8: c_int = 9;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// `GhosttyRenderStateOverscan`: rows beyond the viewport, asked for or
/// captured.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Overscan {
    above: u16,
    below: u16,
}

#[repr(C)]
struct Buffer {
    ptr: *mut u8,
    cap: usize,
    len: usize,
}

/// `GhosttyStyleColor`. The value is a union of a palette index and an RGB
/// triple, both from its first byte on. The render state would hand the
/// colours out resolved, which is what must not happen (`grid::Colours`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct StyleColor {
    tag: u8,
    value: [u8; 3],
}

/// `GhosttyStyle`, a frozen layout of sixteen bytes.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Style {
    fg_color: StyleColor,
    bg_color: StyleColor,
    underline_color: StyleColor,
    /// Bits of `STYLE_*`.
    flags: u16,
    reserved: u16,
}

// GhosttyStyleFlags. Macros in the header, so not in the engine's manifest:
// `tests::the_style_bits_are_the_engines` holds them to what it does.
const STYLE_BOLD: u16 = 1 << 0;
const STYLE_ITALIC: u16 = 1 << 1;
const STYLE_FAINT: u16 = 1 << 2;
const STYLE_INVERSE: u16 = 1 << 4;
const STYLE_INVISIBLE: u16 = 1 << 5;
const STYLE_STRIKETHROUGH: u16 = 1 << 6;
/// The kind of underline, three bits: zero is none.
const STYLE_UNDERLINE: u16 = 0x7 << 8;

unsafe extern "C" {
    fn ghostty_render_state_new(allocator: *const c_void, state: *mut RenderState) -> Result_;
    fn ghostty_render_state_free(state: RenderState);
    fn ghostty_render_state_update(state: RenderState, terminal: Terminal) -> Result_;
    fn ghostty_render_state_get(state: RenderState, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_render_state_set(state: RenderState, option: c_int, value: *const c_void) -> Result_;
    fn ghostty_render_state_row_iterator_new(allocator: *const c_void, out_iterator: *mut RowIterator) -> Result_;
    fn ghostty_render_state_row_iterator_free(iterator: RowIterator);
    fn ghostty_render_state_row_iterator_next(iterator: RowIterator) -> bool;
    fn ghostty_render_state_row_get(iterator: RowIterator, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_render_state_row_cells_new(allocator: *const c_void, out_cells: *mut RowCells) -> Result_;
    fn ghostty_render_state_row_cells_next(cells: RowCells) -> bool;
    fn ghostty_render_state_row_cells_get(cells: RowCells, data: c_int, out: *mut c_void) -> Result_;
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
/// attribute, the hyperlink or the width of its cells changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// `None` is the default: the text colour or background of whoever
    /// draws it.
    pub fg: Option<Colour>,
    pub bg: Option<Colour>,
    /// Bits of [`attrs`].
    pub attrs: u8,
    /// The address of the OSC 8 hyperlink the run belongs to.
    pub link: Option<String>,
    pub cells: Cells,
}

/// A colour of a [`Span`], as the program asked for it rather than as some
/// theme makes it look: every client resolves it with its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    /// One of the sixteen ANSI colours, `0..16`, while the program has left
    /// it the theme's.
    Ansi(u8),
    /// The default text colour or background, standing where the other one
    /// is wanted: what inverse video and hidden text are made of.
    Foreground,
    Background,
    /// Chosen by the program: true colour, the 256-colour cube and grey
    /// ramp, and any of the sixteen it redefined with OSC 4.
    Rgb(Rgb),
}

/// How the text of a [`Span`] lies on the grid, as the engine laid it out.
/// Whoever draws the text must not measure it again: its idea of how wide
/// `❤️` or a family emoji is will differ from the engine's, and everything to
/// the right of it would be drawn in the wrong column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cells {
    /// Every character is one cell, one column wide.
    #[default]
    Narrow,
    /// Every character is one cell, two columns wide.
    Wide,
    /// The whole text is one cell: a grapheme cluster of several characters,
    /// two columns wide if `wide`.
    Cluster { wide: bool },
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
    /// Rows right above the viewport, oldest first: as many as were asked
    /// for, fewer near the top of the history. A client shows them while it
    /// moves its picture by less than a row, or further than the daemon has
    /// answered yet.
    pub above: Vec<Vec<Span>>,
    /// Rows right below it, when it is scrolled back; none at the bottom.
    pub below: Vec<Vec<Span>>,
    /// The pictures standing on any of those rows, lower layers first.
    pub images: Vec<ImagePlacement>,
    /// The grid's width. Rows say nothing about it: the blank cells at the
    /// right edge are runs like any other, and a row of a wide terminal can
    /// still be shorter in characters than it is in columns.
    pub cols: u16,
    /// The program's own default colours (OSC 10/11); `None` while they are
    /// the theme's of whoever draws the frame.
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    /// `None` when the program hid it or it is scrolled out of view.
    pub cursor: Option<(u16, u16)>,
    /// What the program chose with DECSCUSR, or the engine's default: a
    /// block that does not blink.
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    /// The program has a mouse mode on: the wheel and clicks are its.
    /// Read with the cells, so a window never holds a picture and a mode
    /// from different moments.
    pub mouse: bool,
}

pub struct Renderer {
    state: RenderState,
    iterator: RowIterator,
    cells: RowCells,
    images: kitty::Images,
    /// Hyperlinks of the captured rows, taken together with the render state: the
    /// render API does not carry them, and the grid they are read from is
    /// only the same grid while the terminal is still borrowed. In reading
    /// order, which is how the walk over cells consumes them.
    links: Vec<grid::LinkRun>,
    cols: u16,
    rows: u16,
    /// How many of the captured rows lie above the viewport.
    above: u16,
    /// The absolute row the viewport begins at.
    offset: u64,
    cell: Option<CellPixels>,
    mouse: bool,
    colours: grid::Colours,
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
        Self {
            state,
            iterator,
            cells,
            images: kitty::Images::new(),
            links: Vec::new(),
            cols: 0,
            rows: 0,
            above: 0,
            offset: 0,
            cell: None,
            mouse: false,
            colours: grid::Colours::default(),
        }
    }

    /// Consumes the terminal's dirty state. Everything after this call reads
    /// the render state, not the terminal — which is what lets the terminal
    /// lock be released immediately.
    ///
    /// `overscan` rows of history above the viewport and as many below it
    /// come along where they exist.
    pub fn update(&mut self, term: &Term, overscan: u16) {
        let request = Overscan { above: overscan, below: overscan };
        let mut captured = Overscan::default();
        unsafe {
            let value = &request as *const Overscan as *const c_void;
            assert_eq!(ghostty_render_state_set(self.state, RS_OPT_OVERSCAN, value), SUCCESS, "overscan");
            assert_eq!(ghostty_render_state_update(self.state, term.raw), SUCCESS, "render_state_update");
            let out = &mut captured as *mut Overscan as *mut c_void;
            assert_eq!(ghostty_render_state_get(self.state, RS_DATA_OVERSCAN, out), SUCCESS, "captured overscan");
        }
        (self.cols, self.rows) = term.size();
        self.above = captured.above;
        self.offset = term.scrollbar().offset;
        self.cell = term.cell_pixels();
        let count = u32::from(captured.above) + u32::from(self.rows) + u32::from(captured.below);
        self.links = term.links(self.offset - u64::from(captured.above), count);
        // The render state carries no modes; the terminal is still borrowed.
        self.mouse = term.mouse_reporting();
        // Nor what of its palette is still the theme's.
        self.colours = grid::Colours::of(term.raw);
    }

    pub fn frame(&mut self) -> Frame {
        let colours = &self.colours;
        let mut frame = Frame {
            cols: self.cols,
            mouse: self.mouse,
            fg: colours.fg,
            bg: colours.bg,
            images: self.images.read(self.state, self.offset, self.cell),
            ..Frame::default()
        };
        let (above, rows) = (usize::from(self.above), usize::from(self.rows));
        unsafe {
            let mut visible = false;
            let mut has_pos = false;
            ghostty_render_state_get(self.state, RS_DATA_CURSOR_VISIBLE, &mut visible as *mut bool as *mut c_void);
            ghostty_render_state_get(
                self.state,
                RS_DATA_CURSOR_VIEWPORT_HAS_VALUE,
                &mut has_pos as *mut bool as *mut c_void,
            );
            if visible && has_pos {
                let (mut x, mut y): (u16, u16) = (0, 0);
                ghostty_render_state_get(self.state, RS_DATA_CURSOR_VIEWPORT_X, &mut x as *mut u16 as *mut c_void);
                ghostty_render_state_get(self.state, RS_DATA_CURSOR_VIEWPORT_Y, &mut y as *mut u16 as *mut c_void);
                frame.cursor = Some((x, y));
            }

            let mut shape: c_int = 1;
            ghostty_render_state_get(self.state, RS_DATA_CURSOR_VISUAL_STYLE, &mut shape as *mut c_int as *mut c_void);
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

            // Enough for any cell but a long cluster of combining marks or
            // joined emoji; those grow it once, and it stays grown.
            let mut utf8 = vec![0u8; 32];
            let mut links = self.links.iter().peekable();
            // Counted from the first captured row, as the links are.
            let mut y: u32 = 0;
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
                    let width = if rc == SUCCESS { grid::width(raw) } else { grid::Width::Narrow };
                    if width == grid::Width::Spacer {
                        x += 1;
                        continue;
                    }

                    // Most cells of most screens have no style at all, and a
                    // flag is cheaper to ask for than the style.
                    let mut styled = false;
                    ghostty_render_state_row_cells_get(
                        self.cells,
                        CELLS_DATA_HAS_STYLING,
                        &mut styled as *mut bool as *mut c_void,
                    );
                    let mut style = Style::default();
                    let styled = styled
                        && ghostty_render_state_row_cells_get(
                            self.cells,
                            CELLS_DATA_STYLE,
                            &mut style as *mut Style as *mut c_void,
                        ) == SUCCESS;
                    let style = styled.then_some(&style);
                    // The raw cell, not the render state's resolved colours:
                    // those are RGB already (`grid::Colours`).
                    let (fg, bg) = colours.cell(raw, grid::content_tag(raw), style);
                    let (attrs, fg, bg) = match style {
                        Some(style) => apply_style(style, fg, bg),
                        None => (0, fg, bg),
                    };

                    let mut buffer = Buffer { ptr: utf8.as_mut_ptr(), cap: utf8.len(), len: 0 };
                    let mut rc = ghostty_render_state_row_cells_get(
                        self.cells,
                        CELLS_DATA_GRAPHEMES_UTF8,
                        &mut buffer as *mut Buffer as *mut c_void,
                    );
                    // On OUT_OF_SPACE the engine wrote nothing and put the
                    // size it needs in `len`.
                    if rc == OUT_OF_SPACE {
                        utf8.resize(buffer.len, 0);
                        buffer = Buffer { ptr: utf8.as_mut_ptr(), cap: utf8.len(), len: 0 };
                        rc = ghostty_render_state_row_cells_get(
                            self.cells,
                            CELLS_DATA_GRAPHEMES_UTF8,
                            &mut buffer as *mut Buffer as *mut c_void,
                        );
                    }
                    // An empty cell is not an error: it is a space. Borrowed
                    // from the buffer, not allocated: a screen is thousands
                    // of cells, and nearly all of them join a run whose text
                    // already exists.
                    let lossy;
                    let text: &str = if rc == SUCCESS && buffer.len > 0 {
                        match std::str::from_utf8(&utf8[..buffer.len]) {
                            // It holds a place for a picture, which is among
                            // `images`; no font has a glyph for it.
                            Ok(text) if text.starts_with(kitty::PLACEHOLDER) => " ",
                            Ok(text) => text,
                            Err(_) => {
                                lossy = String::from_utf8_lossy(&utf8[..buffer.len]).into_owned();
                                &lossy
                            }
                        }
                    } else {
                        " "
                    };
                    let wide = width == grid::Width::Wide;
                    let cells = if text.chars().nth(1).is_some() {
                        Cells::Cluster { wide }
                    } else if wide {
                        Cells::Wide
                    } else {
                        Cells::Narrow
                    };

                    // Runs come in reading order, so the one that may cover
                    // this cell is always at the front.
                    while links.next_if(|run| (run.row, run.last) < (y, x)).is_some() {}
                    let link = links.peek().filter(|run| run.row == y && run.first <= x).map(|run| run.uri.as_str());

                    push_cell(&mut spans, text, fg, bg, attrs, link, cells);
                    x += 1;
                }
                let to = match y as usize {
                    y if y < above => &mut frame.above,
                    y if y < above + rows => &mut frame.rows,
                    _ => &mut frame.below,
                };
                to.push(spans);
                y += 1;
            }
        }
        frame
    }
}

/// Attribute bits and final colours of a styled cell. The engine leaves
/// inverse to the renderer; it is resolved here so
/// that no client has to know the rule: swapped, with the default colours
/// named rather than resolved, since each client has its own.
fn apply_style(style: &Style, mut fg: Option<Colour>, mut bg: Option<Colour>) -> (u8, Option<Colour>, Option<Colour>) {
    let mut attrs = 0u8;
    for (flag, bit) in [
        (STYLE_BOLD, attrs::BOLD),
        (STYLE_ITALIC, attrs::ITALIC),
        (STYLE_UNDERLINE, attrs::UNDERLINE),
        (STYLE_STRIKETHROUGH, attrs::STRIKETHROUGH),
        (STYLE_FAINT, attrs::FAINT),
    ] {
        if style.flags & flag != 0 {
            attrs |= bit;
        }
    }
    if style.flags & STYLE_INVERSE != 0 {
        (fg, bg) = (Some(bg.unwrap_or(Colour::Background)), Some(fg.unwrap_or(Colour::Foreground)));
    }
    if style.flags & STYLE_INVISIBLE != 0 {
        fg = Some(bg.unwrap_or(Colour::Background));
    }
    (attrs, fg, bg)
}

/// One cell onto the runs of its row: it joins the last run when it looks
/// the same, and starts one otherwise.
fn push_cell(
    spans: &mut Vec<Span>,
    text: &str,
    fg: Option<Colour>,
    bg: Option<Colour>,
    attrs: u8,
    link: Option<&str>,
    cells: Cells,
) {
    match spans.last_mut() {
        // A cluster is a span of its own, and nothing joins it: its text is
        // one cell whatever its length.
        Some(last)
            if last.fg == fg
                && last.bg == bg
                && last.attrs == attrs
                && last.link.as_deref() == link
                && last.cells == cells
                && !matches!(cells, Cells::Cluster { .. }) =>
        {
            last.text.push_str(text)
        }
        _ => spans.push(Span { text: text.to_string(), fg, bg, attrs, link: link.map(str::to_string), cells }),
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
            self.images.free();
            ghostty_render_state_free(self.state);
        }
    }
}

#[cfg(test)]
mod tests;
