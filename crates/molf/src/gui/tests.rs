//! Layer 2 (TS2): the real window on GPUI's test platform, with the shipped
//! keymap and a stand-in daemon. What windowing.md accepts for a single
//! window, and the gestures of the layout spike.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{AnyWindowHandle, Modifiers, MouseButton, Point, TestAppContext, VisualTestContext, point, px};
use molf_layout::{Node, Place, SessionId};
use molf_proto::{Call, CallResult, SessionInfo, Update};

use super::{
    link::{Backend, LinkEvent},
    shell::{self, Shell},
};

/// The test's directories, owned by its app: they outlive every write the
/// app makes and go with it.
struct TestDirs {
    _dir: tempfile::TempDir,
}

impl gpui_kit::Global for TestDirs {}

/// The stand-ins of the other computers `computers` names, by name, made
/// as the window asks for their lines.
#[derive(Clone, Default)]
struct Others(Rc<RefCell<std::collections::HashMap<String, Daemon>>>);

impl gpui_kit::Global for Others {}

impl Others {
    fn get(cx: &mut TestAppContext, name: &str) -> Daemon {
        cx.update(|cx| cx.global::<Others>().0.borrow().get(name).cloned().expect("a line to that computer"))
    }
}

/// The daemon as the window sees it, in memory: sessions named by their
/// number, and every call answered the daemon's way — the update it causes,
/// then its answer, through the one channel.
#[derive(Default)]
struct StandIn {
    events: RefCell<Option<UnboundedSender<LinkEvent>>>,
    sessions: RefCell<Vec<SessionInfo>>,
    next: RefCell<u64>,
    /// Spawned programs exit before the daemon lists them.
    exit_at_once: std::cell::Cell<bool>,
    /// What `RegisterGui` is answered with, when not the seat.
    register: RefCell<Option<CallResult>>,
    /// News sent ahead of the answer to `SubscribeSessions`: what reaches the
    /// window between taking the seat and having the list.
    before_list: RefCell<Vec<Update>>,
    /// Every call, in the order it was made.
    calls: RefCell<Vec<Call>>,
    /// Sessions with a program in the foreground, and its command line:
    /// `Kill` with `if_idle` is refused for them (D115).
    busy: RefCell<std::collections::HashMap<u64, String>>,
    /// What `OpenPairing` is answered with (MB4); `None` is a plain Ok
    /// that the dialog cannot show.
    pairing: RefCell<Option<CallResult>>,
    /// The paired phones `ListDevices` lists; `RevokeDevice` takes one out.
    devices: RefCell<Vec<molf_proto::DeviceInfo>>,
    /// `voice.enabled` off in this daemon's json (V8); on by default here,
    /// so that the dictation tests have a key that does something.
    voice_off: std::cell::Cell<bool>,
    /// `daemon.json`'s values as this daemon holds them (C13): the
    /// defaults until an edit arrives.
    daemon_json: RefCell<Option<serde_json::Value>>,
    /// What this daemon's hello says of its machine; `None` is the
    /// window's own machine, as a daemon it started would say.
    machine: RefCell<Option<molf_proto::Machine>>,
    /// Why it cannot be reached: what `ssh` says, or molf's own reason.
    unreachable: RefCell<Option<super::link::Failure>>,
    /// ssh lets molf in, and molf itself is not there.
    bare: std::cell::Cell<bool>,
    /// A daemon of another build runs, with this many sessions, until a
    /// connection replaces it (D204, D223).
    other_build: RefCell<Option<Option<usize>>>,
    /// The next connection replaces a daemon of another build.
    replace: std::cell::Cell<bool>,
    /// How many times one was replaced.
    replaced: std::cell::Cell<u32>,
    /// A try says nothing until the test does, through `events`: `ssh`
    /// waiting on a question.
    hang: std::cell::Cell<bool>,
    /// What the window last said of its questions (`Backend::asking`).
    asking: std::cell::Cell<bool>,
}

impl StandIn {
    fn daemon_settings(&self) -> molf_proto::DaemonSettingsState {
        let mut json = self.daemon_json.borrow_mut();
        let values = json
            .get_or_insert_with(|| {
                molf_settings::document::defaults::<molf_settings::DaemonSettings>(molf_platform::Platform::Linux)
            })
            .clone();
        molf_proto::DaemonSettingsState { values, overridden: Vec::new() }
    }

    fn edit_daemon_settings(&self, edits: Vec<molf_proto::SettingEdit>) {
        self.daemon_settings();
        let mut json = self.daemon_json.borrow_mut();
        let root = json.as_mut().unwrap();
        for edit in edits {
            let (last, parents) = edit.path.split_last().unwrap();
            let mut node = &mut *root;
            for part in parents {
                node = node.as_object_mut().unwrap().entry(part.clone()).or_insert(serde_json::json!({}));
            }
            node.as_object_mut().unwrap().insert(last.clone(), edit.value.unwrap_or(serde_json::Value::Null));
        }
    }
}

impl StandIn {
    fn answer(&self, call: Call) -> (CallResult, Vec<Update>) {
        let mut sessions = self.sessions.borrow_mut();
        let changed = |info: &SessionInfo| vec![Update::SessionChanged { session: info.clone() }];
        self.calls.borrow_mut().push(call.clone());
        match call {
            Call::RegisterGui => (self.register.borrow().clone().unwrap_or(CallResult::Ok), Vec::new()),
            Call::SubscribeSessions => {
                // The daemon says whether voice is on right after Hello (V8);
                // the stand-in says it with the list, which is the first
                // thing the window asks for.
                let mut updates = vec![Update::Voice { enabled: !self.voice_off.get() }];
                updates.append(&mut self.before_list.borrow_mut());
                (CallResult::Sessions { sessions: sessions.clone() }, updates)
            }
            Call::Spawn(spawn) => {
                let mut next = self.next.borrow_mut();
                *next += 1;
                let info = SessionInfo {
                    id: molf_proto::SessionId(*next),
                    incarnation: 1,
                    name: format!("session {next}"),
                    user_name: None,
                    cwd: spawn.cwd,
                    title: String::new(),
                    cols: 80,
                    rows: 24,
                    lifecycle: molf_proto::Lifecycle::Running,
                    agent: None,
                    pinned: false,
                };
                if self.exit_at_once.get() {
                    return (CallResult::Spawned { session: info }, Vec::new());
                }
                sessions.push(info.clone());
                (CallResult::Spawned { session: info.clone() }, vec![Update::SessionAdded { session: info }])
            }
            Call::Rename { session, name } => match sessions.iter_mut().find(|s| s.id == session) {
                Some(info) => {
                    info.name = name.clone().unwrap_or_else(|| format!("session {}", session.0));
                    info.user_name = name;
                    (CallResult::Ok, changed(info))
                }
                None => {
                    (CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::NoSuchSession)), Vec::new())
                }
            },
            Call::Kill { session, if_idle, .. } => {
                if if_idle && let Some(program) = self.busy.borrow().get(&session.0) {
                    let mut error = molf_proto::CallError::refused(molf_proto::RefusedReason::ProgramRunning);
                    error.details.get_or_insert_default().program = Some(program.as_str().into());
                    return (CallResult::Error(error), Vec::new());
                }
                sessions.retain(|s| s.id != session);
                (CallResult::Ok, vec![Update::SessionRemoved { session }])
            }
            Call::SetPinned { session, pinned } => match sessions.iter_mut().find(|s| s.id == session) {
                Some(info) if info.pinned != pinned => {
                    info.pinned = pinned;
                    (CallResult::Ok, changed(info))
                }
                _ => (CallResult::Ok, Vec::new()),
            },
            Call::MarkSeen { session } => match sessions.iter_mut().find(|s| s.id == session) {
                Some(info) => {
                    if let Some(agent) = info.agent.as_mut() {
                        agent.seen = true;
                    }
                    (CallResult::Ok, changed(info))
                }
                None => (CallResult::Ok, Vec::new()),
            },
            Call::OpenPairing => (self.pairing.borrow().clone().unwrap_or(CallResult::Ok), Vec::new()),
            Call::ListDevices => (CallResult::Devices { devices: self.devices.borrow().clone() }, Vec::new()),
            Call::RevokeDevice { fingerprint } => {
                self.devices.borrow_mut().retain(|d| d.fingerprint != fingerprint);
                (CallResult::Ok, Vec::new())
            }
            Call::SubscribeDaemonSettings => (CallResult::DaemonSettings(self.daemon_settings()), Vec::new()),
            Call::EditDaemonSettings { edits } => {
                self.edit_daemon_settings(edits);
                (CallResult::Ok, vec![Update::DaemonSettings(self.daemon_settings())])
            }
            Call::Agents { .. } => (CallResult::Agents { agents: Vec::new() }, Vec::new()),
            Call::RemoteStatus => (
                CallResult::RemoteStatus(molf_proto::RemoteStatus {
                    listening: Vec::new(),
                    connected: 0,
                    interfaces: vec![
                        molf_proto::Interface { name: "wlan0".into(), addrs: vec!["192.168.1.40".into()] },
                        molf_proto::Interface { name: "tailscale0".into(), addrs: vec!["100.94.12.7".into()] },
                        molf_proto::Interface { name: "lo".into(), addrs: vec!["127.0.0.1".into()] },
                    ],
                }),
                Vec::new(),
            ),
            _ => (CallResult::Ok, Vec::new()),
        }
    }
}

/// Shared with the shell, which owns its backend: the test keeps a handle to
/// change what the daemon knows.
#[derive(Clone, Default)]
struct Daemon(Rc<StandIn>);

impl Daemon {
    fn machine(&self) -> molf_proto::Machine {
        self.0
            .machine
            .borrow()
            .clone()
            .unwrap_or_else(|| molf_client::machine::local(&molf_platform::Dirs::new("/c", "/s", "/r")))
    }
}

impl Backend for Daemon {
    fn replace_next(&self) {
        self.0.replace.set(true);
    }

    fn asking(&self, open: bool) {
        self.0.asking.set(open);
    }

    fn connect(&self, _: bool, events: UnboundedSender<LinkEvent>) {
        if self.0.hang.get() {
            *self.0.events.borrow_mut() = Some(events);
            return;
        }
        let replace = self.0.replace.replace(false);
        if let Some(sessions) = *self.0.other_build.borrow() {
            if !replace {
                let refusal =
                    super::link::Refusal::OtherBuild { daemon: "a1b2c3d".into(), this: "test".into(), sessions };
                let _ = events.unbounded_send(LinkEvent::Refused(refusal));
                return;
            }
            self.0.replaced.set(self.0.replaced.get() + 1);
        }
        if replace {
            *self.0.other_build.borrow_mut() = None;
        }
        if let Some(said) = self.0.unreachable.borrow().clone() {
            let _ = events.unbounded_send(LinkEvent::Failed(said));
            return;
        }
        if self.0.bare.get() {
            let _ = events.unbounded_send(LinkEvent::Refused(super::link::Refusal::ServerMissing {
                build: "test".into(),
                platform: "Plan9 mips".into(),
                path: "/home/u/.molf/server/test/molf-server".into(),
            }));
            return;
        }
        let _ = events.unbounded_send(LinkEvent::Connected(None, Box::new(self.machine())));
        *self.0.events.borrow_mut() = Some(events);
    }

