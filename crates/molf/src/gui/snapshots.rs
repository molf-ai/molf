//! `MOLF_SNAPSHOTS=DIR` in a build with the `snapshots` feature: the window
//! drawn by the real renderer, offscreen, against a real daemon in scratch
//! directories, each scene written as a PNG. This is how the look is held
//! against the design without a screen to look at.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, UNIX_EPOCH},
};

use gpui::{AnyWindowHandle, VisualTestAppContext};
use molf_layout::Place;
use molf_platform::{Dirs, Platform};
use molf_proto::{AgentInfo, AgentState, Ask, SessionId, Update};
use molf_settings::{GuiSettings, Store};

use super::shell::{self, Shell};
use crate::{fonts, themes};

pub fn run(out: PathBuf) -> i32 {
    let scratch = std::env::temp_dir().join(format!("molf-snapshots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("scratch directory");
    // `/var` is `/private/var`: the shells report the real path.
    let scratch = scratch.canonicalize().unwrap_or(scratch);
    let home = scratch.join("home");
    let mut dirs = Dirs::new(
        scratch.join("config"),
        scratch.join("state"),
        PathBuf::from(format!("/tmp/molf-snap-{}", std::process::id())),
    );
    dirs.home = Some(home.clone());
    for dir in [&out, &home.join("projects/molf/docs"), &home.join("nixos"), &dirs.config] {
        std::fs::create_dir_all(dir).expect("scratch directories");
    }
    std::fs::write(dirs.settings_file(), r#"{ "appearance": { "mode": "dark" }, "agent": { "notify": "never" } }"#)
        .expect("scratch settings");
    std::fs::write(
        dirs.daemon_file(),
        r#"{ "remote": { "enabled": true, "iroh": false, "listen": ["127.0.0.1:0"] }, "voice": { "enabled": true } }"#,
    )
    .expect("scratch daemon settings");
    let mut cx = VisualTestAppContext::with_asset_source(
        gpui_platform::current_platform(false),
        Arc::new(crate::assets::Assets),
    );
    cx.update(|cx| {
        fonts::register(cx);
        gpui_component::init(cx);
        themes::init(cx);
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), Platform::current());
        themes::apply(&settings.settings().appearance, cx.window_appearance(), cx);
        cx.set_global(super::connection::Connection::default());
        cx.set_global(Offscreen);
        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), Platform::current());
        Shell::start(dirs.clone(), settings, keymap, None, false, cx);
    });
    pump(&mut cx, Duration::from_secs(3));

    stage(&mut cx, &home);
    pump(&mut cx, Duration::from_secs(1));
    capture(&mut cx, &out, "01-window-dark");
    dispatch(&mut cx, Box::new(molf_keymap::actions::workspace::CommandPalette));
    capture(&mut cx, &out, "03-palette-commands");
    close_dialogs(&mut cx);
    dispatch(&mut cx, Box::new(molf_keymap::actions::workspace::SwitchSession));
    capture(&mut cx, &out, "04-palette-sessions");
    close_dialogs(&mut cx);
    dispatch(&mut cx, Box::new(molf_keymap::actions::daemon::PairPhone));
    capture(&mut cx, &out, "05-pair");
    close_dialogs(&mut cx);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, _| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
        })
    });
    dispatch(&mut cx, Box::new(molf_keymap::actions::voice::Dictate));
    pump(&mut cx, Duration::from_secs(2));
    capture(&mut cx, &out, "06-dictation");
    dispatch(&mut cx, Box::new(molf_keymap::actions::voice::Cancel));
    use super::settings::{Agent, Section};
    let sections = [
        Section::Appearance,
        Section::Terminal,
        Section::Notifications,
        Section::Keyboard,
        Section::Microphone,
        Section::Sessions,
        Section::Agents,
        Section::Agent(Agent::Claude),
        Section::Dictation,
        Section::Remote,
        Section::Background,
    ];
    for (pane, section) in sections.into_iter().enumerate() {
        cx.update(|cx| super::settings::open(Some(section), cx));
        pump(&mut cx, Duration::from_millis(400));
        capture_last(&mut cx, &out, &format!("10-settings-{pane:02}"));
    }
    cx.update(|cx| shell::later(cx, |shell, cx| shell.select_mode(molf_settings::gui::Mode::Light, cx)));
    pump(&mut cx, Duration::from_secs(1));
    capture(&mut cx, &out, "02-window-light");

    cx.update(|cx| shell::later(cx, |shell, cx| shell.quit_and_stop(cx)));
    pump(&mut cx, Duration::from_secs(1));
    let _ = std::fs::remove_dir_all(&scratch);
    0
}

/// Windows open away from every screen: the renderer draws them all the same.
pub struct Offscreen;

impl gpui::Global for Offscreen {}

