//! The one owner of what the window process knows (A3), and the coordinator
//! of its parts: the configuration (`config`), a line to each computer's
//! daemon (`crate::gui::computer`), the layout of every window (`layout`),
//! the table of sessions as the daemons last said it and one terminal view
//! per session (`sessions`), what is said in a window (`notices`), and what
//! the settings window asks of it (`settings`).
//!
//! Every change of the layout goes through [`Shell::apply`], which runs one
//! model operation and then brings the GPUI windows in line with the model —
//! opening the ones it gained, closing the ones it lost (`reconcile`). Nothing
//! else opens or closes a window, so "the tab is in two windows" has no place
//! to happen (F6 in the archive, D79).
//!
//! Here: the shell itself, how it starts and ends, and where the news of a
//! line — its events and the daemon's updates — is taken in and handed on.

pub(crate) mod config;
pub(crate) mod layout;
mod notices;
mod sessions;
pub(crate) mod settings;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Global, Subscription,
};
use molf_layout::{Place, WindowId, Workspace};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, Encoding, PairingClosedReason, RefusedReason, Update};
use molf_settings::{GuiSettings, Store, gui::Bell};

use crate::{
    gui::{
        computer::{
            line::{Line, LinkState},
            link::{self, Backend, LinkEvent},
            origin::{Origin, Seat},
        },
        folders::home_or_root,
        notify::Desktop,
        settings::SettingsView,
        table::{Computer, HERE, Key, SessionTable, key},
        terminal::TerminalView,
        voice,
    },
    t,
};

use self::{
    config::{Config, Zoom},
    layout::Layout,
    notices::Notice,
};

/// What is being dragged into the layout: a tab, or a row of the session list
/// — dropping a row is dropping its tab (S2). Carried by GPUI's drag and kept
/// here as well: a drop outside every window is seen by a mouse-up listener,
/// which GPUI does not hand the drag's value (W7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dragged {
    Tab(molf_layout::TabId),
    Session(Key),
}

/// What the shell tells the windows beyond "something changed".
pub enum ShellEvent {
    /// A window's layout changed: the keyboard may have to go elsewhere.
    LayoutChanged,
    /// The keyboard into the terminal of this window, even out of the list.
    FocusTerminal(WindowId),
    /// The pairing window closed (MB4): the dialog that shows the code
    /// says why.
    PairingClosed { id: u64, reason: PairingClosedReason },
}

/// How often news from the daemon's thread is taken in, at most: forty deltas
/// of a build scrolling by are one repaint, not forty.
const BATCH: Duration = Duration::from_millis(4);

/// A line's backend for another computer, by its name.
pub type RemoteBackend = Box<dyn Fn(&str, &Dirs, Encoding) -> Box<dyn Backend>>;

/// How this window process came to be (W12, A1).
pub(super) struct Launch {
    pub(super) restored: bool,
    /// `molf DIR`: a window with a terminal there once the daemon answers.
    pub(super) cwd: Option<PathBuf>,
    /// Where `molf` was started: the first terminal opens here (W12).
    pub(super) start_dir: PathBuf,
}