    fn request(&self, call: Call, reply: Box<dyn FnOnce(CallResult) + Send>) {
        let (result, updates) = self.0.answer(call);
        if let Some(events) = self.0.events.borrow().as_ref() {
            for update in updates {
                let _ = events.unbounded_send(LinkEvent::Update(update));
            }
        }
        reply(result);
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
                shell.spawn_at(super::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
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
        crate::themes::init(cx);
        cx.set_global(super::connection::Connection::default());
        molf_keymap::install(cx, &molf_keymap::load(molf_platform::Platform::Linux, None));
        let others = Others::default();
        cx.set_global(others.clone());
        let remote: shell::RemoteBackend = Box::new(move |name, _, _| {
            let daemon = Daemon::default();
            // A host named "bad-…" is a typo nobody answers to.
            if name.starts_with("bad-") {
                *daemon.0.unreachable.borrow_mut() = Some(super::link::Failure::Said(format!(
                    "ssh: Could not resolve hostname {name}: Name or service not known"
                )));
            }
            // A host named "mute-…" never says a word back.
            if name.starts_with("mute-") {
                *daemon.0.unreachable.borrow_mut() = Some(super::link::Failure::NoAnswer);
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
            shell.on_update(super::table::HERE, Update::SessionChanged { session: info }, cx);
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

/// Acceptance 1: a tab dragged onto the right edge of its group makes a
/// second group, with the same session in it.
#[gpui_kit::test]
fn a_tab_dragged_to_the_right_edge_makes_a_split(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let ws = model(cx);
    let (tab, body) = (tab_selector(&ws, 3), body_selector(&ws, 0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let body = vcx.debug_bounds(body).expect("the group's body");
    drag(&mut vcx, from, point(body.right() - px(10.), body.center().y));

    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!("no split: {:#?}", ws.windows()[0].root()) };
    assert_eq!(split.axis, molf_layout::Axis::Horizontal);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), SessionId::new(0, 3));
}

/// D123: a tab dropped before another takes that row's place in the list,
/// and the strip follows the list.
#[gpui_kit::test]
fn a_tab_dropped_on_another_tab_reorders(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let ws = model(cx);
    let (first, third) = (tab_selector(&ws, 1), tab_selector(&ws, 3));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, third), center(&mut vcx, first));
    drag(&mut vcx, from, to);
    assert_eq!(order(&model(cx)), vec![3, 1, 2]);
    assert_eq!(sessions(cx), vec![3, 1, 2], "the row moved with the tab");
}

/// D123: the strip is the list laid on its side. Across the line a tab
/// changes section — by a drop before a pinned tab, by a keyboard step past
/// a neighbour of the other section, by a drop on the line itself — and a
/// row dropped on a tab lands where the tab is, in the list and the strip.
#[gpui_kit::test]
fn a_tab_crossing_the_line_changes_section(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    pin(cx, 1);
    assert_eq!((pinned(cx), order(&model(cx))), (vec![1], vec![1, 2, 3]));

    // Dropped before the pinned tab: pinned, first.
    let ws = model(cx);
    let (first, third) = (tab_selector(&ws, 1), tab_selector(&ws, 3));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, third), center(&mut vcx, first));
    drag(&mut vcx, from, to);
    assert_eq!((pinned(cx), sessions(cx)), (vec![3, 1], vec![3, 1, 2]));
    assert_eq!(order(&model(cx)), vec![3, 1, 2]);

    // The moved tab is the selected one. A step right passes its pinned
    // neighbour; the next only crosses the line, first of the others; then
    // past the last of them, and the end holds. Back the same way: the
    // line is a step, last of the pinned, then past the pinned neighbour.
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1, 3], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!(sessions(cx), vec![1, 2, 3], "past the last unpinned tab");
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!(sessions(cx), vec![1, 2, 3], "and stops at the end");
    cx.simulate_keystrokes(window, "ctrl-shift-pageup");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pageup");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1, 3], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pageup");
    assert_eq!((pinned(cx), sessions(cx)), (vec![3, 1], vec![3, 1, 2]));
    assert_eq!(order(&model(cx)), vec![3, 1, 2]);

    // Dropped on the line: pinned, last among the pinned.
    let ws = model(cx);
    let second = tab_selector(&ws, 2);
    let line = leak(format!("line-{}", ws.windows()[0].active_group().0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, second), center(&mut vcx, line));
    drag(&mut vcx, from, to);
    assert_eq!((pinned(cx), sessions(cx)), (vec![3, 1, 2], vec![3, 1, 2]));

    // A row dropped on a tab: where the tab is, in both.
    let ws = model(cx);
    let third = tab_selector(&ws, 3);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, "session-2"), center(&mut vcx, third));
    drag(&mut vcx, from, to);
    assert_eq!(sessions(cx), vec![2, 3, 1]);
    assert_eq!(order(&model(cx)), vec![2, 3, 1]);
    assert_eq!(terminal_groups(&model(cx), 0), 1, "no split on the way");
}

/// Acceptance 6: next round the strip, `alt-3`, moving the tab, the cross
/// hides the tab and the session stays.
#[gpui_kit::test]
fn the_keyboard_walks_moves_and_hides_tabs(cx: &mut TestAppContext) {
    let window = start(cx, 4);
    let selected = |cx: &mut TestAppContext| {
        let ws = model(cx);
        ws.windows()[0].active().selected().unwrap().session().unwrap().id
    };
    assert_eq!(selected(cx), 4);
    cx.simulate_keystrokes(window, "ctrl-pagedown");
    assert_eq!(selected(cx), 1, "round the strip");
    cx.simulate_keystrokes(window, "ctrl-pageup");
    assert_eq!(selected(cx), 4);
    cx.simulate_keystrokes(window, "alt-3");
    assert_eq!(selected(cx), 3);
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!(order(&model(cx)), vec![1, 2, 4, 3]);
    assert_eq!(sessions(cx), vec![1, 2, 4, 3], "the list moved with the tab (D123)");
    cx.simulate_keystrokes(window, "alt-9");
    assert_eq!(selected(cx), 3, "nine is the last tab");

    // Pinned, its tab leads the strip and its button only hides it.
    pin(cx, 2);
    assert_eq!(order(&model(cx)), vec![2, 1, 4, 3]);
    assert_eq!(sessions(cx), vec![2, 1, 4, 3]);
    let ws = model(cx);
    let close = leak(format!("close-{}", ws.tab_of(SessionId::new(0, 2)).unwrap().0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, close);
    vcx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(order(&model(cx)), vec![1, 4, 3], "the dash hides the tab");
    assert!(sessions(cx).contains(&2), "and the session lives on");

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert_eq!(terminal_tabs(&model(cx), 0), 2);
    assert!(!sessions(cx).contains(&3), "an unpinned session at its prompt ends with its tab");
}

/// Acceptance 7: three groups `[[a / b] | c]`; right from the bottom left
/// goes to the right one.
#[gpui_kit::test]
fn focus_moves_by_geometry(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-d");
    let right = model(cx).windows()[0].active_group();
    cx.simulate_keystrokes(window, "ctrl-shift-left");
    cx.simulate_keystrokes(window, "ctrl-shift-e");
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 3);
    let bottom_left = ws.windows()[0].active_group();
    assert_ne!(bottom_left, right);
    cx.simulate_keystrokes(window, "ctrl-shift-right");
    assert_eq!(model(cx).windows()[0].active_group(), right);
}

/// Acceptance 5, the first half: to the pane on the right with no pane there
/// splits; back to the left joins again.
#[gpui_kit::test]
fn moving_a_tab_to_a_pane_by_keyboard(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-alt-right");
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 2);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), SessionId::new(0, 2));
    cx.simulate_keystrokes(window, "ctrl-shift-alt-left");
    assert_eq!(terminal_groups(&model(cx), 0), 1);
}

/// C7, W11: the macOS defaults — `cmd-*` — drive the same actions as the
/// Linux set. Pressed on the test platform, where `cmd` is the platform key
/// on every system, with the macOS map installed in place of the Linux one
/// (`install` starts from scratch). That a Mac hands `cmd-t` to GPUI the
/// owner saw with his own hands (2026-09-26); the rest of the map follows
/// the same path as here.
#[gpui_kit::test]
fn the_macos_defaults_drive_the_same_actions(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.update(|cx| {
        let refused = molf_keymap::install(cx, &molf_keymap::load(molf_platform::Platform::MacOs, None));
        assert!(refused.is_empty(), "{refused:?}");
    });
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    assert_eq!(terminal_tabs(&model(cx), 0), 2, "the Linux chord means nothing with the macOS map");

    cx.simulate_keystrokes(window, "cmd-t");
    assert_eq!(terminal_tabs(&model(cx), 0), 3, "cmd-t: a new terminal");
    cx.simulate_keystrokes(window, "cmd-d");
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 2, "cmd-d: a split, with a new terminal in it");
    assert_eq!(terminal_tabs(&ws, 0), 4);
    let right = ws.windows()[0].active_group();
    cx.simulate_keystrokes(window, "cmd-alt-left");
    let left = model(cx).windows()[0].active_group();
    assert_ne!(left, right, "cmd-alt-left: the pane on the left");
    cx.simulate_keystrokes(window, "cmd-alt-right");
    assert_eq!(model(cx).windows()[0].active_group(), right, "cmd-alt-right: back");

    cx.simulate_keystrokes(window, "cmd-alt-left");
    cx.simulate_keystrokes(window, "cmd-2");
    let ws = model(cx);
    let shown = ws.selected_session(ws.windows()[0].id).expect("a terminal in front");
    assert_eq!(order(&ws)[1], shown.id, "cmd-2: the second tab of the group");
    cx.simulate_keystrokes(window, "cmd-w");
    assert_eq!(terminal_tabs(&model(cx), 0), 3, "cmd-w: the tab closed");
    assert!(!sessions(cx).contains(&shown.id), "and the unpinned session at its prompt ended (D115)");
}

/// D159: the zoom keys are edits of `appearance.zoom`, and the window follows
/// the value — the rem of the interface and the font of every terminal. A
/// held key steps from the last press, not from a file not yet written back;
/// `ctrl-0` takes the key out of the file.
#[gpui_kit::test]
fn the_zoom_keys_scale_the_interface_and_the_terminals(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let now = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = shell::shell(cx).read(cx);
            (shell.settings().appearance.zoom.get(), shell.look(cx).font_size)
        })
    };
    let rem = |cx: &mut TestAppContext| {
        gpui_kit::AppContext::update_window(cx, window, |_, window, _| window.rem_size()).unwrap()
    };
    let file = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    assert_eq!(now(cx), (1.0, 13.0));
    assert_eq!(rem(cx), px(16.));

    cx.simulate_keystrokes(window, "ctrl-=");
    assert_eq!(now(cx), (1.1, 13.0 * 1.1));
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"zoom\": 1.1"));
    assert_eq!(rem(cx), px(16. * 1.1), "the interface grows with the terminal");

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.zoom(shell::Zoom::In, cx);
            shell.zoom(shell::Zoom::In, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(now(cx).0, 1.5, "two presses before the file came back: two steps");

    cx.simulate_keystrokes(window, "ctrl--");
    assert_eq!(now(cx).0, 1.25);
    cx.simulate_keystrokes(window, "ctrl-0");
    assert_eq!(now(cx), (1.0, 13.0));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("zoom"), "reset leaves no key behind");
    assert_eq!(rem(cx), px(16.));
}

#[gpui_kit::test]
fn a_tab_released_outside_opens_a_window_and_comes_back(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let tab = tab_selector(&ws, 2);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let size = vcx.update(|window, _| window.viewport_size());
    drag(&mut vcx, from, point(size.width + px(300.), size.height + px(300.)));

    let ws = model(cx);
    assert_eq!(ws.windows().len(), 2, "a window of its own");
    assert_eq!(cx.windows().len(), 2, "and a GPUI window for it");
    let torn = ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().0;
    assert_eq!(torn, ws.windows()[1].id);

    // The keyboard brings it back: DetachTab in a window of one tab returns it.
    let handle = cx.update(|cx| shell::shell(cx).read(cx).handle(torn)).unwrap();
    cx.simulate_keystrokes(handle, "ctrl-shift-n");
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(cx.windows().len(), 1, "the emptied GPUI window closed");
    assert_eq!(terminal_tabs(&ws, 0), 2);
}

