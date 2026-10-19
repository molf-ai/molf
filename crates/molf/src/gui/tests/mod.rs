//! Layer 2 (TS2): the real window on GPUI's test platform, with the shipped
//! keymap and a stand-in daemon. This file is the harness — the start, and
//! the helpers every subsystem's tests share; the tests themselves are in
//! the files beside it, one per subsystem.

mod accounts;
mod attention;
mod changes;
mod chat;
mod delete;
mod fake_daemon;
mod gone;
mod hosts;
mod integrations;
mod layout;
mod link;
mod list;
mod pairing;
mod paste;
mod plus;
mod ports;
mod preview;
mod projects;
mod settings;
mod terminal;
mod themes;
mod tray;
mod voice;
mod workspaces;
mod worktrees;

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gpui_kit::{AnyWindowHandle, Modifiers, MouseButton, Point, TestAppContext, VisualTestContext, point, px};
use molf_layout::{Node, Place, SessionId};
use molf_proto::{Call, CallResult, SessionInfo, Update};

use super::{
    host::driver::{Backend, DriverEvent, Events},
    shell::{self, Shell},
};
use fake_daemon::Daemon;

/// The test's directories, owned by its app: they outlive every write the
/// app makes and go with it.
struct TestDirs {
    _dir: tempfile::TempDir,
}

impl gpui_kit::Global for TestDirs {}

/// The stand-ins of the other hosts `hosts` names, by name, made
/// as the window asks for their lines.
#[derive(Clone, Default)]
struct Others(Rc<RefCell<std::collections::HashMap<String, Daemon>>>);

impl gpui_kit::Global for Others {}

impl Others {
    fn get(cx: &mut TestAppContext, name: &str) -> Daemon {
        cx.update(|cx| cx.global::<Others>().0.borrow().get(name).cloned().expect("a link to that host"))
    }
}

/// A window process against the stand-in, with `sessions` terminals in its
/// one window: the first opened by the start itself (W12), the rest as
/// `NewTerminal` opens them.
fn start(cx: &mut TestAppContext, sessions: u64) -> AnyWindowHandle {
    start_with(cx, sessions, Daemon::default())
}

/// [`start`] against a stand-in the test keeps a handle to.
fn start_with(cx: &mut TestAppContext, sessions: u64, daemon: Daemon) -> AnyWindowHandle {
    launch(cx, daemon);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            for _ in 1..sessions {
                shell.spawn_at(super::table::LOCAL, PathBuf::from("/"), Place::Window(window), cx);
            }
        })
    });
    cx.run_until_parked();
    let windows = cx.windows();
    assert_eq!(windows.len(), 1);
    windows[0]
}

/// The window process started against `daemon`, run until it settles.
fn launch(cx: &mut TestAppContext, daemon: Daemon) {
    launch_with_settings(cx, daemon, None);
}

/// [`launch`] with a `settings.json` in place before the start.
fn launch_with_settings(cx: &mut TestAppContext, daemon: Daemon, settings: Option<&str>) {
    launch_with_files(cx, daemon, settings, None);
}

/// [`launch`] with a `settings.json` and a `windows.json` in place before
/// the start.
fn launch_with_files(cx: &mut TestAppContext, daemon: Daemon, settings: Option<&str>, windows: Option<&str>) {
    launch_full(cx, daemon, settings, windows, None);
}

