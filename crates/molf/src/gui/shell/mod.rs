//! The one owner of what the window process knows (A3), and the coordinator
//! of its parts: the configuration (`config`), a link to each host's
//! daemon (`crate::gui::host`), the layout of every window (`layout`),
//! the table of sessions as the daemons last said it and one terminal view
//! per session (`sessions`), everything said beside the terminals
//! (`crate::gui::activity`), and what the settings window asks of it
//! (`settings`).
//!
//! Every change of the layout goes through [`Shell::apply`], which runs one
//! model operation and then brings the GPUI windows in line with the model —
//! opening the ones it gained, closing the ones it lost (`reconcile`). Nothing
//! else opens or closes a window, so "the tab is in two windows" has no place
//! to happen (F6 in the archive, D79).
//!
//! Here: the shell itself, how it starts and ends, and where the news of a
//! link — its events and the daemon's updates — is taken in and handed on.

pub(crate) mod config;
pub(crate) mod layout;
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
use molf_layout::{Place, WindowId};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, Encoding, PairingClosedReason, RefusedReason, Update};
use molf_settings::{GuiSettings, Store, gui::Bell};

use crate::{
    gui::{
        host::{
            driver::{self, Backend},
            link::{self, Link},
            reach::Reach,
        },
        notify::Desktop,
        settings::SettingsView,
        table::{HostId, Key, LOCAL, SessionTable, key},
        terminal::TerminalView,
        voice,
    },
    t,
};

use self::{
    config::{Config, Zoom},
    layout::Layout,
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

/// A link's backend for another host, by its name.
pub type RemoteBackend = Box<dyn Fn(&str, &Dirs, Encoding) -> Box<dyn Backend>>;

/// How the shell reaches daemons: this machine's backend, the maker of
/// another host's, how long news is gathered before it is taken in (the
/// tests' clock does not move by itself, so they gather nothing), and how
/// calls are encoded.
pub(super) struct Wiring {
    pub(super) here: Box<dyn Backend>,
    pub(super) remote: RemoteBackend,
    pub(super) batch: Duration,
    pub(super) encoding: Encoding,
}

/// Whether a condition of the daemon means no output is written now: the
/// keyring holds no key it can use. A failing write is not one of them —
/// what was written last still comes back.
fn keeps_no_output(kind: &molf_proto::ConditionKind) -> bool {
    use molf_proto::ConditionKind::*;
    matches!(
        kind,
        HistoryNoKeyring
            | HistoryKeyringLocked
            | HistoryKeyringFailed { .. }
            | HistoryKeyringSilent
            | HistoryKeyUnusable
    )
}

/// What Shut down daemon leaves for the next molf (D336).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returns {
    /// The tabs and their recent output.
    Output,
    /// The tabs without it: `sessions.keep_output: false`, or no keyring
    /// that keeps its key now.
    Tabs,
    /// Nothing (`sessions.restore: false`).
    Nothing,
}

/// How this window process came to be (W12, A1).
pub(super) struct Launch {
    /// `molf DIR`: a window with a terminal there once the daemon answers.
    pub(super) cwd: Option<PathBuf>,
    /// Where `molf` was started: the first terminal opens here (W12).
    pub(super) start_dir: PathBuf,
    /// `molf --stop-all`: once the sessions are in, ask whether to stop
    /// them all (the tray's Shut down daemon, D336).
    pub(super) stop_all: bool,
}