/// Acceptance 6, the last part: the only terminal of a window can be dragged
/// out, and that moves the window — its session list goes along — rather
/// than leaving one behind with nothing but the list (W25 in the archive).
#[gpui_kit::test]
fn the_last_tab_of_a_window_can_be_dragged_out(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let ws = model(cx);
    let tab = tab_selector(&ws, 1);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let size = vcx.update(|window, _| window.viewport_size());
    drag(&mut vcx, from, point(size.width + px(200.), px(50.)));
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(terminal_tabs(&ws, 0), 1);
    assert!(ws.windows()[0].list_tab().is_some(), "the list went with its window");
    assert_eq!(cx.windows().len(), 1);
}

/// The keyboard is in the terminal of the active tab after a move, not left
/// on the window's root (the archive's focus defects, W11).
#[gpui_kit::test]
fn focus_follows_the_active_tab(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-alt-right");
    cx.run_until_parked();
    let session = model(cx).windows()[0].active().selected().unwrap().session().unwrap();
    let focused = VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(session).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
    });
    assert!(focused, "the moved tab has the keyboard");
}

#[gpui_kit::test]
fn escape_cancels_a_drag(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let (tab, body) = (tab_selector(&ws, 2), body_selector(&ws, 0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let bounds = vcx.debug_bounds(body).unwrap();
    let to = point(bounds.right() - px(10.), bounds.center().y);
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_mouse_move(point(to.x - px(1.), to.y), Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_keystrokes("escape");
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(terminal_groups(&model(cx), 0), 1, "nothing moved");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).drag().is_none()));
}

/// A border dragged with the mouse moves by the pointer and stops at the
/// minimum width of a group.
#[gpui_kit::test]
fn a_border_follows_the_pointer(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-alt-right");
    let ws = model(cx);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let groups: Vec<_> = ws.windows()[0].groups().map(|g| g.id).collect();
    let left = vcx.debug_bounds(leak(format!("body-{}", groups[0].0))).unwrap();
    let right = vcx.debug_bounds(leak(format!("body-{}", groups[1].0))).unwrap();
    let edge = point((left.right() + right.left()) / 2.0, left.center().y);
    drag(&mut vcx, edge, point(edge.x - px(150.), edge.y));
    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    assert!(split.children[0].ratio < 0.45, "{:?}", split.children.iter().map(|c| c.ratio).collect::<Vec<_>>());
}

/// Tabs with one name are still different tabs: the label was the element's
/// id once, and a drag started on one tab carried another (found live on
/// step 4, where every shell was named after the same folder).
#[gpui_kit::test]
fn tabs_with_one_name_are_told_apart(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    for session in 1..=3 {
        change(cx, session, |info| info.name = "home".into());
    }
    let ws = model(cx);
    let (tab, body) = (tab_selector(&ws, 2), body_selector(&ws, 0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let body = vcx.debug_bounds(body).unwrap();
    drag(&mut vcx, from, point(body.right() - px(10.), body.center().y));
    let ws = model(cx);
    assert_eq!(
        ws.windows()[0].active().tabs()[0].session().unwrap(),
        SessionId::new(0, 2),
        "the tab under the pointer moved"
    );
}

/// Acceptance 8 and W9: closing a window while another is alive hides its
/// tabs — the sessions live on — and the window goes.
#[gpui_kit::test]
fn closing_one_of_two_windows_hides_its_tabs(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 2);
    // What the close button does. `simulate_close` of the test platform
    // cannot outlive a window that removes itself, so the handler's body is
    // called as it is.
    let torn = ws.windows()[1].id;
    cx.update(|cx| super::window::WindowView::request_close(torn, cx));
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(cx.windows().len(), 1);
    assert_eq!(terminal_tabs(&ws, 0), 1, "the torn tab is hidden");
    assert_eq!(sessions(cx).len(), 2, "and its session lives on");
}

/// Two clicks on the close button of a window that is closing: the second
/// finds the window gone, and that is not the last window being closed.
#[gpui_kit::test]
fn closing_a_window_twice_does_not_quit(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    let torn = model(cx).windows()[1].id;
    cx.update(|cx| {
        super::window::WindowView::request_close(torn, cx);
        super::window::WindowView::request_close(torn, cx);
    });
    cx.run_until_parked();
    assert_eq!(model(cx).windows().len(), 1);
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).quitting()), "one window is left, and it stays");
    // The last one does quit.
    let last = model(cx).windows()[0].id;
    cx.update(|cx| super::window::WindowView::request_close(last, cx));
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}

/// D105: a daemon stopped on purpose — from the tray or `molf --stop` — takes
/// every window with it.
#[gpui_kit::test]
fn a_daemon_stopped_on_purpose_closes_the_windows(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.on_update(super::table::HERE, Update::ShuttingDown, cx))
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}

/// Acceptance 8: the last tab of the only window hidden — the window stays,
/// empty, and keyboard focus is not left on a hidden terminal.
#[gpui_kit::test]
fn hiding_the_last_tab_leaves_the_window_empty(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    pin(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(terminal_tabs(&ws, 0), 0);
    assert_eq!(cx.windows().len(), 1);
    let terminal_focused = VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).contains_focused(window, cx)
    });
    assert!(!terminal_focused);
    // A new terminal from the empty window lands in it.
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
}

fn terminal_focused(window: AnyWindowHandle, session: u64, cx: &mut TestAppContext) -> bool {
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, session)).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
    })
}

/// S2: into the list and out again with the keyboard; F2 renames in place and
/// Escape gives the keyboard straight back to the terminal.
#[gpui_kit::test]
fn the_list_renames_and_hands_the_keyboard_back(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    assert!(terminal_focused(window, 2, cx));
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    assert!(!terminal_focused(window, 2, cx), "the list has the keyboard");
    cx.simulate_keystrokes(window, "up");
    cx.simulate_keystrokes(window, "f2");
    cx.simulate_input(window, "build");
    cx.simulate_keystrokes(window, "enter");
    let name = cx.update(|cx| shell::shell(cx).read(cx).sessions()[0].1.name.clone());
    assert_eq!(name, "build", "the cursor went up to the first row");
    cx.simulate_keystrokes(window, "escape");
    assert!(terminal_focused(window, 2, cx), "Escape gives the keyboard back at once");
}

/// S2: a click on a hidden session's row opens it in the active group of
/// this window, and the keyboard goes with it.
#[gpui_kit::test]
fn a_hidden_session_comes_back_from_the_list(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    pin(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    vcx.simulate_click(row, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(order(&model(cx)), vec![2, 1], "back, and pinned tabs lead");
    assert!(terminal_focused(window, 2, cx));
}

/// D115: closing the tab of an unpinned session with a program running asks
/// first. Cancel leaves everything, Pin & hide keeps the session out of
/// sight, Stop ends exactly the process asked about.
#[gpui_kit::test]
fn closing_a_busy_session_asks_what_to_do(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 3, daemon.clone());
    for id in [2, 3] {
        daemon.0.busy.borrow_mut().insert(id, "npm run dev".into());
    }
    let dialog = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).update(|window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.has_active_dialog(cx)
        })
    };
    let press = |cx: &mut TestAppContext, button: &'static str| {
        let mut vcx = VisualTestContext::from_window(window, cx);
        let at = center(&mut vcx, button);
        vcx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    };

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert!(dialog(cx), "the question is asked");
    press(cx, "close-cancel");
    assert!(!dialog(cx));
    assert_eq!((sessions(cx).len(), terminal_tabs(&model(cx), 0)), (3, 3), "and nothing happened");

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    press(cx, "close-pin");
    assert_eq!(pinned(cx), vec![3]);
    assert_eq!(sessions(cx), vec![3, 1, 2], "pinned, it heads the list");
    assert_eq!(order(&model(cx)), vec![1, 2], "and its tab is hidden");

    let tab = model(cx).tab_of(SessionId::new(0, 2)).unwrap();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.close_tab(tab, cx)));
    cx.run_until_parked();
    press(cx, "close-stop");
    assert_eq!(sessions(cx), vec![3, 1]);
    let last = daemon.0.calls.borrow().last().cloned();
    assert!(
        matches!(last, Some(Call::Kill { session: molf_proto::SessionId(2), incarnation: 1, if_idle: false })),
        "{last:?}"
    );
}

/// D115: a row dropped on the empty pinned section is pinned and its tab
/// moves to the front; the command on the active tab unpins it again.
#[gpui_kit::test]
fn a_row_dropped_into_the_pinned_section_is_pinned(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let third = center(&mut vcx, "session-3");
    let target = center(&mut vcx, "pinned-empty");
    drag(&mut vcx, third, target);
    assert_eq!(pinned(cx), vec![3]);
    assert_eq!(sessions(cx), vec![3, 1, 2]);
    // The head of the list is the top edge of its group: pinned, not split.
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));
    // The drag left the list's group active; the tabs are in the other.
    let strip = |ws: &molf_layout::Workspace| -> Vec<u64> {
        let group = ws.windows()[0].groups().find(|g| !g.only_list()).unwrap();
        group.tabs().iter().filter_map(|t| t.session()).map(|s| s.id).collect()
    };
    assert_eq!(strip(&model(cx)), vec![3, 1, 2]);

    let tab = model(cx).tab_of(SessionId::new(0, 3)).unwrap();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| drop(shell.apply(cx, |ws| ws.select(tab)))));
    cx.dispatch_action(window, molf_keymap::actions::sessions::TogglePin);
    cx.run_until_parked();
    assert!(pinned(cx).is_empty());
    assert_eq!(sessions(cx), vec![3, 1, 2], "unpinned, at the head of the others");
}

/// D115: both ways across the boundary by dragging — up onto the head of a
/// pinned section that already has rows, down onto a row and onto the head
/// of the others — and never a split of the layout on the way.
#[gpui_kit::test]
fn rows_dragged_across_the_boundary_pin_and_unpin(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    pin(cx, 1);
    let unsplit = |cx: &mut TestAppContext| {
        let ws = model(cx);
        assert_eq!(terminal_groups(&ws, 0), 1, "no split");
        assert!(ws.windows()[0].groups().any(|g| g.only_list()), "no tab in the list's group");
    };
    let mut vcx = VisualTestContext::from_window(window, cx);

    // Up onto the head of a section that has a row: pinned, last in it.
    let third = center(&mut vcx, "session-3");
    let head = center(&mut vcx, "head-pinned");
    drag(&mut vcx, third, head);
    assert_eq!((pinned(cx), sessions(cx)), (vec![1, 3], vec![1, 3, 2]));
    unsplit(cx);

    // Down onto the upper half of an unpinned row: unpinned, before it.
    let first = center(&mut vcx, "session-1");
    let row = vcx.debug_bounds("session-2").unwrap();
    drag(&mut vcx, first, point(row.center().x, row.top() + px(3.)));
    assert_eq!((pinned(cx), sessions(cx)), (vec![3], vec![3, 1, 2]));
    unsplit(cx);

    // Down onto the head of the others: unpinned, first among them.
    let third = center(&mut vcx, "session-3");
    let head = center(&mut vcx, "head-others");
    drag(&mut vcx, third, head);
    assert_eq!((pinned(cx), sessions(cx)), (vec![], vec![3, 1, 2]));
    unsplit(cx);
}

/// Keys typed into the name field are the field's: Delete removes a
/// character, it does not stop the session under the cursor.
#[gpui_kit::test]
fn delete_in_the_name_field_is_not_stop(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "f2");
    cx.simulate_keystrokes(window, "delete");
    assert_eq!(sessions(cx).len(), 2);
    cx.simulate_keystrokes(window, "escape");
    // Out of the field, Delete is Stop.
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "delete");
    assert_eq!(sessions(cx).len(), 1, "no agent there, so no question");
}