pub struct Shell {
    pub(super) dirs: Dirs,
    pub(super) config: Config,
    /// One per computer, this machine's first (`HERE`).
    pub(super) lines: BTreeMap<Computer, Line>,
    /// The computer the settings window's Daemon pages are about (C13).
    pub(super) settings_computer: Computer,
    /// How long news is gathered before it is taken in (`new`).
    pub(super) batch: Duration,
    /// MessagePack or JSON, for every line (PR1).
    pub(super) encoding: Encoding,
    /// The number the next computer gets; never given twice in a run, so a
    /// key never names a computer it did not name before.
    pub(super) next_computer: Computer,
    /// How a line to another computer is made: `ssh` in the window, a
    /// stand-in in the tests (TS2).
    pub(super) remote_backend: RemoteBackend,
    pub(super) layout: Layout,
    pub(super) table: SessionTable,
    pub(super) views: HashMap<Key, (Entity<TerminalView>, Subscription)>,
    /// What to say, waiting for a window to say it in.
    pub(super) notices: Vec<Notice>,
    /// Sessions whose end was already said, by run (D217).
    pub(super) told_ended: HashSet<(Key, u32)>,
    /// Every problem said, headline first, for the tests to read.
    #[cfg(test)]
    pub(super) said: Vec<String>,
    pub(super) launch: Launch,
    /// The one dictation there can be (V1); its methods are in `voice`.
    pub(super) voice: voice::Voice,
    /// The desktop's notification server; without it, GPUI's notifications
    /// stand in.
    pub(super) desktop: Option<Desktop>,
    /// The settings window, while it is open (C13): one at a time.
    pub(super) settings_window: Option<(AnyWindowHandle, Entity<SettingsView>)>,
    pub(super) quitting: bool,
    /// Computers this run put a server on (D212): once, so a copy that
    /// does not serve does not loop.
    pub(super) installed: HashSet<Computer>,
    /// What `uname -sm` says here, asked once.
    pub(super) platform: Option<String>,
    /// `ssh`'s questions waiting for the person, the first one shown
    /// (D213), each with the computer whose try asked it. They live as
    /// long as that try: its end closes them (`end_try`).
    pub(super) asks: std::collections::VecDeque<(Computer, crate::gui::computer::ask::Pending)>,
    /// Computers whose question the person answered no in the try now
    /// running: the failure that follows is theirs, not the network's.
    pub(super) said_no: HashSet<Computer>,
    /// Held for its socket: it goes with the process.
    pub(super) _askpass: Option<crate::gui::computer::ask::Listening>,
}

impl EventEmitter<ShellEvent> for Shell {}

#[derive(Clone)]
pub struct GlobalShell(pub Entity<Shell>);

impl Global for GlobalShell {}

pub fn shell(cx: &App) -> Entity<Shell> {
    cx.global::<GlobalShell>().0.clone()
}

/// Run `f` on the shell outside of whatever is being updated now. Every
/// gesture and command goes through here: a window handler runs inside its
/// window's update, and a window in its own update is out of GPUI's table —
/// touching it from there fails silently (W6).
pub fn later(cx: &mut App, f: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static) {
    cx.defer(move |cx| {
        let shell = shell(cx);
        shell.update(cx, f);
    });
}

impl Shell {
    /// The window process: the daemon behind its socket.
    pub fn start(
        dirs: Dirs,
        settings: Store<GuiSettings>,
        keymap: molf_keymap::Keymap,
        launch_cwd: Option<PathBuf>,
        json: bool,
        cx: &mut App,
    ) -> Entity<Shell> {
        let encoding = if json { Encoding::Json } else { Encoding::MessagePack };
        let backend = Box::new(link::Daemon::new(dirs.clone(), encoding));
        let start_dir = std::env::current_dir()
            .ok()
            .and_then(|d| std::fs::canonicalize(d).ok())
            .unwrap_or_else(|| home_or_root(&dirs));
        let launch = Launch { restored: false, cwd: launch_cwd, start_dir };
        let remote: RemoteBackend =
            Box::new(|name, dirs, encoding| Box::new(link::Remote::new(name.to_string(), dirs, encoding)));
        let shell = Self::new(dirs, settings, keymap, (backend, remote), launch, BATCH, encoding, cx);
        // Layer 2 of the tests watches no files: a watcher's thread would
        // wake the test scheduler from outside.
        shell.update(cx, |shell, cx| {
            shell.watch_config(cx);
            shell.connect_desktop(cx);
        });
        shell
    }