/// The design's window: an agent that asks, one at work, one done, a build
/// beside the agent, one in another window's place and one hidden.
fn stage(cx: &mut VisualTestAppContext, home: &Path) {
    let molf = home.join("projects/molf");
    let script = |text: &str| vec!["-c".to_string(), format!("printf '{text}'; exec sleep 100000")];
    let transcript = "\\033[2mrunning 212 tests\\033[0m\\r\\ntest reconnect::backoff_caps ...... \\033[32mok\\033[0m\\r\\ntest pair::secret_is_single_use ... \\033[32mok\\033[0m\\r\\ntest pair::unknown_cert_refused ... \\033[31mFAILED\\033[0m\\r\\n\\r\\n\\033[32m●\\033[0m \\033[1mRead\\033[0m(molf-daemon/src/remote.rs)\\r\\n  ⎿  Read 412 lines\\r\\n\\r\\n Edit \\033[34mmolf-daemon/src/remote.rs\\033[0m?\\r\\n\\033[33m❯ 1. Yes\\033[0m\\r\\n  2. Yes, and don'\\''t ask again\\r\\n  3. No, tell me what to do instead\\r\\n";
    let build = "\\033[36m~/projects/molf\\033[0m \\033[32m❯\\033[0m cargo build --release\\r\\n   \\033[1;32mCompiling\\033[0m molf-layout v0.1.0\\r\\n   \\033[1;32mCompiling\\033[0m molf-daemon v0.1.0\\r\\n   \\033[1;32mCompiling\\033[0m molf v0.1.0\\r\\n    \\033[1;32mFinished\\033[0m `release` profile [optimized] in 41.07s\\r\\n\\033[36m~/projects/molf\\033[0m \\033[32m❯\\033[0m ";
    cx.update(|cx| {
        let shell = shell::shell(cx);
        shell.update(cx, |shell, cx| {
            let window = shell.model().active_window();
            let Some(group) = shell.model().window(window).map(|w| w.active_group()) else { return };
            shell.spawn_program(molf.clone(), "/bin/sh", script(transcript), Place::Window(window), cx);
            shell.spawn_program(home.join("nixos"), "/bin/sh", script(""), Place::Window(window), cx);
            shell.spawn_program(molf.clone(), "/bin/sh", script(""), Place::Window(window), cx);
            let right = Place::Edge { group, side: molf_layout::Side::Right };
            shell.spawn_program(molf.clone(), "/bin/sh", script(build), right, cx);
        });
    });
    pump(cx, Duration::from_secs(2));
    let ids: Vec<SessionId> = cx.update(|cx| shell::shell(cx).read(cx).sessions().iter().map(|info| info.id).collect());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let names = ["~", "fix the tests", "nixos", "review voice plan", "build"];
            for (id, name) in ids.iter().zip(names) {
                shell.rename(*id, Some(name.to_string()), cx);
            }
            if let Some(first) = ids.get(1) {
                shell.set_pinned(*first, true, cx);
            }
        })
    });
    // The daemon's answers to the renames come first: its lists know no
    // agent here, and would take back what is set below.
    pump(cx, Duration::from_secs(2));
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            let agents = [
                (1, AgentState::Waiting, Some(Ask::Edit("molf-daemon/src/remote.rs".into())), None),
                (2, AgentState::Working, None, None),
                (3, AgentState::Done, None, Some(now - 4 * 60)),
            ];
            for (index, state, ask, since) in agents {
                let Some(mut info) = ids.get(index).and_then(|id| shell.session(*id)).cloned() else { continue };
                info.agent = Some(AgentInfo { name: "claude".into(), state, what: None, seen: false, ask, since });
                shell.on_update(Update::SessionChanged { session: info }, cx);
            }
            if let Some(tab) = ids.get(1).and_then(|id| shell.model().tab_of(shell::layout_id(*id))) {
                let _ = shell.apply(cx, |ws| ws.select(tab));
            }
        })
    });
}

/// An action into the first window, as its key would send it.
fn dispatch(cx: &mut VisualTestAppContext, action: Box<dyn gpui::Action>) {
    let Some(window) = cx.update(|cx| cx.windows().first().copied()) else { return };
    let _ = cx.update_window(window, move |_, window, cx| window.dispatch_action(action, cx));
    pump(cx, Duration::from_millis(600));
}

fn close_dialogs(cx: &mut VisualTestAppContext) {
    use gpui_component::WindowExt as _;
    let Some(window) = cx.update(|cx| cx.windows().first().copied()) else { return };
    let _ = cx.update_window(window, |_, window, cx| window.close_all_dialogs(cx));
    pump(cx, Duration::from_millis(300));
}