/// S2, S3: a row dragged above another moves there.
#[gpui_kit::test]
fn a_row_dragged_up_moves_in_the_list(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let third = center(&mut vcx, "session-3");
    let first = vcx.debug_bounds("session-1").unwrap();
    drag(&mut vcx, third, point(first.center().x, first.top() + px(3.)));
    assert_eq!(sessions(cx), vec![3, 1, 2]);
    // Moved in the list, and nowhere else: the list's group takes no tab.
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));

    // Let go below the rows, near the bottom edge of the list's group: still
    // the list's, not a split under it (D115).
    let list_group = ws.find_tab(ws.windows()[0].list_tab().unwrap()).unwrap().1;
    let mut vcx = VisualTestContext::from_window(window, cx);
    let second = center(&mut vcx, "session-2");
    let body = vcx.debug_bounds(leak(format!("body-{}", list_group.0))).unwrap();
    drag(&mut vcx, second, point(body.center().x, body.bottom() - px(10.)));
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));
    assert_eq!(sessions(cx), vec![3, 1, 2], "and nothing moved: no line stood anywhere");
}

/// S2: a row dropped on the right edge of a group splits with its session;
/// a hidden one is opened there.
#[gpui_kit::test]
fn a_row_dropped_on_an_edge_splits(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    pin(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    let ws = model(cx);
    let body = body_selector(&ws, 0);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    let body = vcx.debug_bounds(body).unwrap();
    drag(&mut vcx, row, point(body.right() - px(10.), body.center().y));
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 2);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), SessionId::new(0, 2));
}

/// Acceptance 2 of sessions.md, the last part: Reset name gives the automatic
/// name back. The menu dispatches the same command.
#[gpui_kit::test]
fn reset_name_gives_the_folder_back(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "f2");
    cx.simulate_input(window, "build");
    cx.simulate_keystrokes(window, "enter");
    let name = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).sessions()[0].1.name.clone());
    assert_eq!(name(cx), "build");
    VisualTestContext::from_window(window, cx)
        .update(|window, cx| window.dispatch_action(Box::new(molf_keymap::actions::sessions::ResetName), cx));
    cx.run_until_parked();
    assert_eq!(name(cx), "session 1");
}

/// Acceptance 10 of terminal.md: a bell in a tab that is not looked at puts
/// a dot on it until the tab is activated.
#[gpui_kit::test]
fn a_bell_marks_the_tab_until_it_is_looked_at(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let bell = |session: u64, cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).bell(SessionId::new(0, session)))
    };
    let ring = |session: u64, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let meta = molf_proto::SessionMeta {
                session: molf_proto::SessionId(session),
                incarnation: 1,
                bell: true,
                ..Default::default()
            };
            shell::shell(cx)
                .update(cx, |shell, cx| shell.on_update(super::table::HERE, molf_proto::Update::Meta(meta), cx));
        })
    };
    ring(1, cx);
    ring(2, cx);
    assert!(!bell(2, cx), "the tab being looked at only flashes");
    assert!(bell(1, cx), "the tab behind has a dot");
    cx.simulate_keystrokes(window, "alt-1");
    cx.run_until_parked();
    assert!(!bell(1, cx), "looked at, the dot goes");
}

/// T5: what a program copies (OSC 52) lands in the clipboard, unless
/// `clipboard_write` is off.
#[gpui_kit::test]
fn a_program_copies_to_the_clipboard(cx: &mut TestAppContext) {
    start(cx, 1);
    let copy = |text: &str, cx: &mut TestAppContext| {
        let update =
            molf_proto::Update::Clipboard { session: molf_proto::SessionId(1), primary: false, text: text.into() };
        cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(super::table::HERE, update, cx)));
    };
    copy("from opencode", cx);
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("from opencode"));

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.edit_settings(vec![molf_settings::Edit::set(&["terminal", "clipboard_write"], false)], cx)
        })
    });
    cx.run_until_parked();
    copy("refused", cx);
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("from opencode"));
}

/// Acceptance 4 of sessions.md: a session open in another window is shown
/// there — the click makes that window the active one, and moves nothing.
#[gpui_kit::test]
fn a_row_open_elsewhere_raises_that_window(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    let ws = model(cx);
    let (first, second) = (ws.windows()[0].id, ws.windows()[1].id);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.apply(cx, |ws| ws.set_active_window(first).unwrap())));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    vcx.simulate_click(row, Modifiers::default());
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.active_window(), second);
    assert_eq!(ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().0, second, "not moved");
}

/// D84: the session list is a tab — dragged by its tab to the right edge it
/// stands there, and a terminal dropped on its group joins it.
#[gpui_kit::test]
fn the_list_moves_like_a_tab_and_takes_terminals(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let list = ws.windows()[0].list_tab().expect("the first window shows its list");
    let list_tab = leak(format!("tab-{}", list.0));
    let body = body_selector(&ws, 0);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, list_tab);
    let body = vcx.debug_bounds(body).unwrap();
    drag(&mut vcx, from, point(body.right() - px(10.), body.center().y));
    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!("{:#?}", ws.windows()[0].root()) };
    let last = split.children.last().unwrap();
    assert!(matches!(&last.node, Node::Group(g) if g.tabs().iter().any(|t| t.is_list())), "the list went right");

    // A terminal onto the middle of the list's group: a tab beside the list.
    let (_, list_group) = ws.find_tab(list).unwrap();
    let tab = tab_selector(&ws, 2);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let target = vcx.debug_bounds(leak(format!("body-{}", list_group.0))).unwrap();
    drag(&mut vcx, from, target.center());
    let ws = model(cx);
    assert_eq!(ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().1, list_group);
}

/// P16, W22 in the archive: a session in another window is brought here from
/// the list, and a window of one terminal puts it back with its button.
#[gpui_kit::test]
fn a_session_is_brought_here_and_a_lone_window_goes_back(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    let ws = model(cx);
    let torn = ws.windows()[1].id;
    assert!(ws.reattach_target(torn).is_some(), "the torn window has somewhere to go back");

    // Its "Bring here" in the first window's list pulls the session back:
    // shown on hover, as in the archive.
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    vcx.simulate_mouse_move(row, None, Modifiers::default());
    let bring = center(&mut vcx, "bring-2");
    vcx.simulate_mouse_move(bring, None, Modifiers::default());
    vcx.simulate_click(bring, Modifiers::default());
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1, "the torn window lost its terminal and closed");
    assert_eq!(terminal_tabs(&ws, 0), 2);
}

/// A question asked in a dialog keeps the keyboard while the layout changes
/// behind it: here the Stop question about an agent, and another session
/// ending — with a tab and without one.
#[gpui_kit::test]
fn a_dialog_keeps_the_keyboard_while_the_layout_changes(cx: &mut TestAppContext) {
    let window = start(cx, 4);
    // Session 1 pinned, so that it stays the first row; before the agent
    // arrives, since the stand-in's answer to the pin knows of none.
    pin(cx, 1);
    change(cx, 1, |info| {
        info.agent = Some(molf_proto::AgentInfo {
            name: "claude".into(),
            state: molf_proto::AgentState::Working,
            what: None,
            seen: true,
        })
    });
    // Session 3 hidden: pinned, its tab closed, the session alive.
    pin(cx, 3);
    let close = leak(format!("close-{}", model(cx).tab_of(SessionId::new(0, 3)).unwrap().0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, close);
    vcx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    // Into the list, up to the first row, Stop: the agent makes it a question.
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    for _ in 0..3 {
        cx.simulate_keystrokes(window, "up");
    }
    cx.simulate_keystrokes(window, "delete");
    let focus = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).update(|window, cx| {
            use gpui_kit::component::WindowExt as _;
            (window.has_active_dialog(cx), window.focused(cx))
        })
    };
    let (open, asked) = focus(cx);
    assert!(open, "the question is asked");
    assert_eq!(sessions(cx).len(), 4, "and nothing is stopped yet");

    for gone in [3, 4] {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(super::table::HERE, Update::SessionRemoved { session: molf_proto::SessionId(gone) }, cx)
            })
        });
        cx.run_until_parked();
        assert_eq!(focus(cx), (true, asked.clone()), "session {gone} ended; the question still has the keyboard");
    }
    assert!(!terminal_focused(window, 2, cx));
}

/// Calls are answered in their place among the updates: a session that the
/// daemon removes right after spawning it keeps no tab.
#[gpui_kit::test]
fn a_session_stopped_before_its_spawn_is_answered_leaves_no_tab(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.spawn_at(super::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
            // Stopped before the window heard back: the daemon answers the
            // spawn, then says the session is gone, and the window takes
            // the two in that order.
            shell.request(
                super::table::HERE,
                Call::Kill { session: molf_proto::SessionId(2), incarnation: 1, if_idle: false },
                |_, _, _| {},
            );
        })
    });
    cx.run_until_parked();
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
    assert_eq!(sessions(cx), vec![1]);
}

/// The daemon's problems are a whole set each time: a later set replaces the
/// earlier one, an empty one clears it (ST8).
#[gpui_kit::test]
fn the_daemons_problems_are_replaced_whole(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    let problems = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).daemon_problems_of(super::table::HERE).to_vec())
    };
    let say = |cx: &mut TestAppContext, problems: Vec<molf_proto::DaemonProblem>| {
        cx.update(|cx| {
            shell::shell(cx)
                .update(cx, |shell, cx| shell.on_update(super::table::HERE, Update::Problems { problems }, cx))
        });
    };
    let not_written =
        molf_proto::DaemonProblem::RemoteListen { listen: "wlan0:7600".into(), detail: "port taken".into() };
    let set_aside = molf_proto::DaemonProblem::RemoteIdentity {
        path: molf_proto::WirePath::new("/state/remote/key.pem"),
        detail: "EOF".into(),
    };
    say(cx, vec![not_written.clone(), set_aside]);
    assert_eq!(problems(cx).len(), 2);
    say(cx, vec![not_written.clone()]);
    assert_eq!(problems(cx), vec![not_written]);
    say(cx, Vec::new());
    assert!(problems(cx).is_empty());
}

/// Sends the stand-in's line a lost connection and a new one, the second
/// answered at `RegisterGui` with `register`.
fn reconnect_answered(cx: &mut TestAppContext, daemon: &Daemon, register: CallResult) {
    *daemon.0.register.borrow_mut() = Some(register);
    let events = daemon.0.events.borrow().clone().expect("connected");
    let _ = events.unbounded_send(LinkEvent::Closed { intended: false });
    let _ = events.unbounded_send(LinkEvent::Connected(None, Box::new(daemon.machine())));
    cx.run_until_parked();
}

fn link_state(cx: &mut TestAppContext) -> shell::LinkState {
    cx.update(|cx| shell::shell(cx).read(cx).link_state().clone())
}

/// A registration that failed because the line went down is not a lost seat:
/// the window keeps reconnecting, and the next connection takes the seat.
#[gpui_kit::test]
fn a_line_lost_while_registering_is_reconnected(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    reconnect_answered(cx, &daemon, CallResult::Error(molf_proto::CallError::failed("connection closed")));
    assert_eq!(link_state(cx), shell::LinkState::Reconnecting);

    *daemon.0.register.borrow_mut() = None;
    cx.executor().advance_clock(super::link::RECONNECT_AFTER);
    cx.run_until_parked();
    assert_eq!(link_state(cx), shell::LinkState::Connected);
}

#[gpui_kit::test]
fn a_seat_held_by_another_window_process_is_said(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    let refused = molf_proto::CallError::refused(molf_proto::RefusedReason::GuiAlreadyRegistered);
    reconnect_answered(cx, &daemon, CallResult::Error(refused));
    assert_eq!(link_state(cx), shell::LinkState::SeatTaken);
}