pub struct Shell {
    pub(super) dirs: Dirs,
    pub(super) config: Config,
    /// One per host, this machine's first (`LOCAL`).
    pub(super) links: BTreeMap<HostId, Link>,
    /// The host the settings window's Daemon pages are about (C13).
    pub(super) settings_host: HostId,
    /// How long news is gathered before it is taken in (`new`).
    pub(super) batch: Duration,
    /// MessagePack or JSON, for every link (PR1).
    pub(super) encoding: Encoding,
    /// The other hosts against `hosts` (`molf_core::hosts`),
    /// which numbers them: never a number twice in a run, so a key never
    /// names a host it did not name before.
    pub(in crate::gui) others: molf_core::hosts::Hosts,
    /// How a link to another host is made: `ssh` in the window, a
    /// stand-in in the tests (TS2).
    pub(super) remote_backend: RemoteBackend,
    pub(super) layout: Layout,
    pub(super) table: SessionTable,
    pub(super) views: HashMap<Key, (Entity<TerminalView>, Subscription)>,
    /// Everything said beside the terminals (D342), toasts waiting for a
    /// window among it.
    pub(in crate::gui) activity: crate::gui::activity::Activity,
    /// Sessions whose end was already said, by run (D217).
    pub(super) told_ended: HashSet<(Key, u32)>,
    /// When each host last heard that the person is at this window, and
    /// so when to tell the daemons the person is here (D300).
    pub(super) presence: molf_core::presence::Presence<HostId>,
    /// Every problem said and every question put, headline first, for the
    /// tests to read.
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
    /// What `uname -sm` says here, asked once: a server of this machine is
    /// put on a host that says the same (D212).
    pub(super) platform: Option<String>,
    /// `ssh`'s questions waiting for the person, the first one shown
    /// (D213), each with the host whose try asked it. They live as
    /// long as that try: its link closes them (`close_questions`).
    pub(super) asks: std::collections::VecDeque<(HostId, crate::gui::host::ask::Pending)>,
    /// The question being taken in, until its link says to show it or to
    /// answer it no (`on_ask`).
    pub(super) asked: Option<crate::gui::host::ask::Pending>,
    /// Held for its socket: it goes with the process.
    pub(super) _askpass: Option<crate::gui::host::ask::Listening>,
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
///
/// Two calls are made in place, and only two: `begin_drag` and
/// `take_drag`. The drag's start must be noted before the pointer can leave
/// the window, where only the shell finds it again; its end answers the
/// drop at once with what was dragged, which the drop then places — through
/// here. Neither touches a window nor notifies: they change the shell's
/// note of the drag and nothing else.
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
        stop_all: bool,
        json: bool,
        cx: &mut App,
    ) -> Entity<Shell> {
        let encoding = if json { Encoding::Json } else { Encoding::MessagePack };
        let backend = Box::new(driver::Daemon::new(dirs.clone(), encoding));
        let start_dir = std::env::current_dir()
            .ok()
            .and_then(|d| molf_platform::system::canonical(d).ok())
            // Not the window process's own working directory, which is
            // whatever the launcher happened to use.
            .unwrap_or_else(|| molf_core::window::home_or_root(dirs.home.as_deref()));
        let launch = Launch { cwd: launch_cwd, start_dir, stop_all };
        let remote: RemoteBackend =
            Box::new(|name, dirs, encoding| Box::new(driver::Remote::new(name.to_string(), dirs, encoding)));
        let wiring = Wiring { here: backend, remote, batch: BATCH, encoding };
        let shell = Self::new(dirs, settings, keymap, wiring, launch, cx);
        // Layer 2 of the tests watches no files: a watcher's thread would
        // wake the test scheduler from outside.
        shell.update(cx, |shell, cx| {
            shell.watch_config(cx);
            shell.connect_desktop(cx);
        });
        shell
    }

    /// The one constructor.
    pub(super) fn new(
        dirs: Dirs,
        settings: Store<GuiSettings>,
        keymap: molf_keymap::Keymap,
        wiring: Wiring,
        launch: Launch,
        cx: &mut App,
    ) -> Entity<Shell> {
        let Wiring { here: backend, remote: remote_backend, batch, encoding } = wiring;
        let shell = cx.new(|cx| {
            let machine = molf_client::machine::local(&dirs);
            let parts =
                link::Parts { host: LOCAL, reach: Reach::Local, trial: false, platform: None, backend, machine };
            let link = Link::new(parts, batch, cx);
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
                links: BTreeMap::from([(LOCAL, link)]),
                settings_host: LOCAL,
                batch,
                encoding,
                others: molf_core::hosts::Hosts::new(LOCAL + 1),
                remote_backend,
                layout: Layout {
                    core: molf_core::layout::Layout::default(),
                    writer: None,
                    write_failed: false,
                    windows: HashMap::new(),
                    unseen: HashSet::new(),
                    drag: None,
                },
                table: SessionTable::default(),
                views: HashMap::new(),
                activity: Default::default(),
                told_ended: HashSet::new(),
                presence: Default::default(),
                #[cfg(test)]
                said: Vec::new(),
                launch,
                voice: voice::Voice::default(),
                desktop: None,
                settings_window: None,
                quitting: false,
                platform: molf_client::reach::platform_here(),
                asks: std::collections::VecDeque::new(),
                asked: None,
                _askpass: None,
            }
        });
        shell.update(cx, |shell, cx| shell._askpass = crate::gui::host::ask::listen(&shell.dirs.clone(), cx));
        cx.set_global(GlobalShell(shell.clone()));
        // Global: a key bound in `keymap.json` may name it from any window,
        // the settings window included; always this machine's daemon
        // (`Need::Here`). A condition's button calls `unlock_keyring` itself.
        cx.on_action(|_: &molf_keymap::actions::daemon::UnlockKeyring, cx| {
            later(cx, |shell, cx| shell.unlock_keyring(cx));
        });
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
            shell.drive(LOCAL, molf_core::link::Event::Start, cx);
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
        let launch = Launch { cwd, start_dir, stop_all: false };
        let wiring = Wiring { here: backend, remote, batch: Duration::ZERO, encoding: Encoding::MessagePack };
        Self::new(dirs, settings, keymap, wiring, launch, cx)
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
        self.leave(cx);
        self.save(cx);
        self.flush();
        cx.quit();
    }

    /// `workspace::ShutDownDaemon` (DM4, D302, D336): every program of this
    /// machine ends, and the daemon and the windows with them; the tabs
    /// come back the next time, as after a reboot. With a program running
    /// the daemon says which, and `window` — or the window in front — asks
    /// the person; with only shells at their prompts nothing is asked. This
    /// machine's: the others are not this window's to stop.
    pub fn shut_down_daemon(&mut self, window: Option<AnyWindowHandle>, _: &mut Context<Self>) {
        if !self.connected_to(LOCAL) {
            return;
        }
        // The question says what comes back, which is daemon.json's to
        // say: asked first, on the same connection, so its answer is in
        // before the one below.
        self.ask_daemon_settings_of(LOCAL);
        self.request(LOCAL, Call::RunningPrograms, move |shell, result, cx| match result {
            CallResult::RunningPrograms { count: 0, .. } => shell.shut_down_daemon_now(cx),
            CallResult::RunningPrograms { count, program } => {
                let program = program.unwrap_or_default();
                let question = crate::gui::sessions::shut_down_question(count as usize, &program, shell.returns());
                #[cfg(test)]
                shell.said.push(format!("{} / {}", question.0, question.1));
                let Some(window) = window.or_else(|| shell.handle(shell.active_window())) else { return };
                let _ = cx.update_window(window, |_, window, cx| {
                    crate::gui::sessions::ask_shut_down(question, window, cx);
                });
            }
            CallResult::Error(error) => shell.fail(LOCAL, &error, cx),
            _ => {}
        });
    }

    /// What Shut down daemon brings back next time: by this machine's
    /// daemon.json, and — where output is wanted — by whether the daemon
    /// can keep it now. A keyring that is missing, locked, silent or failing
    /// keeps none, and the daemon says so (`History*`); then only the tabs
    /// come back, whatever the setting says. As by default until the
    /// daemon has said.
    pub fn returns(&self) -> Returns {
        let wanted = match self.daemon_settings_of(LOCAL) {
            Some(daemon) => (daemon.settings.sessions.restore, daemon.settings.sessions.keep_output),
            None => (true, true),
        };
        match wanted {
            (false, _) => Returns::Nothing,
            (true, false) => Returns::Tabs,
            (true, true) if self.daemon_conditions_of(LOCAL).iter().any(|c| keeps_no_output(&c.kind)) => Returns::Tabs,
            (true, true) => Returns::Output,
        }
    }

    /// The yes to Shut down daemon: whatever runs, it ends. The layout is
    /// written first, with every session still in it (D105); the stop is
    /// the daemon's master's to carry out (D319), and the window does not
    /// wait for it — a window left open would only show the sessions go.
    pub fn shut_down_daemon_now(&mut self, cx: &mut Context<Self>) {
        self.leave(cx);
        self.save(cx);
        self.flush();
        if let Err(error) = self.link(LOCAL).driver.stop() {
            tracing::warn!("the daemon was not asked to stop: {error}");
        }
        cx.quit();
    }

    /// The window process is going: no link tries anything any more.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        for host in self.links.keys().copied().collect::<Vec<_>>() {
            self.drive(host, molf_core::link::Event::Leaving, cx);
        }
    }

    pub(super) fn on_update(&mut self, host: HostId, update: Update, cx: &mut Context<Self>) {
        let at = |session| key(host, session);
        match update {
            Update::Screen { delta } => {
                if let Some((view, _)) = self.views.get(&at(delta.session)) {
                    view.update(cx, |view, cx| view.apply_delta(&delta, cx));
                }
            }
            Update::Meta(meta) => {
                let session = at(meta.session);
                if meta.title.is_some() {
                    let changes = self.table.update(host, &Update::Meta(meta.clone()));
                    self.carry_out_table(changes, cx);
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
            update @ (Update::SessionAdded { .. } | Update::SessionChanged { .. } | Update::SessionRemoved { .. }) => {
                self.take_list_update(host, update, cx)
            }
            // Whether this window is the one to notify (D300).
            update @ Update::Presence { notify } => {
                // Another device is the one: the next key here says so at
                // once, not half a minute after the last time it did.
                if !notify {
                    self.presence.forget(&host);
                }
                let changes = self.table.update(host, &update);
                self.carry_out_table(changes, cx);
            }
            Update::InputRejected { session, incarnation, error, .. } => {
                // What was typed did not reach the program. Said, never
                // swallowed — and never sent again by us (PR5); a session
                // that ended is said once, by name, not per keystroke (D217).
                let session = at(session);
                let name = self.session(session).map(|s| s.name.clone());
                match name.filter(|_| error.reason() == Some(RefusedReason::Ended)) {
                    Some(name) if self.told_ended.insert((session, incarnation)) => {
                        let title = match self.far_name(host) {
                            None => t!("input-ended", name = name.as_str()),
                            Some(far) => t!("input-ended-on", name = name.as_str(), host = far.as_str()),
                        };
                        let what = molf_core::activity::What::Words {
                            title: Some(title),
                            text: t!("input-ended-body"),
                            place: None,
                        };
                        let scope = molf_core::activity::Scope::Session(session);
                        self.say(
                            crate::gui::activity::Entry::brief(scope, molf_core::activity::Kind::Failure, what),
                            cx,
                        );
                    }
                    Some(_) => {}
                    None => self.fail(host, &error, cx),
                }
            }
            // Only the seat's holder is asked, and that is this machine's
            // window (A4); the link keeps what comes before its list.
            Update::OpenWindow { request_id, cwd, stop_all } => {
                let request =
                    molf_core::link::window::OpenRequest { request_id, cwd: cwd.map(PathBuf::from), stop_all };
                self.drive(host, molf_core::link::window::Event::OpenAsked(request), cx);
            }
            // Stopped on purpose — from a window, the tray or `molf --stop` —
            // is molf switched off: every window closes with the daemon, the
            // layout written down for the next start (D105). Left open, a
            // window would only show terminals that are gone. Another
            // host's daemon stopping closes nothing here: its Activity
            // entry says so (spec/remote.md RM11).
            Update::ShuttingDown => self.drive(host, molf_core::link::window::Event::ShuttingDown, cx),
            // The daemon leaves for another and its sessions stay: typing
            // is held for the next one, and the host looks connected for a
            // moment longer (DM13–DM20).
            Update::Restarting => {
                self.link(host).driver.client().hold_input();
                self.drive(host, molf_core::link::Event::Restart, cx);
            }
            // What `Subscribe` answered, a part at a time (D259). The
            // conditions are Activity entries beside the configuration's;
            // each daemon says whether it recognises, and which one does is
            // chosen per dictation (D203). The extra keys are a phone's.
            Update::StateChanged(change) => {
                let link = self.link_mut(host);
                if let Some(conditions) = change.conditions {
                    link.conditions = conditions;
                }
                if let Some(voice) = change.voice {
                    link.voice = voice;
                }
                if let Some(name) = change.name {
                    link.machine.name = name;
                }
                self.sync_activity(cx);
                cx.notify();
            }
            // A phone came in: the pairing dialog — `molf --pair` opens one
            // too — already shows it with its check mark, and a toast here
            // would say it a second time, behind that dialog.
            Update::DevicePaired { .. } => {}
            Update::PairingClosed { id, reason } => self.pairing_closed(id, reason, cx),
            Update::DaemonSettings(state) => self.take_daemon_settings(host, state, cx),
        }
    }

    /// The pairing window closed: the dialog that opened it hears why.
    fn pairing_closed(&mut self, id: u64, reason: PairingClosedReason, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::PairingClosed { id, reason });
    }

    /// A second `molf` handed its request over (A4): a new window with a
    /// terminal in its folder, or, without a folder, the last window raised.
    pub(in crate::gui) fn on_open_window(
        &mut self,
        request_id: String,
        cwd: Option<PathBuf>,
        stop_all: bool,
        cx: &mut Context<Self>,
    ) {
        if stop_all {
            self.shut_down_daemon(None, cx);
        }
        match cwd {
            Some(dir) => self.spawn_at(LOCAL, dir, Place::NewWindow { bounds: None }, cx),
            None => {
                if let Some(handle) = self.handle(self.layout.model().active_window()) {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                }
            }
        }
        // Not `call`, which sends nothing unless the list is in: without
        // the list the window still exists, and the other `molf` is waiting
        // for this answer to leave.
        self.request(LOCAL, Call::WindowOpened { request_id }, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(LOCAL, &error, cx);
            }
        });
    }
}

/// What a program copied (OSC 52). The primary selection exists only on
/// Linux; elsewhere a write to it is dropped rather than moved to the
/// clipboard, which the program did not ask to change.
fn write_clipboard(primary: bool, text: String, cx: &mut App) {
    let item = ClipboardItem::new_string(text);
    if !primary {
        cx.write_to_clipboard(item);
    } else {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        cx.write_to_primary(item);
    }
}