    /// The one constructor. `batch` is how long news is gathered before it is
    /// taken in; the tests' clock does not move by itself, so they gather
    /// nothing.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        dirs: Dirs,
        settings: Store<GuiSettings>,
        keymap: molf_keymap::Keymap,
        (backend, remote_backend): (Box<dyn Backend>, RemoteBackend),
        launch: Launch,
        batch: Duration,
        encoding: Encoding,
        cx: &mut App,
    ) -> Entity<Shell> {
        let shell = cx.new(|cx| {
            let line =
                Line::new(Origin::Here(Seat::default()), backend, molf_client::machine::local(&dirs), batch, HERE, cx);
            Shell {
                dirs,
                config: Config {
                    settings,
                    keymap,
                    problems: Vec::new(),
                    _watch: None,
                    writing: None,
                    queued: Vec::new(),
                    zoom_asked: None,
                },
                lines: BTreeMap::from([(HERE, line)]),
                settings_computer: HERE,
                batch,
                encoding,
                next_computer: HERE + 1,
                remote_backend,
                layout: Layout {
                    model: Workspace::new(),
                    writer: None,
                    write_failed: false,
                    windows: HashMap::new(),
                    drag: None,
                },
                table: SessionTable::default(),
                views: HashMap::new(),
                notices: Vec::new(),
                told_ended: HashSet::new(),
                #[cfg(test)]
                said: Vec::new(),
                launch,
                voice: voice::Voice::default(),
                desktop: None,
                settings_window: None,
                quitting: false,
                installed: HashSet::new(),
                platform: link::platform_here(),
                asks: std::collections::VecDeque::new(),
                said_no: HashSet::new(),
                _askpass: None,
            }
        });
        shell.update(cx, |shell, cx| shell._askpass = crate::gui::computer::ask::listen(&shell.dirs.clone(), cx));
        cx.set_global(GlobalShell(shell.clone()));
        // Global, not on a window's root: the zoom is the same in every
        // window, the settings window included, which has no workspace
        // actions of its own.
        cx.on_action(|_: &molf_keymap::actions::appearance::ZoomIn, cx| {
            later(cx, |shell, cx| shell.zoom(Zoom::In, cx))
        });
        cx.on_action(|_: &molf_keymap::actions::appearance::ZoomOut, cx| {
            later(cx, |shell, cx| shell.zoom(Zoom::Out, cx))
        });
        cx.on_action(|_: &molf_keymap::actions::appearance::ResetZoom, cx| {
            later(cx, |shell, cx| shell.zoom(Zoom::Reset, cx))
        });
        shell.update(cx, |shell, cx| {
            shell.apply_config(true, cx);
            shell.line(HERE).link.connect();
        });
        shell
    }

    /// Layer 2 (TS2): the window process against a stand-in daemon, with
    /// the first terminal in `start_dir` and, as `molf DIR`, one in `cwd`.
    #[cfg(test)]
    pub(super) fn start_for_tests(
        dirs: Dirs,
        backend: Box<dyn Backend>,
        remote: RemoteBackend,
        (start_dir, cwd): (PathBuf, Option<PathBuf>),
        cx: &mut App,
    ) -> Entity<Shell> {
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), molf_platform::Platform::Linux);
        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), molf_platform::Platform::Linux);
        let launch = Launch { restored: false, cwd, start_dir };
        Self::new(dirs, settings, keymap, (backend, remote), launch, Duration::ZERO, Encoding::MessagePack, cx)
    }

    pub fn dirs(&self) -> &Dirs {
        &self.dirs
    }

    #[cfg(test)]
    pub fn quitting(&self) -> bool {
        self.quitting
    }

    /// The window process ends: the layout is written down, the daemon and
    /// its sessions live on (W9).
    pub fn quit(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.save(cx);
        self.flush();
        cx.quit();
    }

    /// `workspace::QuitAndStopSessions` (DM4): the daemon stops with every
    /// session, the window with it; and it is not started again by itself.
    pub fn quit_and_stop(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        self.save(cx);
        self.flush();
        // Whatever the answer — even none, when the line is already down.
        // This machine's daemon: the others are not this window's to stop.
        self.request(HERE, Call::Shutdown, |_, _, cx| cx.quit());
    }

    pub(super) fn on_link_events(&mut self, computer: Computer, batch: Vec<link::Tagged>, cx: &mut Context<Self>) {
        for (attempt, event) in batch {
            // A computer taken out of the window while its news was on the
            // way: nothing of it is wanted any more.
            let Some(line) = self.lines.get(&computer) else { return };
            // A try given up on for a newer one still reports its end: it
            // is not the end of the try now running.
            if !line.link.current(attempt) {
                tracing::debug!(computer, "news of an earlier try, dropped");
                continue;
            }
            // Whatever ends a try ends what its `ssh` asked, and the no
            // said to it is read once, here.
            let said_no = match &event {
                LinkEvent::Connected(..) | LinkEvent::Failed(_) | LinkEvent::Refused(_) | LinkEvent::Installed(_) => {
                    let said_no = self.said_no.contains(&computer);
                    if self.end_try(computer) {
                        cx.notify();
                    }
                    said_no
                }
                _ => false,
            };
            match event {
                LinkEvent::Connected(client, machine) => {
                    self.line_mut(computer).machine = *machine;
                    self.on_connected(computer, client)
                }
                LinkEvent::Failed(reason) => self.on_failed(computer, reason, said_no, cx),
                LinkEvent::Refused(refusal) => self.on_refused(computer, refusal, cx),
                LinkEvent::Installing { sent, size } => self.on_installing(computer, sent, size, cx),
                LinkEvent::Installed(outcome) => self.on_installed(computer, outcome, cx),
                LinkEvent::Closed { intended } => self.on_closed(computer, intended, cx),
                LinkEvent::Update(update) => self.on_update(computer, update, cx),
                LinkEvent::Reply { token, result } => {
                    if let Some(handler) = self.line_mut(computer).replies.remove(&token) {
                        handler(self, result, cx);
                    }
                }
            }
        }
    }

    pub(super) fn on_update(&mut self, computer: Computer, update: Update, cx: &mut Context<Self>) {
        let at = |session| key(computer, session);
        match update {
            Update::Screen { delta } => {
                if let Some((view, _)) = self.views.get(&at(delta.session)) {
                    view.update(cx, |view, cx| view.apply_delta(&delta, cx));
                }
            }
            Update::Meta(meta) => {
                let session = at(meta.session);
                if let Some(title) = &meta.title {
                    self.table.set_title(session, title);
                }
                // A dot on a tab nobody is looking at, until it is (T10).
                if meta.bell && self.settings().terminal.bell == Bell::Visual && !self.in_front(session) {
                    self.table.ring(session);
                }
                if let Some((view, _)) = self.views.get(&session) {
                    view.update(cx, |view, cx| view.apply_meta(&meta, cx));
                }
                if meta.bell || meta.title.is_some() {
                    cx.notify();
                }
            }
            // Written as it comes, from any session, seen or not, as
            // Ghostty does by default; `clipboard_write` is the way out. A
            // daemon elsewhere sends it only when this window typed there
            // last (D206).
            Update::Clipboard { primary, text, .. } => {
                if self.settings().terminal.clipboard_write {
                    write_clipboard(primary, text, cx);
                }
            }
            Update::SessionAdded { session } | Update::SessionChanged { session } => self.upsert(computer, session, cx),
            Update::SessionRemoved { session } => {
                let session = at(session);
                self.table.remove(session);
                self.retract_stale_note(session);
                self.views.remove(&session);
                // The tab goes with it, in any window (DM10); the list loses
                // its row whether or not there was a tab.
                self.apply(cx, |ws| ws.remove_session(session));
                cx.notify();
            }
            Update::InputRejected { session, incarnation, error, .. } => {
                // What was typed did not reach the program. Said, never
                // swallowed — and never sent again by us (PR5); a session
                // that ended is said once, by name, not per keystroke (D217).
                let session = at(session);
                let name = self.session(session).map(|s| s.name.clone());
                match name.filter(|_| error.reason() == Some(RefusedReason::Ended)) {
                    Some(name) if self.told_ended.insert((session, incarnation)) => {
                        let title = match self.far_name(computer) {
                            None => t!("input-ended", name = name.as_str()),
                            Some(host) => t!("input-ended-on", name = name.as_str(), host = host.as_str()),
                        };
                        self.notice_titled(title, t!("input-ended-body"), cx);
                    }
                    Some(_) => {}
                    None => self.fail(computer, &error, cx),
                }
            }
            // Only the seat's holder is asked, and that is this machine's
            // window (A4).
            Update::OpenWindow { request_id, cwd } if self.line(computer).origin.takes_seat() => {
                let cwd = cwd.map(PathBuf::from);
                // The seat is taken before the list of sessions is asked
                // for, so another `molf` can hand its request over in
                // between. Honoured now it would open a window into a
                // layout not yet restored, or be dropped for want of a
                // connection — and the other process waits for the answer
                // for ever.
                let line = self.line_mut(HERE);
                if matches!(line.reconnect.state(), LinkState::Connecting | LinkState::Reconnecting)
                    && let Some(seat) = line.origin.seat_mut()
                {
                    seat.opens_waiting.push((request_id, cwd));
                } else {
                    self.on_open_window(request_id, cwd, cx);
                }
            }
            Update::OpenWindow { .. } => {}
            // Stopped on purpose — from a window, the tray or `molf --stop` —
            // is molf switched off: every window closes with the daemon, the
            // layout written down for the next start (D105). Left open, a
            // window would only show terminals that are gone. Another
            // computer's daemon stopping closes nothing here: its section
            // says so (spec/remote.md RM11).
            Update::ShuttingDown if self.line(computer).reconnect.restarting() => {}
            Update::ShuttingDown if self.line(computer).origin.shutdown_quits() => self.quit(cx),
            Update::ShuttingDown => {}
            // Beside the configuration's problems, with the same badge.
            Update::Problems { problems } => {
                self.line_mut(computer).problems = problems;
                cx.notify();
            }
            // A phone came in through the pairing dialog or `molf --pair`
            // (MB4): said where the person is, whichever of the two it was.
            Update::DevicePaired { device } => self.notice(t!("device-paired", name = device.name), cx),
            Update::PairingClosed { id, reason } => self.pairing_closed(id, reason, cx),
            // Only phones are sent this; a window that gets it has nothing
            // to show it on.
            Update::MobileSettings { .. } => {}
            // Each daemon says whether it recognises; which one does is
            // chosen per dictation (D203).
            Update::Voice { enabled } => {
                self.line_mut(computer).voice = enabled;
                cx.notify();
            }
            Update::DaemonSettings(state) => self.take_daemon_settings(computer, state, cx),
            Update::Named { name } => {
                self.line_mut(computer).machine.name = name;
                cx.notify();
            }
        }
    }

    /// The pairing window closed: the dialog that opened it hears why.
    fn pairing_closed(&mut self, id: u64, reason: PairingClosedReason, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::PairingClosed { id, reason });
    }

    /// A second `molf` handed its request over (A4): a new window with a
    /// terminal in its folder, or, without a folder, the last window raised.
    fn on_open_window(&mut self, request_id: String, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        match cwd {
            Some(dir) => self.spawn_at(HERE, dir, Place::NewWindow { bounds: None }, cx),
            None => {
                if let Some(handle) = self.handle(self.layout.model.active_window()) {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                }
            }
        }
        // Not `call`, which sends nothing unless the list is in: without
        // the list the window still exists, and the other `molf` is waiting
        // for this answer to leave.
        self.request(HERE, Call::WindowOpened { request_id }, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(HERE, &error, cx);
            }
        });
    }

    pub(super) fn open_waiting(&mut self, cx: &mut Context<Self>) {
        let waiting = self.line_mut(HERE).origin.seat_mut().map(|seat| std::mem::take(&mut seat.opens_waiting));
        for (request_id, cwd) in waiting.unwrap_or_default() {
            self.on_open_window(request_id, cwd, cx);
        }
    }
}

/// What a program copied (OSC 52). The primary selection exists only on
/// Linux; elsewhere a write to it is dropped rather than moved to the
/// clipboard, which the program did not ask to change.
fn write_clipboard(primary: bool, text: String, cx: &mut App) {
    let item = ClipboardItem::new_string(text);
    if !primary {
        cx.write_to_clipboard(item);
        return;
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    cx.write_to_primary(item);
}