/// Another `molf` hands its request over between this process taking the
/// seat and receiving the list (A4): the window is opened once the layout is
/// restored, and the daemon is told, which is what lets the other process
/// leave. Found by the live layer, where `two_at_once` hung one run in five.
#[gpui_kit::test]
fn a_window_asked_for_before_the_list_is_opened_after_it(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.before_list.borrow_mut() = vec![
        Update::OpenWindow { request_id: "raise".into(), cwd: None },
        Update::OpenWindow { request_id: "open".into(), cwd: Some(molf_proto::WirePath::new("/elsewhere")) },
    ];
    launch(cx, daemon.clone());

    let confirmed: Vec<String> = daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::WindowOpened { request_id } => Some(request_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(confirmed, ["raise", "open"]);
    let layout = model(cx);
    assert_eq!(layout.windows().len(), 2, "the restored window and the one asked for");
    let opened = layout.windows()[1].tabs().find_map(|t| t.session()).expect("a terminal in the new window");
    let info = cx.update(|cx| shell::shell(cx).read(cx).session(opened).cloned());
    assert_eq!(info.expect("listed").cwd.as_path(), std::path::Path::new("/elsewhere"));
}

/// A program that exits before the daemon lists it is answered `Spawned`
/// and never announced: the window shows no row and no tab for it.
#[gpui_kit::test]
fn a_program_that_ended_before_it_was_listed_gets_no_tab(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    daemon.0.exit_at_once.set(true);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.spawn_at(super::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(sessions(cx), vec![1]);
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
}

/// Tells the shell, as the daemon would, that session `id`'s agent is now in
/// `state` and nobody has looked since. The stand-in learns it too, so its
/// answer to `MarkSeen` carries the agent on.
fn agent_changed(cx: &mut TestAppContext, daemon: &Daemon, id: u64, state: molf_proto::AgentState) {
    let info = {
        let mut sessions = daemon.0.sessions.borrow_mut();
        let info = sessions.iter_mut().find(|s| s.id.0 == id).expect("a made-up session");
        info.agent = Some(molf_proto::AgentInfo { name: "claude".into(), state, what: None, seen: false });
        info.clone()
    };
    cx.update(|cx| {
        shell::shell(cx)
            .update(cx, |shell, cx| shell.on_update(super::table::HERE, Update::SessionChanged { session: info }, cx))
    });
    cx.run_until_parked();
}

/// Starts two terminals against `daemon`, with the window focused and system
/// notifications shown. The test platform shows nothing without an identity
/// (the real ones need none: Linux names the executable), and focuses no
/// window until something does, as the desktop does the real one.
fn start_focused(cx: &mut TestAppContext, daemon: &Daemon) -> AnyWindowHandle {
    let window = start_with(cx, 2, daemon.clone());
    cx.update(|cx| cx.set_app_identity("molf", "molf"));
    VisualTestContext::from_window(window, cx).update(|window, _| window.activate_window());
    cx.run_until_parked();
    window
}

/// S11: one system notification per transition into "waiting" and into
/// "finished" of a session out of sight, naming it; none for "working",
/// none for a hook that repeats the state, none for the session in front of
/// the focused window.
#[gpui_kit::test]
fn an_agent_out_of_sight_notifies_once_per_transition(cx: &mut TestAppContext) {
    use molf_proto::AgentState;
    let daemon = Daemon::default();
    start_focused(cx, &daemon);
    let titles = |cx: &mut TestAppContext| -> Vec<String> {
        cx.shown_system_notifications().into_iter().map(|n| n.title.to_string()).collect()
    };

    agent_changed(cx, &daemon, 1, AgentState::Working);
    assert!(titles(cx).is_empty(), "working is nothing to tell: {:?}", titles(cx));
    agent_changed(cx, &daemon, 1, AgentState::Waiting);
    assert_eq!(titles(cx).len(), 1);
    assert!(titles(cx)[0].contains("session 1"), "names the session: {:?}", titles(cx));
    agent_changed(cx, &daemon, 1, AgentState::Waiting);
    assert_eq!(titles(cx).len(), 1, "a repeated hook is not a new request");
    agent_changed(cx, &daemon, 1, AgentState::Done);
    assert_eq!(titles(cx).len(), 2);
    assert!(titles(cx)[1].contains("session 1"), "{:?}", titles(cx));
    // The name is the title as it is, and the body says what happened
    // and where, one line each.
    let bodies: Vec<String> = cx.shown_system_notifications().into_iter().map(|n| n.body.to_string()).collect();
    assert_eq!(bodies[0].lines().next(), Some("Waiting for you"), "{bodies:?}");
    assert_eq!(bodies[1].lines().next(), Some("Finished its turn"), "{bodies:?}");
    assert_eq!(bodies[1].lines().count(), 2, "and the folder: {bodies:?}");

    // Session 2 is the tab in front of the only, focused window.
    agent_changed(cx, &daemon, 2, AgentState::Waiting);
    assert_eq!(titles(cx).len(), 2, "the person is looking at it: {:?}", titles(cx));
}

/// S10: a finished turn out of sight is seen when its tab comes to the front
/// of the focused window — said to the daemon once, not on every return.
#[gpui_kit::test]
fn returning_to_an_agents_tab_marks_it_seen_once(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_focused(cx, &daemon);
    let marked =
        |daemon: &Daemon| daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::MarkSeen { .. })).count();

    agent_changed(cx, &daemon, 1, molf_proto::AgentState::Done);
    assert_eq!(marked(&daemon), 0, "out of sight, nobody has looked");
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.simulate_keystrokes("alt-1");
    cx.run_until_parked();
    assert_eq!(marked(&daemon), 1);
    let seen = cx.update(|_, cx| shell::shell(cx).read(cx).session(SessionId::new(0, 1)).and_then(|s| s.agent.clone()));
    assert!(seen.is_some_and(|agent| agent.seen), "the daemon's answer is taken in");

    cx.simulate_keystrokes("alt-2");
    cx.simulate_keystrokes("alt-1");
    cx.run_until_parked();
    assert_eq!(marked(&daemon), 1, "seen once is seen");
}

/// V1–V2: the key opens the microphone for the terminal it is pressed in,
/// and there is one recording for the whole window process: cancelled from
/// another terminal, it is gone. Stopping is not tested here — it sends the
/// recording to the service from a thread of its own, which the test
/// scheduler cannot follow (TS2); the live layer does that end to end.
#[gpui_kit::test]
fn dictation_is_for_the_terminal_it_started_in_and_cancelled_from_anywhere(cx: &mut TestAppContext) {
    launch(cx, Daemon::default());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
            let window = shell.model().windows()[0].id;
            shell.spawn_at(super::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    let dictation = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).dictation().map(|d| (d.phase, d.target.session)))
    };

    cx.simulate_keystrokes(window, "alt-1");
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert_eq!(dictation(cx), Some((super::voice::Phase::Recording, SessionId::new(0, 1))));

    cx.simulate_keystrokes(window, "alt-2");
    cx.run_until_parked();
    assert_eq!(dictation(cx).map(|d| d.1), Some(SessionId::new(0, 1)), "the target does not follow the focus");
    window
        .update(cx, |_, window, cx| window.dispatch_action(Box::new(molf_keymap::actions::voice::Cancel), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(dictation(cx), None);
}

/// V8: with voice off in the daemon the key does nothing at all; the
/// daemon turning it on, the same key records.
#[gpui_kit::test]
fn dictation_does_not_start_while_the_daemon_has_voice_off(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.voice_off.set(true);
    launch(cx, daemon);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
            let window = shell.model().windows()[0].id;
            shell.spawn_at(super::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    let recording = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).dictation().is_some());

    cx.simulate_keystrokes(window, "alt-1");
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert!(!recording(cx), "no recording while voice is off");

    cx.update(|cx| {
        shell::shell(cx)
            .update(cx, |shell, cx| shell.on_update(super::table::HERE, Update::Voice { enabled: true }, cx))
    });
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert!(recording(cx), "the same key records once the daemon says voice is on");
    // Ended here, not by the teardown: a recorder thread outliving the
    // test wakes the scheduler from the wrong thread.
    window
        .update(cx, |_, window, cx| window.dispatch_action(Box::new(molf_keymap::actions::voice::Cancel), cx))
        .unwrap();
    cx.run_until_parked();
    assert!(!recording(cx));
}

/// V5: the pill sits in the terminal the text will go to, and a window that
/// does not show that terminal says so in its top bar instead. Escape
/// discards while the microphone is open, and so does the pill's cross.
#[gpui_kit::test]
fn the_pill_is_in_the_target_and_escape_or_the_cross_discards(cx: &mut TestAppContext) {
    launch(cx, Daemon::default());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
            let window = shell.model().windows()[0].id;
            shell.spawn_at(super::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    let recording = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).dictation().is_some());
    let mut vcx = VisualTestContext::from_window(window, cx);
    let shown = |vcx: &mut VisualTestContext, selector: &'static str| {
        vcx.run_until_parked();
        vcx.debug_bounds(selector).is_some()
    };

    vcx.simulate_keystrokes("alt-1 ctrl-q");
    assert!(shown(&mut vcx, "Stop and paste here"), "the pill is in the target");
    assert!(!shown(&mut vcx, "Stop recording and put the text into the terminal"), "and nowhere else");

    vcx.simulate_keystrokes("alt-2");
    assert!(!shown(&mut vcx, "Stop and paste here"));
    assert!(shown(&mut vcx, "Stop recording and put the text into the terminal"), "the top bar says it instead");

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!recording(cx), "escape discards from any terminal");

    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_keystrokes("alt-1 ctrl-q");
    let cross = center(&mut vcx, "Discard the recording");
    vcx.simulate_click(cross, Modifiers::default());
    vcx.run_until_parked();
    assert!(!recording(cx), "the cross discards");
}

// ── Pairing a phone (MB4) ─────────────────────────────────────────────────

fn pairing_opened() -> CallResult {
    CallResult::PairingOpened {
        id: 7,
        link: format!(
            "molf://pair?addr=192.168.1.20:7337&fp={}&secret={}&name=laptop",
            "ab".repeat(32),
            "cd".repeat(16)
        ),
        addrs: vec!["192.168.1.20:7337".into()],
        fingerprint: "ab".repeat(32),
        name: "laptop".into(),
        expires_in_secs: 300,
    }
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

/// `PairPhone` opens the settings window at Devices with the dialog
/// over it; the dialog asks for a code as it opens, shows it, and says
/// "paired" when the daemon closes the window.
#[gpui_kit::test]
fn the_pairing_dialog_shows_the_code_and_hears_the_daemon(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() = Some(pairing_opened());
    let window = start_with(cx, 1, daemon.clone());

    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(dialog_open(cx, settings));
    assert!(has(cx, settings, "pair-qr"), "no code");
    assert!(!has(cx, settings, "pair-addr"), "the addresses wait behind the question");
    // The dialog slides in on the clock of the real world; clicked before
    // it has settled, the click lands where it was a frame ago.
    std::thread::sleep(std::time::Duration::from_millis(400));
    VisualTestContext::from_window(settings, cx).update(|window, _| window.refresh());
    press(cx, settings, "pair-help");
    assert!(has(cx, settings, "pair-addr"), "no address");
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::OpenPairing)));

    let events = daemon.0.events.borrow().clone().unwrap();
    let _ = events.unbounded_send(LinkEvent::Update(Update::PairingClosed {
        id: 7,
        reason: molf_proto::PairingClosedReason::Paired,
    }));
    cx.run_until_parked();
    assert!(has(cx, settings, "pair-paired"), "the dialog did not hear the daemon");
    press(cx, settings, "pair-done");
    assert!(!dialog_open(cx, settings));
}

/// A wrong secret brings a new code at once, with a word on why.
#[gpui_kit::test]
fn a_failed_pairing_brings_a_new_code(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() = Some(pairing_opened());
    let window = start_with(cx, 1, daemon.clone());
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    let before = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    let events = daemon.0.events.borrow().clone().unwrap();
    let _ = events.unbounded_send(LinkEvent::Update(Update::PairingClosed {
        id: 7,
        reason: molf_proto::PairingClosedReason::Failed,
    }));
    cx.run_until_parked();
    let after = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    assert_eq!(after, before + 1, "no new code asked for");
    assert!(has(cx, settings, "pair-failed"));
    assert!(has(cx, settings, "pair-qr"), "no new code");
}

