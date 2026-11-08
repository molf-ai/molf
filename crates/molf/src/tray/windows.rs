//! The icon in the notification area (TR1, spec/windows.md slice 5), on the
//! Win32 shell API itself. `tray-icon` was the other candidate and fell: it
//! brings `muda` and channels of its own for one icon and two menu items.
//! What it does was read for the traps, which are these:
//!
//! - **The window is a hidden top-level one**, not a message-only window: a
//!   restarted Explorer broadcasts `TaskbarCreated` to top-level windows
//!   alone, and an icon nobody adds again is gone until molf restarts.
//! - **`SetForegroundWindow` before the menu**, or it stays on screen after
//!   a click elsewhere.
//! - **No `NIF_GUID`**: Windows ties a GUID to the path of the executable,
//!   and builds from two worktrees would fight over one. The window and an
//!   id serve.
//!
//! Windows 11 puts a new icon into the overflow until the person drags it
//! out: the attention dot (TR5) is then not on the bar, and notifications
//! carry the news there. The icon is sized by `SM_CXSMICON`.

use std::{
    cell::RefCell,
    sync::{Arc, mpsc::Receiver},
};

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT,
            NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
            DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, HICON, ICONINFO,
            MF_DISABLED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
            RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
            TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WNDCLASSW, WS_OVERLAPPED,
        },
    },
};

use super::{Actions, Dot, Icon, Message, Summary, dot, follow};
use crate::t;

/// The shell's callback: a click, a key or the menu key on the icon.
const CALLBACK: u32 = WM_APP + 1;
/// A new summary from the list's thread: sessions in `wparam`, waiting in
/// the low half of `lparam`, the dot in its bits 29–30 (none, or its place
/// in `Dot::ALL` plus one).
const SHOW: u32 = WM_APP + 2;
/// The socket closed, or the daemon asked the tray to leave.
const CLOSE: u32 = WM_APP + 3;
const ICON_ID: u32 = 1;
const OPEN_WINDOW: usize = 1;
const STOP_ALL: usize = 2;
/// The icon chosen with the keyboard: `shellapi.h` spells it so, and
/// windows-sys has the two halves only.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// What the window procedure needs, on the thread that owns the window.
struct State {
    actions: Arc<Actions>,
    summary: Summary,
    plain: HICON,
    /// One per colour of the dot, in `Dot::ALL`'s order.
    marked: [HICON; 3],
    taskbar_created: u32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Takes this thread's message loop for the icon; the list is followed on
/// another thread.
pub fn run(actions: Arc<Actions>, messages: Receiver<Message>) -> i32 {
    let class = wide("MolfTray");
    // SAFETY: a window class and a window of this process; every pointer is
    // to a buffer that outlives the call.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut window_class: WNDCLASSW = std::mem::zeroed();
        window_class.lpfnWndProc = Some(procedure);
        window_class.hInstance = instance;
        window_class.lpszClassName = class.as_ptr();
        RegisterClassW(&window_class);
        let title = wide("molf tray");
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        tracing::warn!("tray: no window for the icon: {}", std::io::Error::last_os_error());
        return 0;
    }
    let (plain, marked) = (icon(None), Dot::ALL.map(|dot| icon(Some(dot))));
    // SAFETY: a NUL-terminated name.
    let taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    STATE.with(|state| {
        *state.borrow_mut() = Some(State { actions, summary: Summary::default(), plain, marked, taskbar_created })
    });
    add(hwnd);

    let window = hwnd as usize;
    let followed =
        std::thread::Builder::new().name("tray-list".into()).spawn(move || follow(messages, Box::new(Handle(window))));
    if let Err(error) = followed {
        tracing::warn!("tray: list thread not started: {error}");
        return 1;
    }
    // SAFETY: the thread's message loop, until `CLOSE` quits it.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        DestroyIcon(plain);
        for icon in marked {
            DestroyIcon(icon);
        }
    }
    0
}

/// `follow`'s end of the icon: messages to the window's thread.
struct Handle(usize);