/// [`launch_with_files`] as `molf DIR` starts: a terminal in `cwd` too.
fn launch_full(
    cx: &mut TestAppContext,
    daemon: Daemon,
    settings: Option<&str>,
    windows: Option<&str>,
    cwd: Option<PathBuf>,
) {
    let temp = tempfile::tempdir().unwrap();
    let dirs = molf_platform::Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
    if let Some(settings) = settings {
        std::fs::create_dir_all(&dirs.config).unwrap();
        std::fs::write(dirs.settings_file(), settings).unwrap();
    }
    if let Some(windows) = windows {
        std::fs::create_dir_all(&dirs.state).unwrap();
        std::fs::write(dirs.windows_state_file(), windows).unwrap();
    }
    cx.update(|cx| {
        cx.set_global(TestDirs { _dir: temp });
        gpui_kit::init(cx);
        // Animations run on the clock of the real world, not the test's
        // (TS2): a dialog still sliding in takes a click where it was a frame
        // ago. Reduced motion lands them on their last frame at once.
        cx.set_reduce_motion(true);
        crate::gui::themes::init(cx);
        molf_keymap::install(cx, &molf_keymap::load(molf_platform::Platform::Linux, None));
        let others = Others::default();
        cx.set_global(others.clone());
        let remote: shell::RemoteBackend = Box::new(move |name, _, _| {
            let daemon = Daemon::default();
            // A host named "bad-…" is a typo nobody answers to.
            if name.starts_with("bad-") {
                *daemon.0.unreachable.borrow_mut() = Some(super::host::driver::Failure::Said(format!(
                    "ssh: Could not resolve hostname {name}: Name or service not known"
                )));
            }
            // A host named "mute-…" never says a word back.
            if name.starts_with("mute-") {
                *daemon.0.unreachable.borrow_mut() = Some(super::host::driver::Failure::NoAnswer);
            }
            // A host named "bare-…" lets molf in and has no molf.
            daemon.0.bare.set(name.starts_with("bare-"));
            // A host named "slow-…" keeps its tries open until the test
            // ends them.
            daemon.0.hang.set(name.starts_with("slow-"));
            // "empty-old-…" runs a daemon of another build with no
            // sessions, "old-…" one with two (D223).
            if name.starts_with("empty-old-") {
                *daemon.0.other_build.borrow_mut() = Some(Some(0));
            } else if name.starts_with("old-") {
                *daemon.0.other_build.borrow_mut() = Some(Some(2));
            }
            others.0.borrow_mut().insert(name.to_string(), daemon.clone());
            Box::new(daemon)
        });
        Shell::start_for_tests(dirs, Box::new(daemon), remote, (PathBuf::from("/"), cwd), cx);
    });
    cx.run_until_parked();
}

/// News from the daemon about one session, as if it had sent it.
fn change(cx: &mut TestAppContext, session: u64, edit: impl FnOnce(&mut SessionInfo)) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let mut info = shell.session(SessionId::new(0, session)).expect("the session exists").clone();
            edit(&mut info);
            shell.on_update(super::table::LOCAL, Update::SessionChanged { session: info }, cx);
        })
    });
    cx.run_until_parked();
}

/// Pinned as the menu pins it (D115).
fn pin(cx: &mut TestAppContext, session: u64) {
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_pinned(SessionId::new(0, session), true, cx)));
    cx.run_until_parked();
}

fn pinned(cx: &mut TestAppContext) -> Vec<u64> {
    cx.update(|cx| {
        shell::shell(cx).read(cx).sessions().into_iter().filter(|(_, s)| s.pinned).map(|(k, _)| k.id).collect()
    })
}

fn sessions(cx: &mut TestAppContext) -> Vec<u64> {
    cx.update(|cx| shell::shell(cx).read(cx).sessions().into_iter().map(|(k, _)| k.id).collect())
}

fn model(cx: &mut TestAppContext) -> molf_layout::Workspace {
    cx.update(|cx| shell::shell(cx).read(cx).model().clone())
}

fn center(cx: &mut VisualTestContext, selector: &'static str) -> Point<gpui_kit::Pixels> {
    cx.run_until_parked();
    cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}")).center()
}

/// Two clicks at `at`, the second counted as a double click.
fn double_click(cx: &mut VisualTestContext, at: Point<gpui_kit::Pixels>) {
    for click_count in [1, 2] {
        let (button, position, modifiers) = (MouseButton::Left, at, Modifiers::default());
        cx.simulate_event(gpui_kit::MouseDownEvent { button, position, modifiers, click_count, first_mouse: false });
        cx.simulate_event(gpui_kit::MouseUpEvent { button, position, modifiers, click_count });
    }
    cx.run_until_parked();
}

