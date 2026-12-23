//! Layer 2: the real window on GPUI's test platform, with the shipped
//! keymap and a stand-in daemon. This file is the harness — the start, and
//! the helpers every subsystem's tests share; the tests themselves are in
//! the files beside it, one per subsystem.

mod attention;
mod fake_daemon;
mod files;
mod hosts;
mod keys;
mod layout;
mod link;
mod list;
mod marks;
mod mouse;
mod pairing;
mod pictures;
mod problems;
mod settings;
mod terminal;
mod voice;

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    Window, point, px,
    test::{ElementSnapshot, TestEventExt as _, TestWindowExt as _},
};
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
/// one window: the first opened by the start itself, the rest as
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
        // Animations run on the test's clock, which stands still unless a
        // test moves it: a dialog would never finish sliding in, and take a
        // click where it began. Reduced motion lands them on their last
        // frame at once.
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
            daemon.0.slow_install.set(name.starts_with("bare-slow-"));
            // A host named "slow-…" keeps its tries open until the test
            // ends them.
            daemon.0.hang.set(name.starts_with("slow-"));
            // "old-…" runs a daemon of another build.
            daemon.0.other_build.set(name.starts_with("old-"));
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

/// Out of sight: its tab closed and the session alive, as a close leaves a
/// session a program runs in.
fn hide(cx: &mut TestAppContext, session: u64) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.apply(cx, |ws| ws.tab_of(SessionId::new(0, session)).map(|tab| drop(ws.close_tab(tab))));
        })
    });
    cx.run_until_parked();
}

fn sessions(cx: &mut TestAppContext) -> Vec<u64> {
    cx.update(|cx| shell::shell(cx).read(cx).sessions().into_iter().map(|(k, _)| k.id).collect())
}

fn model(cx: &mut TestAppContext) -> molf_layout::Workspace {
    cx.update(|cx| shell::shell(cx).read(cx).model().clone())
}

// ── The window, as a person has it ──────────────────────────────────────────
//
// Elements are named by their GPUI id, the one the code gives them: the Kit's
// own controls can be found as they are, ours where they say `test_support`.
// A missing one fails with the ids that are there.

/// One step in `window`, and everything that follows from it.
fn act<R>(cx: &mut TestAppContext, window: AnyWindowHandle, step: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    cx.run_until_parked();
    let result = cx.update_window(window, |_, window, cx| step(window, cx)).expect("the window is open");
    cx.run_until_parked();
    result
}

/// The element as it is drawn now.
fn find(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> ElementSnapshot {
    act(cx, window, |window, cx| {
        window.render_frame(cx);
        window.find(id)
    })
}

fn bounds(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> Bounds<Pixels> {
    find(cx, window, id).bounds()
}

/// Whether a person sees it.
fn has(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    act(cx, window, |window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some_and(|element| element.visible())
    })
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    act(cx, window, |window, cx| window.click(id, cx));
}

/// A click at a place no element of its own marks: a terminal's cell.
fn click_at(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>, modifiers: Modifiers) {
    act(cx, window, |window, cx| window.change_modifiers(modifiers, cx));
    act(cx, window, |window, cx| window.pointer_down(at, MouseButton::Left, cx));
    act(cx, window, |window, cx| window.pointer_up(at, MouseButton::Left, cx));
    act(cx, window, |window, cx| window.change_modifiers(Modifiers::default(), cx));
}

/// Press on `from`, move through a few points to `to`, release there. A step
/// at a time, not the Kit's `drag`: what a move sets off elsewhere — the
/// shell hears of the drag, another window its border — is done before the
/// next, as it is under a hand.
fn drag(cx: &mut TestAppContext, window: AnyWindowHandle, from: Point<Pixels>, to: Point<Pixels>) {
    act(cx, window, |window, cx| window.pointer_down(from, MouseButton::Left, cx));
    for i in 1..=5 {
        let at = from + (to - from) * (i as f32 / 5.0);
        act(cx, window, |window, cx| window.pointer_move(at, Some(MouseButton::Left), cx));
    }
    act(cx, window, |window, cx| window.pointer_up(to, MouseButton::Left, cx));
    // A release outside the window waits to hear which window the pointer
    // entered before it decides.
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
}

/// [`drag`] from the middle of one element to the middle of another.
fn drag_onto(cx: &mut TestAppContext, window: AnyWindowHandle, from: impl Into<ElementId>, to: impl Into<ElementId>) {
    let (from, to) = (bounds(cx, window, from).center(), bounds(cx, window, to).center());
    drag(cx, window, from, to);
}

/// [`drag`] onto the right edge of a group, where a drop splits it.
fn drag_to_right_edge(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    from: impl Into<ElementId>,
    group: impl Into<ElementId>,
) {
    let (from, group) = (bounds(cx, window, from).center(), bounds(cx, window, group));
    drag(cx, window, from, point(group.right() - px(10.), group.center().y));
}

/// The ids of a session's tab, of its cross, and of a window's active group.
fn tab(ws: &molf_layout::Workspace, session: u64) -> ElementId {
    ("tab", ws.tab_of(SessionId::new(0, session)).expect("the session has a tab").0).into()
}

fn tab_close(ws: &molf_layout::Workspace, session: u64) -> ElementId {
    ("close", ws.tab_of(SessionId::new(0, session)).expect("the session has a tab").0).into()
}

fn body(ws: &molf_layout::Workspace, window: usize) -> ElementId {
    ("body", ws.windows()[window].active_group().0).into()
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
    act(cx, window, |window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, session)).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
    })
}

fn dialog_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    use gpui_kit::component::WindowExt as _;
    act(cx, window, |window, cx| window.has_active_dialog(cx))
}

/// The settings window, once something opened it.
fn settings_window(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| shell::shell(cx).read(cx).settings_window()).map(|(handle, _)| handle).expect("no settings window")
}

/// The settings window, opened by its key from `window`, at `section`.
fn open_settings(cx: &mut TestAppContext, window: AnyWindowHandle, section: impl Into<ElementId>) -> AnyWindowHandle {
    cx.simulate_keystrokes(window, "ctrl-,");
    let settings = settings_window(cx);
    press(cx, settings, section);
    settings
}

/// Another host whose daemon says it runs on "devbox", in a window
/// started against this machine's stand-in; its number and the window.
fn with_devbox(cx: &mut TestAppContext) -> (super::table::HostId, AnyWindowHandle) {
    let (devbox, window, _) = with_devbox_beside(cx);
    (devbox, window)
}

/// [`with_devbox`], with this machine's stand-in, to tell what was asked of
/// which.
fn with_devbox_beside(cx: &mut TestAppContext) -> (super::table::HostId, AnyWindowHandle, Daemon) {
    let local = Daemon::default();
    launch_with_settings(cx, local.clone(), Some(r#"{ "hosts": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(super::host::driver::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    (1, cx.windows()[0], local)
}