impl Icon for Handle {
    fn show(&self, summary: Summary) {
        let wparam = summary.sessions;
        let dot = summary.dot.and_then(|dot| Dot::ALL.iter().position(|d| *d == dot)).map_or(0, |at| at + 1);
        let lparam = (summary.waiting.min(0x1fff_ffff) as isize) | ((dot as isize) << 29);
        // SAFETY: a message to a window of this process.
        unsafe { PostMessageW(self.0 as HWND, SHOW, wparam, lparam) };
    }

    fn close(self: Box<Self>) {
        // SAFETY: as above.
        unsafe { PostMessageW(self.0 as HWND, CLOSE, 0, 0) };
    }
}

/// The icon's data, as every call about it starts.
fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = ICON_ID;
    data
}

/// Puts the icon on the bar: at the start, and again after Explorer
/// restarted.
fn add(hwnd: HWND) {
    let mut data = filled(hwnd);
    data.uFlags |= NIF_MESSAGE;
    data.uCallbackMessage = CALLBACK;
    // SAFETY: a filled structure of the right size.
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            tracing::warn!("tray: the shell took no icon");
        } else {
            // What the live test waits for: the area itself is not
            // enumerable without walking Explorer's own tree.
            tracing::info!("tray: icon added");
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
}

/// The icon and its tip for the summary now.
fn filled(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data = data(hwnd);
    data.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    STATE.with(|state| {
        if let Some(state) = state.borrow().as_ref() {
            data.hIcon = match state.summary.dot.and_then(|dot| Dot::ALL.iter().position(|d| *d == dot)) {
                Some(at) => state.marked[at],
                None => state.plain,
            };
            let tip = format!("{}\n{}", t!("tray-title"), t!("tray-sessions", count = state.summary.sessions));
            for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
                *slot = unit;
            }
        }
    });
    data
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = STATE.with(|state| state.borrow().as_ref().map(|state| state.taskbar_created));
    match message {
        SHOW => {
            STATE.with(|state| {
                if let Some(state) = state.borrow_mut().as_mut() {
                    state.summary = Summary {
                        sessions: wparam,
                        waiting: (lparam & 0x1fff_ffff) as usize,
                        dot: match (lparam >> 29) & 0b11 {
                            0 => None,
                            at => Dot::ALL.get(at as usize - 1).copied(),
                        },
                    };
                }
            });
            let data = filled(hwnd);
            // SAFETY: a filled structure of the right size.
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
            0
        }
        CLOSE => {
            let data = data(hwnd);
            // SAFETY: the icon of this window, then the window itself.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        // With version 4 the event is in the low word of `lparam`.
        CALLBACK => {
            match (lparam & 0xffff) as u32 {
                // A click on the icon itself is the thing done most: a
                // window, as on Linux.
                NIN_SELECT | NIN_KEYSELECT => with_actions(|actions| actions.open_window()),
                WM_CONTEXTMENU => menu(hwnd),
                _ => {}
            }
            0
        }
        _ if Some(message) == taskbar_created => {
            add(hwnd);
            0
        }
        // SAFETY: what Windows does with the rest.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn with_actions(act: impl FnOnce(&Actions)) {
    let actions = STATE.with(|state| state.borrow().as_ref().map(|state| state.actions.clone()));
    if let Some(actions) = actions {
        act(&actions);
    }
}

/// The menu at the pointer: what is, then what can be done.
fn menu(hwnd: HWND) {
    let summary = STATE.with(|state| state.borrow().as_ref().map(|state| state.summary)).unwrap_or_default();
    let mut lines = vec![t!("tray-sessions", count = summary.sessions)];
    if summary.waiting > 0 {
        lines.push(t!("tray-agents-waiting", count = summary.waiting));
    }
    // An ampersand marks the access key in a Win32 menu; a translation
    // may hold one.
    let label = |text: String| wide(&text.replace('&', "&&"));
    // SAFETY: a menu of our own, shown and destroyed here; the labels live
    // until `AppendMenuW` has copied them.
    unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return;
        }
        for line in lines {
            AppendMenuW(popup, MF_STRING | MF_DISABLED, 0, label(line).as_ptr());
        }
        AppendMenuW(popup, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(popup, MF_STRING, OPEN_WINDOW, label(t!("tray-open-window")).as_ptr());
        AppendMenuW(popup, MF_STRING, STOP_ALL, label(t!("tray-shut-down-daemon")).as_ptr());
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        SetForegroundWindow(hwnd);
        let chosen =
            TrackPopupMenu(popup, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, hwnd, std::ptr::null()) as usize;
        DestroyMenu(popup);
        // The live test reads it: a menu closed by a click it did not take
        // and an action that went nowhere look the same from outside.
        tracing::info!(chosen, "tray: menu closed");
        match chosen {
            OPEN_WINDOW => with_actions(|actions| actions.open_window()),
            STOP_ALL => with_actions(|actions| actions.shut_down_daemon()),
            _ => {}
        }
    }
}