/// The daemon closes a replaced code with `Expired` right before it
/// answers with the new one; the dialog keeps the code on screen unless the
/// closing names it.
#[gpui_kit::test]
fn the_pairing_dialog_ignores_the_closing_of_another_code(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() = Some(pairing_opened());
    let window = start_with(cx, 1, daemon.clone());
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(has(cx, settings, "pair-qr"));
    let before = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    let events = daemon.0.events.borrow().clone().unwrap();
    let _ = events.unbounded_send(LinkEvent::Update(Update::PairingClosed {
        id: 6,
        reason: molf_proto::PairingClosedReason::Expired,
    }));
    cx.run_until_parked();
    assert!(has(cx, settings, "pair-qr"), "the code on screen was taken for the replaced one");
    let after = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    assert_eq!(after, before, "a code nobody shows was replaced");
}

/// With the network off the dialog says so instead of a code.
#[gpui_kit::test]
fn the_pairing_dialog_says_when_the_network_is_off(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() =
        Some(CallResult::Error(molf_proto::CallError::refused(molf_proto::RefusedReason::RemoteDisabled)));
    let window = start_with(cx, 1, daemon);
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(has(cx, settings, "pair-refused"));
    assert!(!has(cx, settings, "pair-qr"));
}

/// `PairedDevices` is the Devices page, which names each phone.
#[gpui_kit::test]
fn the_paired_phones_are_on_the_remote_page(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.devices.borrow_mut().push(molf_proto::DeviceInfo {
        fingerprint: "ef".repeat(32),
        name: "Pixel 8".into(),
        paired_at: 1_790_380_800,
        last_seen: None,
        connected: false,
    });
    let window = start_with(cx, 1, daemon.clone());
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairedDevices);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(has(cx, settings, "device-name"));
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::ListDevices)));
}

// ── The settings window (C13) ─────────────────────────────────────────────

/// `ctrl-,` opens it once: a second press brings the same window back, and
/// its own button closes it.
#[gpui_kit::test]
fn the_settings_window_is_one_window(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-,");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    cx.simulate_keystrokes(window, "ctrl-,");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2, "a second settings window");
    let settings = settings_window(cx);
    let mut vcx = VisualTestContext::from_window(settings, cx);
    let title = vcx.debug_bounds("settings-page-title");
    assert!(title.is_some());
    cx.update(|cx| {
        let _ = settings.update(cx, |_, window, cx| super::settings::close_for_tests(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings_window()).is_none());
}

/// The gear in the top bar is the way in for someone who knows no key.
#[gpui_kit::test]
fn the_gear_opens_the_settings_window(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    press(cx, window, "open-settings");
    assert_eq!(cx.windows().len(), 2);
    let settings = settings_window(cx);
    assert!(has(cx, settings, "settings-page-title"));
}

/// A switch of the window's own is a key of `settings.json`, written
/// through the file — and the terminal hears of it.
#[gpui_kit::test]
fn a_switch_writes_settings_json(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-terminal");
    press(cx, settings, "copy-on-select");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"copy_on_select\": true"), "{text}");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.copy_on_select));
    // The segmented choice of the cursor, the same way.
    press(cx, settings, "cursor-shape-1");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"cursor\": \"bar\""), "{text}");
}

/// A setting of the daemon's is an edit sent to the daemon, which writes
/// the file; what the page shows is what the daemon says back.
#[gpui_kit::test]
fn a_daemon_setting_is_an_edit_for_the_daemon(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-background");
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::SubscribeDaemonSettings)));
    press(cx, settings, "tray");
    let edit = daemon.0.calls.borrow().iter().find_map(|c| match c {
        Call::EditDaemonSettings { edits } => Some(edits.clone()),
        _ => None,
    });
    let edit = edit.expect("no edit sent");
    assert_eq!(edit[0].path, ["tray"]);
    assert_eq!(edit[0].value, Some(serde_json::json!(false)));
    assert!(cx.update(|cx| !shell::shell(cx).read(cx).daemon_settings_of(super::table::HERE).unwrap().settings.tray));
}

/// The pencil records the next keys; a key nobody has is saved at once,
/// the reset gives the shipped one back — both through `keymap.json`.
#[gpui_kit::test]
fn a_command_gets_new_keys_and_its_old_ones_back(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-keyboard");
    // The first row is "New terminal".
    press(cx, settings, "keys-change-0");
    cx.simulate_keystrokes(settings, "ctrl-alt-t");
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().keymap_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"ctrl-alt-t\": \"workspace::NewTerminal\""), "{text}");
    assert!(text.contains("\"ctrl-shift-t\": null"), "{text}");
    let keys = cx.update(|cx| {
        let loaded = shell::shell(cx).read(cx).keymap().loaded().clone();
        super::settings::keys_for_tests(&loaded, "workspace::NewTerminal")
    });
    assert_eq!(keys, ["ctrl-alt-t"]);

    press(cx, settings, "keys-reset-0");
    let keys = cx.update(|cx| {
        let loaded = shell::shell(cx).read(cx).keymap().loaded().clone();
        super::settings::keys_for_tests(&loaded, "workspace::NewTerminal")
    });
    assert_eq!(keys, ["ctrl-shift-t"]);
}

/// A key another command has is not taken without a question.
#[gpui_kit::test]
fn a_taken_key_asks_first(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-keyboard");
    press(cx, settings, "keys-change-0");
    cx.simulate_keystrokes(settings, "ctrl-shift-d");
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().keymap_file());
    assert!(!path.exists(), "saved without asking");
    assert!(has(cx, settings, "keys-recording"));
    press(cx, settings, "keys-save-anyway");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"ctrl-shift-d\": \"workspace::NewTerminal\""), "{text}");
}

/// What the window knows of the daemon's machine comes from the daemon's
/// hello, not from its own machine (plan/remote.md, step 4): a folder that
/// does not exist here is still where a new terminal opens, `~` is the
/// daemon's home, and `daemon.json` is the daemon's path.
#[gpui_kit::test]
fn the_daemons_machine_is_what_its_hello_says(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.machine.borrow_mut() = Some(molf_proto::Machine {
        host: "devbox-that-is-not-this-machine".into(),
        name: String::new(),
        os: molf_proto::Os::Macos,
        home: Some(molf_proto::WirePath::from("/srv/nobody-here")),
        daemon_file: molf_proto::WirePath::from("/srv/nobody-here/.config/molf/daemon.json"),
        shells: vec!["/bin/zsh".into(), "/bin/fish".into()],
        login_shell: "/bin/fish".into(),
    });
    launch(cx, daemon.clone());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.spawn_at(super::table::HERE, PathBuf::from("/srv/nobody-here/project"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        let window = shell.model().windows()[0].id;
        assert_eq!(shell.home_of(super::table::HERE), Some(std::path::Path::new("/srv/nobody-here")));
        // Not on this disk, and not second-guessed: the daemon checks it.
        assert_eq!(shell.cwd_for(window), PathBuf::from("/srv/nobody-here/project"));
        assert_eq!(
            shell.machine_of(super::table::HERE).daemon_file.as_path(),
            std::path::Path::new("/srv/nobody-here/.config/molf/daemon.json")
        );
        assert_eq!(shell.machine_of(super::table::HERE).os, molf_proto::Os::Macos);
    });
}

/// Two computers in one window (plan/remote.md, step 5): each daemon numbers
/// its sessions from one, and the window keeps them apart by computer — in
/// the list, in the layout, in the views. A new terminal goes to the
/// computer of the tab in front; a computer taken out of `computers` takes
/// its tabs with it and leaves this machine's alone.
#[gpui_kit::test]
fn two_computers_share_one_window(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    let window = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            assert_eq!(shell.computers(), vec![0, 1]);
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let (here, there) = (SessionId::new(0, 1), SessionId::new(1, 1));
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        assert!(shell.session(here).is_some() && shell.session(there).is_some(), "one number, two sessions");
        assert!(shell.view(here).is_some() && shell.view(there).is_some());
        assert_eq!(shell.model().selected_session(window), Some(there));
        assert_eq!(shell.computer_for(window), 1, "the tab in front is devbox's");
    });
    assert!(devbox.0.calls.borrow().iter().all(|call| !matches!(call, Call::RegisterGui)), "no seat afar (D206)");

    // The tab in front is devbox's: a new terminal goes there.
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let (computer, cwd) = (shell.computer_for(window), shell.cwd_for(window));
            shell.spawn_at(computer, cwd, Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).session(SessionId::new(1, 2)).is_some()));

    // Out of the settings: devbox's tabs go, this machine's stay.
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_computer(1, cx)));
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.sessions(), vec![here]);
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).computers()), vec![0]);
}

/// A daemon over there stopping on purpose closes nothing here, unlike this
/// machine's (D105): its section says so.
#[gpui_kit::test]
fn another_computers_daemon_stopping_closes_no_window(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    let events = devbox.0.events.borrow().clone().expect("connected");
    let _ = events.unbounded_send(LinkEvent::Update(Update::ShuttingDown));
    let _ = events.unbounded_send(LinkEvent::Closed { intended: true });
    cx.run_until_parked();
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        assert!(!shell.quitting());
        assert_eq!(shell.link_state_of(1), &shell::LinkState::Stopped);
        assert_eq!(shell.link_state(), &shell::LinkState::Connected);
    });
}

/// Several computers, one list (D211): another computer's rows among this
/// one's, in the person's order (D210) — a row of one goes between two of
/// the other's and stays there, a drop onto the Pinned head pins it at its
/// own computer. While all is well, nothing else of the computers shows.
#[gpui_kit::test]
fn the_list_is_one_for_every_computer(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"] }"#));
    let window = cx.windows()[0];
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(id), cx);
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(id), cx);
        })
    });
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    for selector in ["head-pinned", "head-others", "session-1", "session-1-1", "session-1-2"] {
        center(&mut vcx, selector);
    }
    assert!(vcx.debug_bounds("list-foot").is_none(), "all is well: no foot");
    let order = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).sessions().iter().map(|(k, _)| (k.computer, k.id)).collect::<Vec<_>>())
    };
    assert_eq!(order(cx), vec![(0, 1), (1, 1), (1, 2)]);

    // devbox's second row onto this machine's: after it, and it stays.
    let row = center(&mut vcx, "session-1-2");
    let here = center(&mut vcx, "session-1");
    drag(&mut vcx, row, here);
    assert_eq!(order(cx), vec![(0, 1), (1, 2), (1, 1)]);
    let saved = cx.update(|cx| shell::shell(cx).read(cx).dirs().windows_state_file());
    cx.update(|cx| shell::shell(cx).read(cx).flush_for_tests());
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains("\"order\""), "{text}");

    // Onto the Pinned head: pinned at devbox, first in the list.
    let row = center(&mut vcx, "session-1-1");
    let head = center(&mut vcx, "head-pinned");
    drag(&mut vcx, row, head);
    assert_eq!(order(cx), vec![(1, 1), (0, 1), (1, 2)]);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).session(SessionId::new(1, 1)).unwrap().pinned));
    let devbox = Others::get(cx, "devbox");
    assert!(devbox.0.calls.borrow().iter().any(|call| matches!(call, Call::SetPinned { pinned: true, .. })));
}

/// D211: what keeps a computer from being served is a line at the foot of
/// the list, and only while it does; a click says what and offers what to do.
#[gpui_kit::test]
fn a_computer_in_trouble_is_a_line_at_the_foot(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"] }"#));
    let window = cx.windows()[0];
    let devbox = Others::get(cx, "devbox");
    let events = devbox.0.events.borrow().clone().expect("connected");
    let _ = events.unbounded_send(LinkEvent::Closed { intended: true });
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    let line = center(&mut vcx, "computer-line-1");
    vcx.simulate_click(line, Modifiers::default());
    vcx.run_until_parked();
    let start = center(&mut vcx, "computer-start-1");
    vcx.simulate_click(start, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()), shell::LinkState::Connected);
    let mut vcx = VisualTestContext::from_window(window, cx);
    assert!(vcx.debug_bounds("list-foot").is_none(), "back: the line is gone");
}

