//! The one owner of what the window process knows (A3), and the coordinator
//! of its parts: the configuration (`config`), a link to each host's
//! daemon (`crate::gui::host`), the layout of every window (`layout`),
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
//! link — its events and the daemon's updates — is taken in and handed on.

pub(crate) mod config;
pub(crate) mod facts;
pub(crate) mod images;
pub(crate) mod layout;
mod notices;
pub(crate) mod projects;
mod rtt;
mod sessions;
pub(crate) mod settings;
pub(crate) mod spaces;
pub(crate) mod trash;
mod tray;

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
        sound::Sounds,
        table::{HostId, Key, LOCAL, SessionTable, key},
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
    /// A Markdown file read on its session's host, for this window's
    /// preview (D449).
    Preview(WindowId, crate::gui::preview::Preview),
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
    /// The system's sounds and player; a recorder in the tests, which must
    /// not make a sound on the machine they run on.
    pub(super) sounds: Sounds,
    /// How a project's image is fetched (D393).
    pub(super) fetch: images::Fetch,
}

/// How this window process came to be (W12, A1).
pub(super) struct Launch {
    /// `molf DIR`: a window with a terminal there once the daemon answers.
    pub(super) cwd: Option<PathBuf>,
    /// Where `molf` was started: the first terminal opens here (W12).
    pub(super) start_dir: PathBuf,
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
    /// What to say, waiting for a window to say it in.
    pub(super) notices: Vec<Notice>,
    /// Sessions whose end was already said, by run (D217).
    pub(super) told_ended: HashSet<(Key, u32)>,
    pub(super) told_restarted: HashSet<(HostId, u64)>,
    /// Every problem said, headline first, for the tests to read.
    #[cfg(test)]
    pub(super) said: Vec<String>,
    /// Every piece of news said, for the tests to read: a toast's words
    /// have no selector to find them by.
    #[cfg(test)]
    pub(super) informed: Vec<String>,
    pub(super) launch: Launch,
    /// The one dictation there can be (V1); its methods are in `voice`.
    pub(super) voice: voice::Voice,
    /// The desktop's notification server; without it, GPUI's notifications
    /// stand in.
    pub(super) desktop: Option<Desktop>,
    /// What a note sounds like, played here (D380).
    pub(in crate::gui) sounds: Sounds,
    /// What the tests' speaker was asked to play.
    #[cfg(test)]
    pub(in crate::gui) played: crate::gui::sound::Recorder,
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
    /// The agents' past conversations under the projects (S13).
    pub(super) conversations: projects::Conversations,
    /// The round trip to each host reached over the network (D289).
    pub(super) rtt: HashMap<HostId, rtt::Rtt>,
    /// First prompts of new worktrees' agents, waiting for them (D315).
    pub(super) prompts: crate::gui::worktrees::Prompts,
    /// The ports of other hosts forwarded here (D331).
    pub(in crate::gui) forwards: crate::gui::ports::Forwards,
    /// Whether a port here is free for a forward: `ports::free_here`, a
    /// stand-in in the tests, whose ports are the machine's.
    pub(in crate::gui) ports_free: std::rc::Rc<dyn Fn(u16) -> bool>,
    /// Every worktree of the projects' repositories, as each host last
    /// said (D332).
    pub(in crate::gui) worktrees: projects::Worktrees,
    /// The images projects are marked with, as far as they are here
    /// (D393), and how one is fetched.
    pub(in crate::gui) images: images::Images,
    pub(in crate::gui) fetch_image: images::Fetch,
    /// What the hosts said of those worktrees (D351).
    pub(in crate::gui) facts: facts::Facts,
    /// What the tray was told and what it asked (D411, D412).
    pub(super) tray: tray::TrayLink,
    /// What each window's Markdown preview was last asked to show (D449).
    pub(in crate::gui) previews: crate::gui::preview::Asked,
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
        let launch = Launch { cwd: launch_cwd, start_dir };
        let remote: RemoteBackend =
            Box::new(|name, dirs, encoding| Box::new(driver::Remote::new(name.to_string(), dirs, encoding)));
        let sounds = Sounds::of_system(dirs.home.as_deref());
        let fetch: images::Fetch = std::sync::Arc::new(images::fetch_with_curl);
        let wiring = Wiring { here: backend, remote, batch: BATCH, encoding, sounds, fetch };
        let shell = Self::new(dirs, settings, keymap, wiring, launch, cx);
        // Layer 2 of the tests watches no files: a watcher's thread would
        // wake the test scheduler from outside.
        shell.update(cx, |shell, cx| {
            shell.watch_config(cx);
            shell.connect_desktop(cx);
            shell.start_pings(cx);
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
        let Wiring { here: backend, remote: remote_backend, batch, encoding, sounds, fetch } = wiring;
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
                    drag: None,
                    accounts_page: Default::default(),
                },
                table: SessionTable::default(),
                views: HashMap::new(),
                notices: Vec::new(),
                told_ended: HashSet::new(),
                told_restarted: HashSet::new(),
                #[cfg(test)]
                said: Vec::new(),
                #[cfg(test)]
                informed: Vec::new(),
                launch,
                voice: voice::Voice::default(),
                desktop: None,
                sounds,
                #[cfg(test)]
                played: crate::gui::sound::Recorder::default(),
                settings_window: None,
                quitting: false,
                platform: molf_client::reach::platform_here(),
                asks: std::collections::VecDeque::new(),
                asked: None,
                _askpass: None,
                conversations: projects::Conversations::default(),
                rtt: HashMap::new(),
                prompts: Default::default(),
                forwards: Default::default(),
                ports_free: std::rc::Rc::new(crate::gui::ports::free_here),
                worktrees: Default::default(),
                images: Default::default(),
                fetch_image: fetch,
                facts: Default::default(),
                tray: Default::default(),
                previews: Default::default(),
            }
        });
        shell.update(cx, |shell, cx| shell._askpass = crate::gui::host::ask::listen(&shell.dirs.clone(), cx));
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
        let launch = Launch { cwd, start_dir };
        // No system sounds until a test names its own folders.
        let library = crate::gui::sound::Library::new(Vec::new(), dirs.home.clone());
        let recorder = crate::gui::sound::Recorder::default();
        let sounds = Sounds::new(library, Box::new(recorder.clone()));
        let wiring = Wiring {
            here: backend,
            remote,
            batch: Duration::ZERO,
            encoding: Encoding::MessagePack,
            sounds,
            fetch: images::tests::stand_in(),
        };
        let shell = Self::new(dirs, settings, keymap, wiring, launch, cx);
        shell.update(cx, |shell, _| shell.played = recorder);
        shell
    }

    /// The tests' system sounds: the folders in `library`, still heard only
    /// by the recorder.
    #[cfg(test)]
    pub(in crate::gui) fn sound_library_for_tests(&mut self, library: crate::gui::sound::Library) {
        self.sounds = Sounds::new(library, Box::new(self.played.clone()));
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

    /// `workspace::QuitAndStopSessions` (DM4): the daemon stops with every
    /// session, the window with it; and it is not started again by itself.
    pub fn quit_and_stop(&mut self, cx: &mut Context<Self>) {
        self.leave(cx);
        self.save(cx);
        self.flush();
        // Whatever the answer — even none, when the link is already down.
        // This machine's daemon: the others are not this window's to stop.
        self.request(LOCAL, Call::Shutdown, |_, _, cx| cx.quit());
    }

    /// The window process is going: no link tries anything any more.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        // The masters outlive the window: what it forwarded would hold its
        // ports here into the next run (D447).
        self.let_go_every_forward();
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
            // The chat of a session shown as one (D292).
            Update::Chat { session, reset, first, items, live } => {
                if let Some((view, _)) = self.views.get(&at(session)) {
                    view.update(cx, |view, cx| view.apply_chat(reset, first, items, live, cx));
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
                        self.notice_titled(title, t!("input-ended-body"), cx);
                    }
                    Some(_) => {}
                    None => self.fail(host, &error, cx),
                }
            }
            // Only the seat's holder is asked, and that is this machine's
            // window (A4); the link keeps what comes before its list.
            Update::OpenWindow { request_id, cwd } => {
                let request = molf_core::link::window::OpenRequest { request_id, cwd: cwd.map(PathBuf::from) };
                self.drive(host, molf_core::link::window::Event::OpenAsked(request), cx);
            }
            // A click in the tray (D412), passed on by this machine's
            // daemon: only the seat's holder hears it.
            Update::ShowInWindow { what } => {
                if host == LOCAL {
                    self.show_from_tray(what, cx);
                }
            }
            // The tray's own (D411): a window never asks for it.
            Update::TrayFeed(_) => {}
            // Stopped on purpose — from a window, the tray or `molf --stop` —
            // is molf switched off: every window closes with the daemon, the
            // layout written down for the next start (D105). Left open, a
            // window would only show terminals that are gone. Another
            // host's daemon stopping closes nothing here: its section
            // says so (spec/remote.md RM11).
            Update::ShuttingDown => self.drive(host, molf_core::link::window::Event::ShuttingDown, cx),
            // What `Subscribe` answered, a part at a time (D259). The
            // problems sit beside the configuration's, with the same badge;
            // each daemon says whether it recognises, and which one does is
            // chosen per dictation (D203). The extra keys are a phone's.
            Update::StateChanged(change) => {
                if let Some(restarted) = change.restarted {
                    self.take_restarted(host, &restarted, cx);
                }
                if let Some(accounts) = change.codex_accounts {
                    self.take_accounts(host, molf_proto::Provider::Codex, accounts, cx);
                }
                if let Some(accounts) = change.accounts {
                    self.take_accounts(host, molf_proto::Provider::Claude, accounts, cx);
                }
                let link = self.link_mut(host);
                if let Some(problems) = change.problems {
                    link.problems = problems;
                }
                if let Some(voice) = change.voice {
                    link.voice = voice;
                }
                if let Some(name) = change.name {
                    link.machine.name = name;
                }
                if let Some(integrations) = change.integrations {
                    link.integrations = integrations;
                }
                // The host's name and its account are the tray's too (D411).
                self.share_with_tray(cx);
                cx.notify();
            }
            // A phone came in through the pairing dialog or `molf --pair`
            // (MB4): said where the person is, whichever of the two it was.
            Update::DevicePaired { device } => self.notice(t!("device-paired", name = device.name), cx),
            Update::PairingClosed { id, reason } => self.pairing_closed(id, reason, cx),
            Update::DaemonSettings(state) => self.take_daemon_settings(host, state, cx),
            // A watched repository looks different (D300): `changes`.
            Update::GitStatus { session, state } => self.take_git_status(host, session, state, cx),
        }
    }

    /// The pairing window closed: the dialog that opened it hears why.
    fn pairing_closed(&mut self, id: u64, reason: PairingClosedReason, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::PairingClosed { id, reason });
    }

    /// A second `molf` handed its request over (A4): a new window with a
    /// terminal in its folder, or, without a folder, the last window raised.
    pub(in crate::gui) fn on_open_window(&mut self, request_id: String, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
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