/// The tray picture at the size of a small icon (`SM_CXSMICON`: 16 px at
/// 100 %, 24 at 150 %), with the attention dot when `marked`. Scaled from
/// the 64 px `assets/tray.png` the Linux tray shows, by averaging.
fn icon(marked: Option<Dot>) -> HICON {
    // SAFETY: a plain query.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as usize;
    let rgba = scaled(size, marked);
    // SAFETY: a DIB section of `size`² BGRA pixels, filled from `rgba`, a
    // mask of the same size, and the icon made from both; the bitmaps go
    // once the icon has its copies.
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size as i32;
        // Negative: the rows top-down, as `rgba` has them.
        info.bmiHeader.biHeight = -(size as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(std::ptr::null_mut(), &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if color.is_null() || bits.is_null() {
            return std::ptr::null_mut();
        }
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), size * size * 4);
        for (to, from) in pixels.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
            to.copy_from_slice(&[from[2], from[1], from[0], from[3]]);
        }
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, std::ptr::null());
        let icon_info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

/// `assets/tray.png` at `size`² RGBA, each pixel the average of the source
/// pixels under it, weighted by their alpha; the dot drawn at the end, at
/// the target size, so it stays round.
fn scaled(size: usize, marked: Option<Dot>) -> Vec<u8> {
    let decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!("../../assets/tray.png")));
    let mut reader = decoder.read_info().expect("the tray icon ships inside the binary");
    let mut source = vec![0; reader.output_buffer_size().expect("a small image")];
    let frame = reader.next_frame(&mut source).expect("the tray icon decodes");
    let width = frame.width as usize;
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let (x0, x1) = (x * width / size, ((x + 1) * width / size).max(x * width / size + 1));
            let (y0, y1) = (y * width / size, ((y + 1) * width / size).max(y * width / size + 1));
            let (mut sum, mut alpha, mut count) = ([0f32; 3], 0f32, 0f32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = &source[(sy * width + sx) * 4..][..4];
                    let a = f32::from(p[3]) / 255.0;
                    for (channel, value) in sum.iter_mut().zip(&p[..3]) {
                        *channel += f32::from(*value) * a;
                    }
                    alpha += a;
                    count += 1.0;
                }
            }
            let pixel = if alpha > 0.0 {
                [(sum[0] / alpha) as u8, (sum[1] / alpha) as u8, (sum[2] / alpha) as u8, (alpha / count * 255.0) as u8]
            } else {
                [0, 0, 0, 0]
            };
            let pixel = match marked {
                Some(color) => dot(color, size as f32, x as f32 + 0.5, y as f32 + 0.5).unwrap_or(pixel),
                None => pixel,
            };
            out[(y * size + x) * 4..][..4].copy_from_slice(&pixel);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_scales_and_the_mark_changes_only_a_corner() {
        let (plain, marked) = (scaled(16, None), scaled(16, Some(Dot::Waiting)));
        assert_eq!(plain.len(), 16 * 16 * 4);
        let pixel = |rgba: &[u8], x: usize, y: usize| rgba[(y * 16 + x) * 4..][..4].to_vec();
        assert_eq!(pixel(&plain, 2, 2), pixel(&marked, 2, 2), "the top left is untouched");
        assert_eq!(pixel(&marked, 12, 12), vec![0xf5, 0x9e, 0x0b, 0xff], "the dot");
        assert!(plain.chunks_exact(4).any(|p| p[3] > 0), "something is drawn");
    }
}