/// Press on `from`, move through a few points to `to`, release there.
fn drag(cx: &mut VisualTestContext, from: Point<gpui_kit::Pixels>, to: Point<gpui_kit::Pixels>) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for i in 1..=5 {
        let t = i as f32 / 5.0;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        cx.simulate_mouse_move(p, Some(MouseButton::Left), Modifiers::default());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    // A release outside the window waits to hear which window the pointer
    // entered before it decides.
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn tab_selector(ws: &molf_layout::Workspace, session: u64) -> &'static str {
    leak(format!("tab-{}", ws.tab_of(SessionId::new(0, session)).expect("the session has a tab").0))
}

fn body_selector(ws: &molf_layout::Workspace, window: usize) -> &'static str {
    leak(format!("body-{}", ws.windows()[window].active_group().0))
}

/// Groups that show terminals: the session list's own group is not counted.
fn terminal_groups(ws: &molf_layout::Workspace, window: usize) -> usize {
    ws.windows()[window].groups().filter(|g| !g.only_list()).count()
}

fn terminal_tabs(ws: &molf_layout::Workspace, window: usize) -> usize {
    ws.windows()[window].tabs().filter(|t| t.session().is_some()).count()
}

fn order(ws: &molf_layout::Workspace) -> Vec<u64> {
    ws.windows()[0].active().tabs().iter().filter_map(|t| t.session()).map(|s| s.id).collect()
}

fn terminal_focused(window: AnyWindowHandle, session: u64, cx: &mut TestAppContext) -> bool {
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, session)).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
    })
}

fn has(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) -> bool {
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    vcx.debug_bounds(selector).is_some()
}

fn dialog_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        use gpui_kit::component::WindowExt as _;
        window.has_active_dialog(cx)
    })
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, button: &'static str) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, button);
    vcx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

/// `settings.json` as the window last wrote it; empty before it has.
fn settings_text(cx: &mut TestAppContext) -> String {
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    std::fs::read_to_string(path).unwrap_or_default()
}

/// A folder of system sounds for the test, Glass and Ping in it, heard
/// only by the recorder; the folder and the two files.
fn sound_folder(cx: &mut TestAppContext) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let (glass, ping) = (temp.path().join("Glass.aiff"), temp.path().join("Ping.aiff"));
    for file in [&glass, &ping] {
        std::fs::write(file, b"FORM").unwrap();
    }
    let library = super::sound::Library::new(vec![temp.path().to_path_buf()], None);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, _| shell.sound_library_for_tests(library)));
    (temp, glass, ping)
}

/// What the shell played so far, in order.
fn played(cx: &mut TestAppContext) -> Vec<super::sound::Played> {
    cx.update(|cx| shell::shell(cx).read(cx).played.0.borrow().clone())
}

/// The settings window, once something opened it.
fn settings_window(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| shell::shell(cx).read(cx).settings_window()).map(|(handle, _)| handle).expect("no settings window")
}

/// The settings window, opened by its key from `window`, at `section`.
fn open_settings(cx: &mut TestAppContext, window: AnyWindowHandle, section: &'static str) -> AnyWindowHandle {
    cx.simulate_keystrokes(window, "ctrl-,");
    cx.run_until_parked();
    let settings = settings_window(cx);
    press(cx, settings, section);
    settings
}

/// Another host whose daemon says it runs on "devbox", in a window
/// started against this machine's stand-in; its number and the window.
fn with_devbox(cx: &mut TestAppContext) -> (super::table::HostId, AnyWindowHandle) {
    with_devbox_in(cx, r#"{ "hosts": ["devbox"] }"#)
}

/// [`with_devbox`] with this `settings.json`, which names devbox in `hosts`.
fn with_devbox_in(cx: &mut TestAppContext, settings: &str) -> (super::table::HostId, AnyWindowHandle) {
    launch_with_settings(cx, Daemon::default(), Some(settings));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(super::host::driver::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    (1, cx.windows()[0])
}