/// D203: whose daemon recognises — the one `voice.host` names; without a
/// name, the session's own computer when its daemon has voice on, else the
/// first that has.
#[gpui_kit::test]
fn dictation_goes_to_the_computer_that_can_hear_it(cx: &mut TestAppContext) {
    let here = Daemon::default();
    here.0.voice_off.set(true);
    launch_with_settings(cx, here, Some(r#"{ "computers": ["devbox"] }"#));
    let host = |cx: &mut TestAppContext, near| cx.update(|cx| shell::shell(cx).read(cx).voice_host(near));
    assert_eq!(host(cx, Some(0)), Some(1), "this machine has voice off: devbox hears it");
    assert_eq!(host(cx, None), Some(1));

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(0, Update::Voice { enabled: true }, cx)));
    assert_eq!(host(cx, Some(0)), Some(0), "the session's own computer first");
    assert_eq!(host(cx, Some(1)), Some(1));

    // Named in the settings: that one, whatever session is dictated into.
    let edit = molf_settings::Edit::set(&["voice", "host"], "devbox");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![edit], cx)));
    cx.run_until_parked();
    assert_eq!(host(cx, Some(0)), Some(1));
}

/// What a question's askpass end reads back: the answer, `None` for no.
fn read_answer(askpass: &std::os::unix::net::UnixStream) -> Option<String> {
    use std::io::BufRead as _;
    let mut line = String::new();
    std::io::BufReader::new(askpass).read_line(&mut line).unwrap();
    serde_json::from_str::<crate::askpass::Reply>(line.trim()).expect("an answer").answer
}

/// A question from `computer`'s `ssh`, as the askpass socket brings it.
fn ask(cx: &mut TestAppContext, id: u64, computer: &str) -> std::os::unix::net::UnixStream {
    let (pending, askpass) = super::ask::Pending::for_tests(id, computer, "Enter passphrase for key '/k/id_ed25519': ");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_ask(pending, cx)));
    cx.run_until_parked();
    askpass
}

/// The try at `name` ends as `event` says.
fn end_try(cx: &mut TestAppContext, name: &str, event: LinkEvent) {
    let events = Others::get(cx, name).0.events.borrow().clone().expect("a try");
    let _ = events.unbounded_send(event);
    cx.run_until_parked();
}

/// D213: `ssh`'s question is a sheet in the window in front; the answer
/// goes back to `askpass`, and the line's wait stands still meanwhile.
#[gpui_kit::test]
fn an_ssh_question_is_a_sheet_in_the_window(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["slow-devbox"] }"#));
    let window = cx.windows()[0];
    let askpass = ask(cx, 1, "slow-devbox");
    assert!(Others::get(cx, "slow-devbox").0.asking.get(), "the wait is paused");
    let mut vcx = VisualTestContext::from_window(window, cx);
    assert!(vcx.debug_bounds("ask-sheet").is_some(), "the sheet is up");
    vcx.simulate_input("open-sesame");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(read_answer(&askpass).as_deref(), Some("open-sesame"));
    assert!(vcx.debug_bounds("ask-sheet").is_none(), "answered: gone");
    assert!(!Others::get(cx, "slow-devbox").0.asking.get(), "and the wait runs again");
}

/// D213: a no is the person's, not the network's: the failure that
/// follows is "Couldn't sign in", tried no more. The next try forgets it.
#[gpui_kit::test]
fn a_no_to_ssh_is_a_refused_sign_in(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["slow-devbox"] }"#));
    let window = cx.windows()[0];
    let askpass = ask(cx, 1, "slow-devbox");
    press(cx, window, "ask-cancel");
    assert_eq!(read_answer(&askpass), None);
    end_try(
        cx,
        "slow-devbox",
        LinkEvent::Failed(super::link::Failure::Said("Connection closed by 10.0.0.2 port 22".into())),
    );
    assert!(matches!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        shell::LinkState::SignInFailed(_)
    ));

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_computer(1, false, cx)));
    end_try(
        cx,
        "slow-devbox",
        LinkEvent::Failed(super::link::Failure::Said("Connection closed by 10.0.0.2 port 22".into())),
    );
    assert_eq!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        shell::LinkState::Reconnecting,
        "no question this time: out of reach, tried again"
    );
}

/// D213: a question lives as long as its try. The try failing, a new try
/// and the computer taken out each close the sheet, and its askpass hears
/// no; a question for a try that is over is not shown at all.
#[gpui_kit::test]
fn a_question_goes_with_its_try(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["slow-devbox"] }"#));
    let window = cx.windows()[0];

    let askpass = ask(cx, 1, "slow-devbox");
    end_try(cx, "slow-devbox", LinkEvent::Failed(super::link::Failure::NoAnswer));
    assert_eq!(read_answer(&askpass), None);
    assert!(!has(cx, window, "ask-sheet"), "the try failed: gone");
    assert!(!Others::get(cx, "slow-devbox").0.asking.get());

    let late = ask(cx, 2, "slow-devbox");
    assert!(has(cx, window, "ask-sheet"), "tried again after the failure: asked");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_computer(1, false, cx)));
    assert_eq!(read_answer(&late), None);
    assert!(!has(cx, window, "ask-sheet"), "a new try: gone");

    end_try(
        cx,
        "slow-devbox",
        LinkEvent::Refused(super::link::Refusal::OtherBuild { daemon: "x".into(), this: "y".into(), sessions: None }),
    );
    let over = ask(cx, 3, "slow-devbox");
    assert_eq!(read_answer(&over), None, "nobody is trying: no at once");
    assert!(!has(cx, window, "ask-sheet"));
    let stranger = ask(cx, 4, "nobody");
    assert_eq!(read_answer(&stranger), None);

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_computer(1, false, cx)));
    let removed = ask(cx, 5, "slow-devbox");
    assert!(has(cx, window, "ask-sheet"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_computer(1, cx)));
    cx.run_until_parked();
    assert_eq!(read_answer(&removed), None);
    assert!(!has(cx, window, "ask-sheet"), "taken out: gone");
}

/// D214: which computer recognises is the app's setting, on Microphone,
/// and says in words what that means now; a daemon's Dictation page only
/// points there.
#[gpui_kit::test]
fn runs_on_is_on_the_apps_microphone_page(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"], "voice": { "host": "devbox" } }"#));
    // Microphone itself lists the real devices on a thread of its own,
    // which layer 2 cannot have: its row is seen in layer 3.
    cx.update(|cx| super::settings::open_on(Some(super::settings::Section::Dictation), None, cx));
    cx.run_until_parked();
    let settings = *cx.windows().last().unwrap();
    let mut vcx = VisualTestContext::from_window(settings, cx);
    assert!(vcx.debug_bounds("runs-on").is_none(), "not among the daemon's");
    assert!(vcx.debug_bounds("go-runs-on").is_some(), "a pointer to it");
    // Named there, and devbox hears: the dictation goes to it.
    let host = cx.update(|cx| shell::shell(cx).read(cx).voice_host(Some(0)));
    assert_eq!(host, Some(1));
}

/// DM13: a new daemon has none of the sessions the saved layout shows. The
/// window comes back where it was, with a fresh shell instead of nothing.
#[gpui_kit::test]
fn a_saved_layout_whose_sessions_are_all_gone_gets_a_fresh_shell(cx: &mut TestAppContext) {
    let mut layout = molf_layout::Workspace::new();
    let window = layout.windows()[0].id;
    layout.open(SessionId::new(0, 41), Place::Window(window)).unwrap();
    let bounds = molf_layout::Bounds { x: 10.0, y: 20.0, width: 900.0, height: 600.0 };
    layout.set_bounds(window, bounds).unwrap();
    let windows = serde_json::json!({ "version": 1, "layout": layout }).to_string();
    let daemon = Daemon::default();
    launch_with_files(cx, daemon.clone(), None, Some(&windows));

    let layout = model(cx);
    assert_eq!(layout.windows().len(), 1);
    assert_eq!(layout.windows()[0].bounds, Some(bounds), "where it was");
    assert_eq!(layout.sessions().len(), 1, "one terminal");
    assert_ne!(layout.sessions()[0], SessionId::new(0, 41), "a new session, not the one written down");
    assert!(daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::Spawn(_))));
}

/// DM13: a window that outlives its daemon finds none of its sessions at the
/// new one, and gets a fresh shell rather than stand empty.
#[gpui_kit::test]
fn a_new_daemon_with_none_of_the_sessions_gives_the_window_a_shell(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 2, daemon.clone());
    let old = model(cx).sessions();
    assert_eq!(old.len(), 2);
    daemon.0.sessions.borrow_mut().clear();
    let events = daemon.0.events.borrow().clone().expect("connected");
    let _ = events.unbounded_send(LinkEvent::Closed { intended: false });
    let _ = events.unbounded_send(LinkEvent::Connected(None, Box::new(daemon.machine())));
    cx.run_until_parked();

    let now = model(cx).sessions();
    assert_eq!(now.len(), 1, "one terminal");
    assert!(!old.contains(&now[0]), "a new session");
}

/// D217: input refused because the program ended is said once per run of
/// the session, by its name and its computer's; anything else refused
/// without words of its own names the computer.
#[gpui_kit::test]
fn an_ended_session_is_said_once_by_name(cx: &mut TestAppContext) {
    start(cx, 1);
    let ended = |input_id| Update::InputRejected {
        input_id,
        session: molf_proto::SessionId(1),
        incarnation: 1,
        error: molf_proto::CallError::refused(molf_proto::RefusedReason::Ended),
    };
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(super::table::HERE, ended(1), cx);
            shell.on_update(super::table::HERE, ended(2), cx);
        })
    });
    cx.run_until_parked();
    // Fluent may wrap a slot in isolation marks; the words are what count.
    let said: Vec<String> = cx
        .update(|cx| shell::shell(cx).read(cx).said.clone())
        .into_iter()
        .map(|s| s.replace(['\u{2068}', '\u{2069}'], ""))
        .collect();
    let ended: Vec<&String> = said.iter().filter(|s| s.contains("ended")).collect();
    assert_eq!(ended, vec!["“session 1” has ended / What you typed did not reach it."], "said: {said:?}");
}

/// D218: a computer is shown by the name its daemon gives itself, which
/// follows a rename; what the window's files know it by does not change.
#[gpui_kit::test]
fn a_computer_is_shown_by_its_own_name(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"] }"#));
    let names = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = shell::shell(cx).read(cx);
            (shell.computer_name(1), shell.computer_key(1))
        })
    };
    // The stand-in's hello names the machine the test runs on.
    assert_eq!(names(cx), (molf_platform::host::name().to_string(), "devbox".to_string()));
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.on_update(1, Update::Named { name: "studio".into() }, cx))
    });
    assert_eq!(names(cx), ("studio".to_string(), "devbox".to_string()));
}

/// D219: each computer is an item of the settings window's sidebar; its page
/// renames it in its own daemon.json and takes it out of `computers`, after
/// a question, leaving this machine alone.
#[gpui_kit::test]
fn a_computer_is_renamed_and_removed_from_its_page(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    let window = cx.windows()[0];
    let settings = open_settings(cx, window, "nav-computer-1");
    assert!(has(cx, settings, "computer-standing"));
    assert!(has(cx, settings, "nav-sessions"), "the chosen computer opens into its pages");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings_computer()) == 1);

    press(cx, settings, "computer-name");
    let mut vcx = VisualTestContext::from_window(settings, cx);
    vcx.simulate_keystrokes("ctrl-a");
    vcx.simulate_input("studio");
    vcx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let json = devbox.0.daemon_json.borrow().clone().expect("devbox was asked for its daemon.json");
    assert_eq!(json["name"], serde_json::json!("studio"));

    press(cx, settings, "computer-remove");
    std::thread::sleep(std::time::Duration::from_millis(400));
    VisualTestContext::from_window(settings, cx).update(|window, _| window.refresh());
    press(cx, settings, "computer-remove-confirm");
    cx.run_until_parked();
    let computers = cx.update(|cx| shell::shell(cx).read(cx).settings().computers.clone());
    assert!(computers.is_empty(), "{computers:?}");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).computers()), vec![0]);
}