fn pump(cx: &mut VisualTestAppContext, time: Duration) {
    let end = Instant::now() + time;
    while Instant::now() < end {
        cx.advance_clock(Duration::from_millis(16));
        for window in cx.update(|cx| cx.windows()) {
            let _ = cx.update_window(window, |_, window, _| window.refresh());
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// The window opened last, alone: the Settings window.
fn capture_last(cx: &mut VisualTestAppContext, out: &Path, name: &str) {
    let Some(window) = cx.update(|cx| cx.windows().last().copied()) else { return };
    save(cx, window, &out.join(format!("{name}.png")), name);
}

fn save(cx: &mut VisualTestAppContext, window: AnyWindowHandle, path: &Path, name: &str) {
    match cx.capture_screenshot(window) {
        Ok(image) => write_png(image.width(), image.height(), image.as_raw(), path),
        Err(error) => eprintln!("{name}: {error}"),
    }
}

fn write_png(width: u32, height: u32, rgba: &[u8], path: &Path) {
    let file = std::fs::File::create(path).expect("snapshot file");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder.write_header().and_then(|mut writer| writer.write_image_data(rgba));
    match written {
        Ok(()) => eprintln!("{}", path.display()),
        Err(error) => eprintln!("{}: {error}", path.display()),
    }
}

fn capture(cx: &mut VisualTestAppContext, out: &Path, name: &str) {
    let windows: Vec<AnyWindowHandle> = cx.update(|cx| cx.windows());
    for (index, window) in windows.into_iter().enumerate() {
        save(cx, window, &out.join(format!("{name}-{index}.png")), name);
    }
}

/// `MOLF_WINDOW_SHOTS=DIR` in a running molf: the windows as the Mac shows
/// them, title bar and all, driven by lines appended to `DIR/do` — one per
/// 300 ms: `shot NAME`, `action NAME [JSON]`, `key KEYSTROKE`, `move X Y`,
/// `click X Y [COUNT]`, `rclick X Y`, `drag X1 Y1 X2 Y2`, `resize W H`,
/// `activate`; `@N` first picks the window. A process may read its own
/// windows without the Screen Recording permission.
#[cfg(target_os = "macos")]
pub fn watch_windows(dir: PathBuf, cx: &mut gpui::App) {
    let _ = std::fs::create_dir_all(&dir);
    let user_initiated_latency_critical: u64 = 0x00FF_FFFF | 0xFF_0000_0000;
    let reason = objc2_foundation::NSString::from_str("window shots");
    let activity: *mut objc2::runtime::AnyObject = unsafe {
        let info: *mut objc2::runtime::AnyObject = objc2::msg_send![objc2::class!(NSProcessInfo), processInfo];
        objc2::msg_send![info, beginActivityWithOptions: user_initiated_latency_critical, reason: &*reason]
    };
    std::mem::forget(unsafe { objc2::rc::Retained::retain(activity) });
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let script = dir.join("do");
            let Ok(text) = std::fs::read_to_string(&script) else { continue };
            let mut lines = text.lines();
            let Some(line) = lines.next() else { continue };
            let rest: Vec<&str> = lines.collect();
            let _ = std::fs::write(&script, if rest.is_empty() { String::new() } else { rest.join("\n") + "\n" });
            let line = line.trim().to_string();
            let dir = dir.clone();
            cx.update(move |cx| drive(&line, &dir, cx));
        }
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn drive(line: &str, dir: &Path, cx: &mut gpui::App) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point, px, size};
    let (index, line) = match line.strip_prefix('@') {
        Some(rest) => {
            let (n, rest) = rest.split_once(' ').unwrap_or((rest, ""));
            (n.parse().unwrap_or(0), rest)
        }
        None => (0, line),
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    let number = |i: usize| words.get(i).and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.);
    let at = |i: usize| point(px(number(i)), px(number(i + 1)));
    if words.first() == Some(&"front") {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            for window in objc2_app_kit::NSApplication::sharedApplication(mtm).windows().iter().filter(|w| w.isVisible()) {
                window.orderFrontRegardless();
            }
        }
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, _| window.refresh());
        }
        return;
    }
    if words.first() == Some(&"shot") {
        let name = words.get(1).copied().unwrap_or("shot");
        let Some(mtm) = objc2::MainThreadMarker::new() else { return };
        let windows = objc2_app_kit::NSApplication::sharedApplication(mtm).orderedWindows();
        for window in windows.iter().filter(|w| w.isVisible()) {
            window.orderFrontRegardless();
        }
        let mut listing = String::new();
        for (i, window) in windows.iter().enumerate() {
            let frame = window.frame();
            listing += &format!(
                "{i} number={} visible={} key={} frame={:?}\n",
                window.windowNumber(),
                window.isVisible(),
                window.isKeyWindow(),
                frame
            );
            if window.isVisible() {
                own_window::write(window.windowNumber() as u32, &dir.join(format!("{name}-{i}.png")));
            }
        }
        listing += &format!("gpui windows: {}\n", cx.windows().len());
        for (i, handle) in cx.windows().into_iter().enumerate() {
            let path = dir.join(format!("{name}-gpui-{i}.png"));
            let _ = handle.update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
                if let Ok(image) = window.render_to_image() {
                    write_png(image.width(), image.height(), image.as_raw(), &path);
                }
            });
        }
        let _ = std::fs::write(dir.join(format!("{name}.txt")), listing);
        return;
    }
    let Some(window) = cx.windows().get(index).copied() else { return };
    let words2 = words.clone();
    let _ = window.update(cx, move |_, window, cx| {
        let words = words2;
        let down = |position, count| {
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: count,
                first_mouse: false,
            })
        };
        let up = |position, count| {
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: count,
            })
        };
        let moved = |position, pressed_button| {
            PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button, modifiers: Modifiers::default() })
        };
        match words.first().copied() {
            Some("action") => {
                let data = words.get(2).and_then(|json| serde_json::from_str(&words[2..].join(" ")).ok().or_else(|| serde_json::from_str(json).ok()));
                match cx.build_action(words.get(1).copied().unwrap_or(""), data) {
                    Ok(action) => window.dispatch_action(action, cx),
                    Err(error) => eprintln!("{line}: {error}", line = words.join(" ")),
                }
            }
            Some("key") => {
                if let Ok(keystroke) = gpui::Keystroke::parse(words.get(1).copied().unwrap_or("")) {
                    window.dispatch_keystroke(keystroke, cx);
                }
            }
            Some("move") => {
                window.dispatch_event(moved(at(1), None), cx);
            }
            Some("click") => {
                let count = words.get(3).and_then(|w| w.parse().ok()).unwrap_or(1);
                window.dispatch_event(moved(at(1), None), cx);
                window.dispatch_event(down(at(1), count), cx);
                window.dispatch_event(up(at(1), count), cx);
            }
            Some("rclick") => {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Right,
                        position: at(1),
                        modifiers: Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Right,
                        position: at(1),
                        modifiers: Modifiers::default(),
                        click_count: 1,
                    }),
                    cx,
                );
            }
            Some("drag") => {
                let (from, to) = (at(1), at(3));
                window.dispatch_event(moved(from, None), cx);
                window.dispatch_event(down(from, 1), cx);
                for step in 1..=10 {
                    let t = step as f32 / 10.;
                    let position = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
                    window.dispatch_event(moved(position, Some(MouseButton::Left)), cx);
                }
                window.dispatch_event(up(to, 1), cx);
            }
            Some("resize") => window.resize(size(px(number(1)), px(number(2)))),
            Some("activate") => window.activate_window(),
            _ => eprintln!("unknown: {}", words.join(" ")),
        }
    });
}

#[cfg(target_os = "macos")]
mod own_window {
    use std::{ffi::c_void, os::unix::ffi::OsStrExt, path::Path};

    type Ref = *const c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCreateImage(bounds: Rect, list: u32, window: u32, image: u32) -> Ref;
    }
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageDestinationCreateWithURL(url: Ref, kind: Ref, count: usize, options: Ref) -> Ref;
        fn CGImageDestinationAddImage(destination: Ref, image: Ref, properties: Ref);
        fn CGImageDestinationFinalize(destination: Ref) -> bool;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(alloc: Ref, path: *const u8, len: isize, dir: bool) -> Ref;
        fn CFStringCreateWithCString(alloc: Ref, text: *const u8, encoding: u32) -> Ref;
        fn CFRelease(object: Ref);
    }

    const INCLUDING_WINDOW: u32 = 8;
    const BOUNDS_IGNORE_FRAMING: u32 = 1;
    const UTF8: u32 = 0x0800_0100;
    #[repr(C)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    const NULL_RECT: Rect = Rect { x: f64::INFINITY, y: f64::INFINITY, width: 0., height: 0. };

    pub fn write(number: u32, path: &Path) {
        unsafe {
            let image = CGWindowListCreateImage(NULL_RECT, INCLUDING_WINDOW, number, BOUNDS_IGNORE_FRAMING);
            if image.is_null() {
                return;
            }
            let bytes = path.as_os_str().as_bytes();
            let url = CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize, false);
            let kind = CFStringCreateWithCString(std::ptr::null(), c"public.png".as_ptr().cast(), UTF8);
            let destination = CGImageDestinationCreateWithURL(url, kind, 1, std::ptr::null());
            if !destination.is_null() {
                CGImageDestinationAddImage(destination, image, std::ptr::null());
                CGImageDestinationFinalize(destination);
                CFRelease(destination);
            }
            CFRelease(kind);
            CFRelease(url);
            CFRelease(image);
        }
    }
}