/// D220: the networks are named and ticked; a tick is an entry of
/// `remote.listen` on the computer's port, Tailscale listed first.
#[gpui_kit::test]
fn a_network_is_ticked_into_remote_listen(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-computer-0");
    press(cx, settings, "nav-devices");
    assert!(has(cx, settings, "network-1") && !has(cx, settings, "network-2"), "lo is not a network to offer");
    // Tailscale is ticked by the defaults; the local network joins it.
    press(cx, settings, "network-1");
    let json = daemon.0.daemon_json.borrow().clone().unwrap();
    assert_eq!(json["remote"]["listen"], serde_json::json!(["tailscale0:7337", "wlan0:7337"]));
}

/// D221: "Add a computer" tries the host before it is written down: a typo
/// is said with ssh's words and leaves `computers` as it was; a host that
/// answers joins it, with the name given in its own daemon.json.
#[gpui_kit::test]
fn a_computer_is_added_only_once_it_answers(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let computers = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).settings().computers.clone());
    let open = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).update(|window, cx| super::computers::open_add(None, window, cx));
        cx.run_until_parked();
    };

    open(cx);
    cx.simulate_input(window, "bad-rednte");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "add-computer-failed"), "the typo is said");
    assert!(computers(cx).is_empty(), "nothing was added");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).computers()), vec![0], "the line tried is gone");

    cx.simulate_keystrokes(window, "ctrl-a");
    cx.simulate_input(window, "rednite");
    cx.simulate_keystrokes(window, "tab");
    cx.simulate_input(window, "studio");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window), "the dialog closes once it is in");
    assert_eq!(computers(cx), vec!["rednite".to_string()]);
    let rednite = Others::get(cx, "rednite");
    let json = rednite.0.daemon_json.borrow().clone().expect("its daemon.json was edited");
    assert_eq!(json["name"], serde_json::json!("studio"));
}

/// D221: a computer that only needs molf is added with the name given; the
/// name waits for its daemon instead of failing in a notice, since the foot
/// of the session list already says what is missing.
#[gpui_kit::test]
fn a_computer_without_molf_gets_its_name_once_molf_is_there(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    VisualTestContext::from_window(window, cx).update(|window, cx| super::computers::open_add(None, window, cx));
    cx.run_until_parked();
    cx.simulate_input(window, "bare-mac");
    cx.simulate_keystrokes(window, "tab");
    cx.simulate_input(window, "studio");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window), "it is in");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).said.clone()), Vec::<String>::new(), "no notice");

    let mac = Others::get(cx, "bare-mac");
    assert!(mac.0.daemon_json.borrow().is_none());
    mac.0.bare.set(false);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_computer(1, false, cx)));
    cx.run_until_parked();
    let json = mac.0.daemon_json.borrow().clone().expect("its daemon.json was edited");
    assert_eq!(json["name"], serde_json::json!("studio"));
}

/// D221: Change… tries the new host the same way and puts it in the old
/// one's place in `computers`, `voice.host` with it.
#[gpui_kit::test]
fn a_computer_is_reached_another_way(cx: &mut TestAppContext) {
    launch_with_settings(
        cx,
        Daemon::default(),
        Some(r#"{ "computers": ["a", "devbox", "b"], "voice": { "host": "devbox" } }"#),
    );
    let window = cx.windows()[0];
    let devbox = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.computers().into_iter().find(|c| shell.computer_key(*c) == "devbox").unwrap()
    });
    VisualTestContext::from_window(window, cx)
        .update(|window, cx| super::computers::open_add(Some(devbox), window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-a");
    cx.simulate_input(window, "root@100.94.12.7");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    let settings = cx.update(|cx| shell::shell(cx).read(cx).settings().clone());
    assert_eq!(settings.computers, ["a", "root@100.94.12.7", "b"]);
    assert_eq!(settings.voice.host.as_deref(), Some("root@100.94.12.7"));
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).computers()).len(), 4);
}

/// D222: an unreachable computer is tried three times five seconds apart,
/// then once a minute; ssh's words are kept for the popover, and Try again
/// starts the quick tries over.
#[gpui_kit::test]
fn an_unreachable_computer_is_tried_less_often(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["bad-u-prod"] }"#));
    let tries = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).unreachable(1).1);
    let wait = |cx: &mut TestAppContext, secs| {
        cx.executor().advance_clock(std::time::Duration::from_secs(secs));
        cx.run_until_parked();
    };
    assert_eq!(tries(cx), 1);
    wait(cx, 5);
    wait(cx, 5);
    assert_eq!(tries(cx), 3);
    wait(cx, 5);
    assert_eq!(tries(cx), 3, "no longer every five seconds");
    wait(cx, 60);
    assert_eq!(tries(cx), 4);
    let said = cx.update(|cx| shell::shell(cx).read(cx).unreachable(1).0.and_then(|f| f.said()).map(str::to_string));
    assert!(said.is_some_and(|said| said.contains("Could not resolve hostname")));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_computer(1, false, cx)));
    cx.run_until_parked();
    assert_eq!(tries(cx), 1, "Try again starts over");
}

/// The `Spawn`s the window asked of `daemon`, by folder.
fn spawned_in(daemon: &Daemon) -> Vec<PathBuf> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::Spawn(spawn) => Some(spawn.cwd.as_path().to_path_buf()),
            _ => None,
        })
        .collect()
}

/// D223: a daemon of another build with no sessions is replaced as the
/// window starts, without a question, and `molf DIR` gets its terminal.
#[gpui_kit::test]
fn an_empty_daemon_of_another_build_is_replaced_at_start(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.other_build.borrow_mut() = Some(Some(0));
    launch_full(cx, daemon.clone(), None, None, Some(PathBuf::from("/work")));
    assert_eq!(daemon.0.replaced.get(), 1);
    assert_eq!(link_state(cx), shell::LinkState::Connected);
    assert!(spawned_in(&daemon).contains(&PathBuf::from("/work")), "{:?}", spawned_in(&daemon));
    let window = cx.windows()[0];
    assert!(!has(cx, window, "other-build"));
    assert!(!has(cx, window, "list-foot"), "nothing to say at the foot of the list");
}

/// D223: one with sessions is not replaced behind the person's back: the
/// window says so where the terminal would be, and its Restart brings the
/// terminal of `molf DIR`.
#[gpui_kit::test]
fn a_daemon_of_another_build_with_sessions_asks_in_the_window(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.other_build.borrow_mut() = Some(Some(3));
    launch_full(cx, daemon.clone(), None, None, Some(PathBuf::from("/work")));
    assert_eq!(daemon.0.replaced.get(), 0);
    assert!(spawned_in(&daemon).is_empty(), "nothing started there");
    let window = cx.windows()[0];
    assert!(has(cx, window, "other-build"), "the question is in the window");
    assert!(has(cx, window, "list-foot"), "and the line at the foot of the list stays");

    press(cx, window, "other-build-restart");
    assert_eq!(daemon.0.replaced.get(), 1);
    assert_eq!(link_state(cx), shell::LinkState::Connected);
    assert!(spawned_in(&daemon).contains(&PathBuf::from("/work")), "{:?}", spawned_in(&daemon));
    assert!(!has(cx, window, "other-build"));
}

/// D223 for other computers: the proxy counts the sessions there, so an
/// empty daemon of another build is replaced without a question — until the
/// line first reaches a daemon — and one with sessions is asked about.
#[gpui_kit::test]
fn another_computers_daemon_of_another_build_is_treated_as_this_ones(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["empty-old-box", "old-box"] }"#));
    let state =
        |cx: &mut TestAppContext, computer| cx.update(|cx| shell::shell(cx).read(cx).link_state_of(computer).clone());
    let empty = Others::get(cx, "empty-old-box");
    assert_eq!(empty.0.replaced.get(), 1, "replaced without a question");
    assert_eq!(state(cx, 1), shell::LinkState::Connected);

    let full = Others::get(cx, "old-box");
    assert_eq!(full.0.replaced.get(), 0);
    assert!(
        matches!(state(cx, 2), shell::LinkState::Refused(super::link::Refusal::OtherBuild { sessions: Some(2), .. })),
        "asked, with its count"
    );

    // Reached once: from now on it is always asked.
    *empty.0.other_build.borrow_mut() = Some(Some(0));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_computer(1, false, cx)));
    cx.run_until_parked();
    assert_eq!(empty.0.replaced.get(), 1);
    assert!(matches!(state(cx, 1), shell::LinkState::Refused(_)));
}

/// Another computer whose daemon says it runs on "devbox", in a window
/// started against this machine's stand-in; its number and the window.
fn with_devbox(cx: &mut TestAppContext) -> (super::table::Computer, AnyWindowHandle) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "computers": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(super::link::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_computer(1, false, cx)));
    cx.run_until_parked();
    (1, cx.windows()[0])
}

/// A `file://` link opens by the session's own computer, whichever one
/// the settings window is about.
#[gpui_kit::test]
fn a_file_link_is_judged_by_the_sessions_computer(cx: &mut TestAppContext) {
    let (devbox, _) = with_devbox(cx);
    let id = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.spawn_at(devbox, PathBuf::from("/srv"), Place::Window(id), cx);
            shell.set_settings_computer(devbox, cx);
        })
    });
    cx.run_until_parked();
    let opens = |cx: &mut TestAppContext, session: SessionId| {
        cx.update(|cx| {
            let view = shell::shell(cx).read(cx).view(session).cloned().expect("a view");
            view.read(cx).opens_here("file:///etc/hosts", cx)
        })
    };
    assert!(opens(cx, SessionId::new(0, 1)), "this machine's session, with the settings on devbox");
    assert!(!opens(cx, SessionId::new(devbox, 1)), "devbox's file is not this machine's");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_settings_computer(0, cx)));
    assert!(!opens(cx, SessionId::new(devbox, 1)), "nor with the settings here");
}

/// The top bar's problems are every computer's daemon's, not only the one
/// the settings window is about; another computer's are named by it.
#[gpui_kit::test]
fn the_top_bar_says_every_computers_problems(cx: &mut TestAppContext) {
    let (devbox, window) = with_devbox(cx);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_settings_computer(devbox, cx)));
    assert!(!has(cx, window, "config-problems"));
    let problem = molf_proto::DaemonProblem::RemoteListen { listen: "wlan0:7600".into(), detail: "port taken".into() };
    let say = |cx: &mut TestAppContext, computer, problems: Vec<molf_proto::DaemonProblem>| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| shell.on_update(computer, Update::Problems { problems }, cx))
        });
    };
    say(cx, super::table::HERE, vec![problem.clone()]);
    assert!(has(cx, window, "config-problems"), "this machine's, with the settings on devbox");
    say(cx, super::table::HERE, Vec::new());
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_settings_computer(0, cx)));
    say(cx, devbox, vec![problem]);
    assert!(has(cx, window, "config-problems"), "devbox's, with the settings here");
}

/// What `ssh` said is shown as it came; molf's own reason is a sentence of
/// the catalogue, never passed off as `ssh`'s words.
#[gpui_kit::test]
fn ssh_words_and_molfs_own_reasons_are_told_apart(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let open = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).update(|window, cx| super::computers::open_add(None, window, cx));
        cx.run_until_parked();
    };
    open(cx);
    cx.simulate_input(window, "bad-rednte");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "add-computer-said"), "ssh's words in their block");

    cx.simulate_keystrokes(window, "ctrl-a");
    cx.simulate_input(window, "mute-box");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "add-computer-failed"));
    assert!(!has(cx, window, "add-computer-said"), "molf's reason is not ssh's");
}

/// Only `ssh`'s own words can say it refused the sign-in.
#[test]
fn only_ssh_can_refuse_a_sign_in() {
    use super::link::Failure;
    assert_eq!(Failure::Said("Permission denied (publickey).".into()).said(), Some("Permission denied (publickey)."));
    assert_eq!(Failure::NoSsh("Permission denied".into()).said(), None);
    assert!(!Failure::NoAnswer.describe().is_empty());
}
