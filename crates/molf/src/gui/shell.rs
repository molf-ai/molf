//! The one owner of what the window process knows (A3), and the coordinator
//! of its parts: the configuration, a line to each computer's daemon, the
//! layout of every window, the table of sessions as the daemons last said
//! it, and one terminal view per session.
//!
//! Every change of the layout goes through [`Shell::apply`], which runs one
//! model operation and then brings the GPUI windows in line with the model —
//! opening the ones it gained, closing the ones it lost (`reconcile`). Nothing
//! else opens or closes a window, so "the tab is in two windows" has no place
//! to happen (F6 in the archive, D79).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures::StreamExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, Context, Entity, EventEmitter, Global, Subscription,
    WindowBounds, WindowOptions, point, px, size,
};
use molf_client::Client;
use molf_client::Order;
use molf_layout::{GroupId, Place, Tab, WindowId, Workspace};
use molf_platform::{
    Dirs,
    persist::{self, Loaded, Versioned, Writer},
};
use molf_proto::{
    Call, CallError, CallResult, DaemonProblem, DaemonSettingsState, Encoding, Machine, PairingClosedReason,
    RefusedReason, SessionInfo, SettingEdit, Spawn, Update, WirePath,
};
use molf_settings::{
    ApplyError, DaemonSettings, Edit, GuiSettings, Problem, Store,
    gui::{Bell, Mode, Sound},
};
use serde::{Deserialize, Serialize};

use super::{
    connection::Connection,
    folders::home_or_root,
    link::{self, Backend, Link, LinkEvent, RECONNECT_AFTER},
    look::{self, TerminalLook},
    notify::{self, Desktop},
    scale,
    settings::SettingsView,
    table::{Attention, Computer, HERE, Key, SessionTable, key, wire},
    terminal::{TerminalEvent, TerminalView},
    voice,
    window::WindowView,
};
use crate::t;

/// Which way a zoom key moves `appearance.zoom` (D159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    In,
    Out,
    Reset,
}

/// What is being dragged into the layout: a tab, or a row of the session list
/// — dropping a row is dropping its tab (S2). Carried by GPUI's drag and kept
/// here as well: a drop outside every window is seen by a mouse-up listener,
/// which GPUI does not hand the drag's value (W7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dragged {
    Tab(molf_layout::TabId),
    Session(Key),
}

/// Where the line to the daemon stands (PR7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Connected,
    /// Lost; the next attempt is on its way.
    Reconnecting,
    Failed(link::Failure),
    /// After a reconnect another window process holds the daemon's seat
    /// (A4): this one no longer hears of changes.
    SeatTaken,
    /// Connected, but the daemon did not send its list of sessions; the
    /// reason as words.
    NoSessionList(String),
    /// Another computer's daemon was stopped on purpose; it is not started
    /// again from here by itself (PR16).
    Stopped,
    /// Another computer cannot be served as it is: no server of this build
    /// there, or a daemon of another build (D202, D204). Waits for the
    /// person.
    Refused(link::Refusal),
    /// `ssh` was not let in — a refused key or password, a host key not
    /// trusted, a question answered no — with what `ssh` said last. Not
    /// tried again by itself: the next try would ask, or fail, the same
    /// way (D213).
    SignInFailed(link::Failure),
    /// This build's server is being put over there (D212): how much of it,
    /// and what the computer said before, should the copy fail.
    Installing {
        done: u8,
        missing: link::Refusal,
    },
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

/// `windows.json` (W12): the layout, nothing of any screen.
#[derive(Serialize, Deserialize)]
struct WindowsState {
    version: u32,
    /// The other computers by the numbers the layout's sessions carry, as
    /// this run numbered them: the next run numbers them anew and finds
    /// them by name.
    #[serde(default)]
    computers: BTreeMap<u16, String>,
    /// The person's order of the list, across computers (D210).
    #[serde(default)]
    order: Order<Key>,
    layout: Workspace,
}

impl Versioned for WindowsState {
    // Stays 1 until the first release (D209): a change of shape before it
    // sets the old file aside instead of reading it.
    const VERSION: u32 = 1;
}

/// The two files the window watches (C1).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigFile {
    Settings,
    Keymap,
}

/// The writer of `windows.json`. A failure is said in the window by `save`,
/// the next time the layout changes; the log hears of it as it happens, which
/// is the only place the last write at quit can be heard of at all — no
/// window is left to say it in.
fn layout_writer(clearance: persist::Clearance) -> Writer {
    Writer::reporting(clearance, |error| {
        if let Some(error) = error {
            tracing::error!("windows.json not written: {error}");
        }
    })
}

/// How often news from the daemon's thread is taken in, at most: forty deltas
/// of a build scrolling by are one repaint, not forty.
const BATCH: Duration = Duration::from_millis(4);

/// How long after another computer's line was lost — or could not be made —
/// the next attempt is made. Longer than this machine's: an ssh connection
/// costs a handshake, and an unreachable machine is usually away for a while.
const RECONNECT_REMOTE: Duration = Duration::from_secs(5);
/// After `QUICK_TRIES` quick tries, an unreachable computer is tried once a
/// minute (D222): a machine switched off for the day is not knocked on
/// every five seconds.
const RECONNECT_SLOW: Duration = Duration::from_secs(60);
pub const QUICK_TRIES: u32 = 3;

type Reply = Box<dyn FnOnce(&mut Shell, CallResult, &mut Context<Shell>)>;

/// A line's backend for another computer, by its name.
pub type RemoteBackend = Box<dyn Fn(&str, &Dirs, Encoding) -> Box<dyn Backend>>;

/// A change of `keymap.json`: the file's text, `None` when there is none,
/// and the layers as loaded, into the new text.
pub type KeymapChange =
    Arc<dyn Fn(Option<&str>, &molf_keymap::Loaded) -> Result<String, molf_keymap::edit::EditError> + Send + Sync>;

/// `settings.json`, `keymap.json` and what is wrong with them (C1–C4).
struct Config {
    settings: Store<GuiSettings>,
    keymap: molf_keymap::Keymap,
    /// What is wrong in the two files right now, with its place (C3).
    /// Replaced on every read, not accumulated; put into words when shown,
    /// so a change of language reaches them too.
    problems: Vec<Problem>,
    _watch: Option<molf_settings::Watch>,
    /// Edits of `settings.json` being written off this thread (A5), and the
    /// ones that wait for them: one write at a time, in order.
    writing: Option<Vec<Edit>>,
    queued: Vec<Edit>,
    /// The zoom last asked for while its write is still out: a held key
    /// repeats faster than the file comes back, and each press must step
    /// from the one before it, not from what the store still says (D159).
    zoom_asked: Option<f32>,
}

/// The line to one computer's daemon.
struct Line {
    /// The computer's name for `ssh`; `None` for this machine.
    name: Option<String>,
    link: Link,
    state: LinkState,
    /// Its daemon has voice input on (V8, `Update::Voice`).
    voice: bool,
    /// The daemon's machine, as its hello said (plan/remote.md, step 4).
    machine: Machine,
    /// Calls answered in order with the updates (`Link::request`).
    replies: HashMap<u64, Reply>,
    next_token: u64,
    /// What is wrong with the daemon's own files, as it last said: the
    /// whole set each time.
    problems: Vec<DaemonProblem>,
    /// Logged that the line went down before the seat was answered, since
    /// the last seat taken: a daemon that drops every connection would
    /// otherwise print a line per reconnect, once a second, for ever.
    told_register_lost: bool,
    /// Windows other `molf` asked for (A4) while this connection's list of
    /// sessions was still on its way: honoured once it is in.
    opens_waiting: Vec<(String, Option<PathBuf>)>,
    /// `daemon.json` as the daemon last said it (C13). Asked for when the
    /// settings window first opens on this connection, and kept up to date
    /// by the daemon from then on.
    daemon_settings: Option<DaemonView>,
    /// Counts the daemon's word on `daemon.json`: a page that asks the
    /// daemon more after a change can tell one happened.
    daemon_settings_revision: u64,
    settings_asked: bool,
    /// The daemon is being restarted from the settings window: its end is
    /// not the end of molf, and a new one is started (C13).
    restarting: bool,
    /// Attempts left at starting the next daemon after a restart. The old
    /// one holds its lock until its process is gone, and a new one started
    /// before that steps aside; a failed attempt is tried again.
    restart_tries: u8,
    /// Since when the computer has been out of reach, for "Offline since
    /// 14:02" on its page in the settings (D219).
    away_since: Option<std::time::SystemTime>,
    /// Why the computer could not be reached last time: `ssh`'s words or
    /// molf's own reason (D222).
    last_said: Option<link::Failure>,
    /// Failed tries in a row since it was last reached or asked for.
    tries: u32,
    /// Being tried from "Add a computer": not in `computers` until it
    /// answers, and not in the window's lists meanwhile (D221).
    trial: bool,
    /// The name given in "Add a computer", for its `daemon.json`: kept
    /// until a daemon there answers, since a computer that only needs molf
    /// is added before there is anyone to tell (D221).
    name_to_give: Option<String>,
    /// A daemon of another build with no sessions may still be replaced
    /// without a question (D223): only until this line first reaches a
    /// daemon, and only once, so two builds' windows cannot take turns
    /// replacing each other's.
    quiet_replace: bool,
}

impl Line {
    /// A line over `backend`, its news taken in by the shell, tagged with
    /// the computer it came from. Not connected yet.
    fn new(
        name: Option<String>,
        backend: Box<dyn Backend>,
        machine: Machine,
        batch: Duration,
        computer: Computer,
        cx: &mut Context<Shell>,
    ) -> Self {
        let (link, mut events) = Link::new(backend);
        // The one place a foreign thread's news enters GPUI (A5).
        cx.spawn(async move |this, cx| {
            while let Some(first) = events.next().await {
                let mut gathered = vec![first];
                while let Ok(next) = events.try_recv() {
                    gathered.push(next);
                }
                if this.update(cx, |shell: &mut Shell, cx| shell.on_link_events(computer, gathered, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(batch).await;
            }
        })
        .detach();
        Line {
            name,
            link,
            state: LinkState::Connecting,
            voice: false,
            machine,
            replies: HashMap::new(),
            next_token: 1,
            problems: Vec::new(),
            told_register_lost: false,
            opens_waiting: Vec::new(),
            daemon_settings: None,
            daemon_settings_revision: 0,
            settings_asked: false,
            restarting: false,
            restart_tries: 0,
            away_since: None,
            last_said: None,
            tries: 0,
            trial: false,
            name_to_give: None,
            quiet_replace: true,
        }
    }
}

/// `daemon.json`, typed.
pub struct DaemonView {
    pub settings: DaemonSettings,
}

/// The model of every window and the GPUI windows that draw it.
struct Layout {
    model: Workspace,
    /// Made when `windows.json` is first read, not before: an empty layout
    /// written ahead of the saved one would replace it. Stays `None` when the
    /// file could be neither read nor set aside (ST8) — and for a whole run
    /// without the daemon's list (`LinkState::NoSessionList`): the file is
    /// read only against that list, and a run that could not restore it has
    /// nothing to write but a layout without terminals over the saved one,
    /// which then waits for a run where the list comes.
    writer: Option<Writer>,
    /// The last write failed and that was said; said again only after one
    /// succeeds and another fails.
    write_failed: bool,
    windows: HashMap<WindowId, (AnyWindowHandle, Entity<WindowView>)>,
    drag: Option<Dragged>,
}

/// How this window process came to be (W12, A1).
struct Launch {
    restored: bool,
    /// `molf DIR`: a window with a terminal there once the daemon answers.
    cwd: Option<PathBuf>,
    /// Where `molf` was started: the first terminal opens here (W12).
    start_dir: PathBuf,
}

pub struct Shell {
    dirs: Dirs,
    config: Config,
    /// One per computer, this machine's first (`HERE`).
    lines: BTreeMap<Computer, Line>,
    /// The computer the settings window's Daemon pages are about (C13).
    settings_computer: Computer,
    /// How long news is gathered before it is taken in (`new`).
    batch: Duration,
    /// MessagePack or JSON, for every line (PR1).
    encoding: Encoding,
    /// The number the next computer gets; never given twice in a run, so a
    /// key never names a computer it did not name before.
    next_computer: Computer,
    /// How a line to another computer is made: `ssh` in the window, a
    /// stand-in in the tests (TS2).
    remote_backend: RemoteBackend,
    layout: Layout,
    table: SessionTable,
    views: HashMap<Key, (Entity<TerminalView>, Subscription)>,
    /// What to say, waiting for a window to say it in.
    notices: Vec<Notice>,
    /// Sessions whose end was already said, by run (D217).
    told_ended: HashSet<(Key, u32)>,
    /// Every problem said, headline first, for the tests to read.
    #[cfg(test)]
    pub(super) said: Vec<String>,
    launch: Launch,
    /// The one dictation there can be (V1); its methods are in `voice`.
    pub(super) voice: voice::Voice,
    /// The desktop's notification server; without it, GPUI's notifications
    /// stand in.
    desktop: Option<Desktop>,
    /// The settings window, while it is open (C13): one at a time.
    settings_window: Option<(AnyWindowHandle, Entity<SettingsView>)>,
    quitting: bool,
    /// Computers this run put a server on (D212): once, so a copy that
    /// does not serve does not loop.
    installed: HashSet<Computer>,
    /// What `uname -sm` says here, asked once.
    platform: Option<String>,
    /// `ssh`'s questions waiting for the person, the first one shown
    /// (D213), each with the computer whose try asked it. They live as
    /// long as that try: its end closes them (`end_try`).
    asks: std::collections::VecDeque<(Computer, super::ask::Pending)>,
    /// Computers whose question the person answered no in the try now
    /// running: the failure that follows is theirs, not the network's.
    said_no: HashSet<Computer>,
    /// Held for its socket: it goes with the process.
    _askpass: Option<super::ask::Listening>,
}

/// Something said in a window: a problem stays until dismissed, news goes
/// by itself.
enum Notice {
    Problem(String),
    Titled { title: String, text: String },
    Info(String),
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
    fn new(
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
            let line = Line::new(None, backend, molf_client::machine::local(&dirs), batch, HERE, cx);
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
        shell.update(cx, |shell, cx| shell._askpass = super::ask::listen(&shell.dirs.clone(), cx));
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
            shell.line(HERE).link.connect(true);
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

    // ── What the views read ─────────────────────────────────────────────

    pub fn dirs(&self) -> &Dirs {
        &self.dirs
    }

    fn line(&self, computer: Computer) -> &Line {
        // `HERE` is never taken out, and every other computer's line lives
        // as long as its sessions do: a key names a computer that has one.
        &self.lines[&computer]
    }

    /// The computer `ssh` knows by `name`, if the window has it.
    fn computer_named(&self, name: &str) -> Option<Computer> {
        self.lines.iter().find(|(_, line)| line.name.as_deref() == Some(name)).map(|(c, _)| *c)
    }

    fn line_mut(&mut self, computer: Computer) -> &mut Line {
        self.lines.get_mut(&computer).expect("a line for every computer a key names")
    }

    /// A computer's machine, as its daemon's hello said.
    pub fn machine_of(&self, computer: Computer) -> &Machine {
        &self.line(computer).machine
    }

    /// A daemon's home — what `~` means in its sessions' folders. Not the
    /// window's own: the two differ for a daemon on another machine.
    pub fn home_of(&self, computer: Computer) -> Option<&Path> {
        self.line(computer).machine.home.as_ref().map(|home| home.as_path())
    }

    /// Where a terminal opens when nothing better is known: the daemon's
    /// home, or the root, a folder that surely exists.
    fn home_or_root(&self, computer: Computer) -> PathBuf {
        self.home_of(computer).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"))
    }

    pub fn settings(&self) -> &GuiSettings {
        self.config.settings.settings()
    }

    pub fn keymap(&self) -> &molf_keymap::Keymap {
        &self.config.keymap
    }

    pub fn config_problems(&self) -> &[Problem] {
        &self.config.problems
    }

    /// What a computer's daemon says is wrong with its files.
    pub fn daemon_problems_of(&self, computer: Computer) -> &[DaemonProblem] {
        &self.line(computer).problems
    }

    pub fn model(&self) -> &Workspace {
        &self.layout.model
    }

    /// How the line to this machine's daemon stands: what the window says
    /// in its own status (PR7).
    pub fn link_state(&self) -> &LinkState {
        &self.line(HERE).state
    }

    pub fn link_state_of(&self, computer: Computer) -> &LinkState {
        &self.line(computer).state
    }

    /// What `ssh` said when it last could not reach `computer`, and how many
    /// tries in a row have failed (D222).
    pub fn unreachable(&self, computer: Computer) -> (Option<&link::Failure>, u32) {
        let line = self.line(computer);
        (line.last_said.as_ref(), line.tries)
    }

    /// Since when `computer` has been out of reach, while it is.
    pub fn away_since(&self, computer: Computer) -> Option<std::time::SystemTime> {
        self.line(computer).away_since
    }

    /// The computer the settings window's Daemon pages are about.
    pub fn settings_computer(&self) -> Computer {
        self.settings_computer
    }

    /// The Daemon pages turn to `computer`, and ask its daemon for its
    /// `daemon.json` if they have not yet on this connection.
    pub fn set_settings_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        if !self.lines.contains_key(&computer) || self.settings_computer == computer {
            return;
        }
        self.settings_computer = computer;
        if self.settings_window.is_some() {
            self.ask_daemon_settings();
        }
        cx.notify();
    }

    pub fn connected_to(&self, computer: Computer) -> bool {
        self.lines.get(&computer).is_some_and(|line| line.state == LinkState::Connected)
    }

    /// Every session, computer by computer, each in its daemon's order (S3).
    pub fn sessions(&self) -> Vec<(Key, &SessionInfo)> {
        self.table.all()
    }

    /// One computer's sessions, in its daemon's order.
    pub fn sessions_of(&self, computer: Computer) -> &[SessionInfo] {
        self.table.of(computer)
    }

    pub fn session(&self, key: Key) -> Option<&SessionInfo> {
        self.table.get(key)
    }

    /// Every session, the most recently looked at first (S6).
    pub fn sessions_by_recency(&self) -> Vec<(Key, &SessionInfo)> {
        self.table.by_recency()
    }

    /// A bell rang in this session since its tab was last looked at (T10).
    pub fn bell(&self, session: Key) -> bool {
        self.table.bell(session)
    }

    pub fn view(&self, session: Key) -> Option<&Entity<TerminalView>> {
        self.views.get(&session).map(|(view, _)| view)
    }

    pub fn handle(&self, window: WindowId) -> Option<AnyWindowHandle> {
        self.layout.windows.get(&window).map(|(handle, _)| *handle)
    }

    pub fn drag(&self) -> Option<Dragged> {
        self.layout.drag
    }

    /// A drag began; kept where a release outside every window can find it.
    pub fn begin_drag(&mut self, dragged: Dragged) {
        self.layout.drag = Some(dragged);
    }

    pub fn take_drag(&mut self) -> Option<Dragged> {
        self.layout.drag.take()
    }

    #[cfg(test)]
    pub fn quitting(&self) -> bool {
        self.quitting
    }

    pub fn look(&self, cx: &App) -> TerminalLook {
        let settings = self.settings();
        look::terminal_look(&settings.terminal, settings.appearance.zoom.get(), cx)
    }

    // ── Configuration (C2–C4) ───────────────────────────────────────────

    /// One watch of the directory, not of the inodes: an editor that saves
    /// through a rename is still seen, and a deleted file is the defaults.
    /// It starts from the revisions the two files were read at, so a save in
    /// between arrives as a change like any other.
    fn watch_config(&mut self, cx: &mut Context<Self>) {
        let (sender, mut events) = futures::channel::mpsc::unbounded();
        let files = vec![
            (ConfigFile::Settings, self.dirs.settings_file(), self.config.settings.snapshot().revision),
            (ConfigFile::Keymap, self.dirs.keymap_file(), self.config.keymap.revision()),
        ];
        let started = molf_settings::Watch::start(files, molf_settings::watch::DEBOUNCE, move |file, content| {
            let _ = sender.unbounded_send((file, content));
        });
        match started {
            Ok(watch) => self.config._watch = Some(watch),
            Err(error) => tracing::warn!("settings are not watched: {error}"),
        }
        cx.spawn(async move |this, cx| {
            while let Some((file, content)) = events.next().await {
                let changed = this.update(cx, |shell: &mut Shell, cx| {
                    let changed = match file {
                        ConfigFile::Settings => shell.config.settings.ingest(content),
                        ConfigFile::Keymap => shell.config.keymap.ingest(content),
                    };
                    if changed {
                        shell.apply_config(file == ConfigFile::Settings, cx);
                    }
                });
                if changed.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Keys, theme, fonts and language from what the files say now. A broken
    /// file keeps its last good values (C3); the problem is shown with its
    /// place.
    fn apply_config(&mut self, appearance_changed: bool, cx: &mut Context<Self>) {
        let config = &mut self.config;
        let refused = molf_keymap::install(cx, config.keymap.loaded());
        config.problems = config
            .settings
            .snapshot()
            .problems
            .iter()
            .chain(&config.keymap.loaded().problems)
            .cloned()
            .chain(refused)
            .collect();
        if appearance_changed {
            crate::i18n::select(&self.settings().appearance.language);
            self.apply_appearance(cx);
        }
        self.follow_computers(cx);
        cx.notify();
    }

    // ── Computers (D201) ────────────────────────────────────────────────

    /// A line for every computer `computers` names and none for one it no
    /// longer does. A computer taken out takes its sessions out of the
    /// window — their tabs, their rows — and nothing else: they run on.
    fn follow_computers(&mut self, cx: &mut Context<Self>) {
        let mut wanted: Vec<String> = Vec::new();
        for name in &self.settings().computers {
            let name = name.trim().to_string();
            if !name.is_empty() && !wanted.contains(&name) {
                wanted.push(name);
            }
        }
        let gone: Vec<Computer> = self
            .lines
            .iter()
            .filter(|(_, line)| !line.trial && line.name.as_ref().is_some_and(|name| !wanted.contains(name)))
            .map(|(c, _)| *c)
            .collect();
        for computer in gone {
            self.drop_computer(computer, cx);
        }
        for name in wanted {
            if self.computer_named(&name).is_some() {
                continue;
            }
            let computer = self.next_computer;
            self.next_computer += 1;
            let backend = (self.remote_backend)(&name, &self.dirs, self.encoding);
            let line = Line::new(Some(name.clone()), backend, link::unknown(&name), self.batch, computer, cx);
            line.link.connect(true);
            self.lines.insert(computer, line);
        }
    }

    fn drop_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        let _ = self.end_try(computer);
        // Its line goes first: nothing it still says is taken in.
        self.lines.remove(&computer);
        cx.global_mut::<Connection>().set(computer, None);
        self.table.drop_computer(computer);
        self.views.retain(|key, _| key.computer != computer);
        if self.settings_computer == computer {
            self.settings_computer = HERE;
        }
        // Before the list has come, the layout is not this run's yet.
        if self.launch.restored {
            let mine: Vec<Key> = self.layout.model.sessions().into_iter().filter(|s| s.computer == computer).collect();
            self.apply(cx, |ws| {
                for session in mine {
                    ws.remove_session(session);
                }
            });
        }
    }

    /// Every computer the window has, this machine first.
    /// Whose daemon recognises a dictation into a session of `near`
    /// (D203): the one `voice.host` names, when it is on the line and has
    /// voice on; without a name, `near` when it has, else the first
    /// computer that has. `None`: nobody would.
    pub fn voice_host(&self, near: Option<Computer>) -> Option<Computer> {
        let ready = |c: &Computer| self.lines.get(c).is_some_and(|l| l.voice && l.state == LinkState::Connected);
        if let Some(name) = self.settings().voice.host.as_deref() {
            return self.computers().into_iter().find(|c| self.computer_key(*c) == name).filter(ready);
        }
        near.filter(ready).or_else(|| self.computers().into_iter().find(ready))
    }

    /// Whether this machine's server runs where `refusal` says one is
    /// missing: the same system on the same processor (D212).
    fn can_install(&self, refusal: &link::Refusal) -> bool {
        matches!(refusal, link::Refusal::ServerMissing { platform, .. } if self.platform.as_ref() == Some(platform))
    }

    /// `ssh` asks (D213): shown in the window in front, after any question
    /// before it.
    /// A question from a computer that is not being tried — taken out, or
    /// its try already over, an `ssh` killed by the next one asking late —
    /// is answered no at once: nobody waits for that answer.
    pub(super) fn on_ask(&mut self, pending: super::ask::Pending, cx: &mut Context<Self>) {
        let trying = |line: &Line| {
            matches!(line.state, LinkState::Connecting | LinkState::Reconnecting | LinkState::Installing { .. })
        };
        let Some(computer) = self.computer_named(&pending.computer).filter(|c| trying(self.line(*c))) else {
            tracing::debug!(computer = %pending.computer, "ssh asks for a try that is over");
            return pending.answer(None);
        };
        self.asks.push_back((computer, pending));
        self.asking_changed(computer);
        cx.notify();
    }

    /// The question the window shows now.
    pub fn ask(&self) -> Option<&super::ask::Pending> {
        self.asks.front().map(|(_, pending)| pending)
    }

    /// The person answered question `id`; `None` is no.
    pub fn answer_ask(&mut self, id: u64, answer: Option<String>, cx: &mut Context<Self>) {
        let Some(at) = self.asks.iter().position(|(_, p)| p.id == id) else { return };
        let Some((computer, pending)) = self.asks.remove(at) else { return };
        if answer.is_none() {
            self.said_no.insert(computer);
        }
        pending.answer(answer);
        self.asking_changed(computer);
        cx.notify();
    }

    /// A try at `computer` is over — it answered, failed, was refused, a
    /// new one replaced it, or the computer was taken out: its questions
    /// close, and a no said in it is forgotten. Whether a question closed.
    fn end_try(&mut self, computer: Computer) -> bool {
        self.said_no.remove(&computer);
        let (gone, kept): (std::collections::VecDeque<_>, std::collections::VecDeque<_>) =
            std::mem::take(&mut self.asks).into_iter().partition(|(c, _)| *c == computer);
        self.asks = kept;
        if gone.is_empty() {
            return false;
        }
        for (_, pending) in gone {
            pending.answer(None);
        }
        self.asking_changed(computer);
        true
    }

    /// The line's wait for its first word pauses while a person is
    /// answering for it (`Backend::asking`).
    fn asking_changed(&self, computer: Computer) {
        if let Some(line) = self.lines.get(&computer) {
            line.link.asking(self.asks.iter().any(|(c, _)| *c == computer));
        }
    }

    /// Whether `computer` is on the line and recognises speech: a
    /// dictation could go there (D203).
    pub fn hears(&self, computer: Computer) -> bool {
        self.lines.get(&computer).is_some_and(|l| l.voice && l.state == LinkState::Connected)
    }

    pub fn computers(&self) -> Vec<Computer> {
        self.lines.iter().filter(|(_, line)| !line.trial).map(|(c, _)| *c).collect()
    }

    /// "Add a computer" (D221): a line to `host` that is not in `computers`
    /// yet. `None` when the window already has it.
    pub fn try_computer(&mut self, host: String, cx: &mut Context<Self>) -> Option<Computer> {
        let host = host.trim().to_string();
        if host.is_empty() || self.computer_named(&host).is_some() {
            return None;
        }
        let computer = self.next_computer;
        self.next_computer += 1;
        let backend = (self.remote_backend)(&host, &self.dirs, self.encoding);
        let mut line = Line::new(Some(host.clone()), backend, link::unknown(&host), self.batch, computer, cx);
        line.trial = true;
        line.link.connect(true);
        self.lines.insert(computer, line);
        cx.notify();
        Some(computer)
    }

    /// How a computer being tried stands, while it is one.
    pub fn trial_state(&self, computer: Computer) -> Option<&LinkState> {
        self.lines.get(&computer).filter(|line| line.trial).map(|line| &line.state)
    }

    /// The computer tried answered: into `computers` — in the place of
    /// `replacing`, when it is a new way to reach that one — and, with a
    /// `name`, so called in its own `daemon.json` (D218, D221).
    pub fn adopt_trial(
        &mut self,
        computer: Computer,
        name: Option<String>,
        replacing: Option<Computer>,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = self.lines.get_mut(&computer).filter(|line| line.trial) else { return };
        line.trial = false;
        let Some(host) = line.name.clone() else { return };
        let mut list = self.settings().computers.clone();
        match replacing.and_then(|old| self.lines.get(&old)).and_then(|line| line.name.clone()) {
            Some(old) => {
                for entry in &mut list {
                    if entry.trim() == old {
                        *entry = host.clone();
                    }
                }
                let mut edits = vec![Edit::set(&["computers"], list)];
                if self.settings().voice.host.as_deref() == Some(old.as_str()) {
                    edits.push(Edit::set(&["voice", "host"], host.clone()));
                }
                if let Some(old) = replacing {
                    self.drop_computer(old, cx);
                }
                self.edit_settings(edits, cx);
            }
            None => {
                list.push(host);
                self.edit_settings(vec![Edit::set(&["computers"], list)], cx);
            }
        }
        if let Some(name) = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            self.line_mut(computer).name_to_give = Some(name);
            if self.connected_to(computer) {
                self.give_name(computer);
            }
        }
        cx.notify();
    }

    /// The name given in "Add a computer" goes to the daemon there.
    fn give_name(&mut self, computer: Computer) {
        let Some(name) = self.line_mut(computer).name_to_give.take() else { return };
        let edit = SettingEdit { path: vec!["name".into()], value: Some(serde_json::json!(name)) };
        self.request(computer, Call::EditDaemonSettings { edits: vec![edit] }, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(computer, &error, cx);
            }
        });
    }

    /// The person gave up on a computer being tried: its line goes.
    pub fn drop_trial(&mut self, computer: Computer, cx: &mut Context<Self>) {
        if self.lines.get(&computer).is_some_and(|line| line.trial) {
            self.drop_computer(computer, cx);
            cx.notify();
        }
    }

    /// What a computer is called (D218): the name its daemon gives itself,
    /// the same in every window and on every phone; before its hello, the
    /// name it is known by.
    pub fn computer_name(&self, computer: Computer) -> String {
        let named = &self.machine_of(computer).name;
        if named.is_empty() { self.computer_key(computer) } else { named.clone() }
    }

    /// What a computer is known by in this window's files — `computers`,
    /// `voice.host`, `windows.json`: the name `ssh` knows it under, this
    /// machine's host name. A rename does not change it.
    pub fn computer_key(&self, computer: Computer) -> String {
        match &self.line(computer).name {
            Some(name) => name.clone(),
            None => self.machine_of(computer).host.clone(),
        }
    }

    /// "Remove" in a computer's menu: out of `computers`, which takes it out
    /// of the window.
    pub fn remove_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        let Some(name) = self.line(computer).name.clone() else { return };
        let left: Vec<String> = self.settings().computers.iter().filter(|n| n.trim() != name).cloned().collect();
        self.edit_settings(vec![Edit::set(&["computers"], left)], cx);
    }

    /// Retry from a computer's section, after a missing server was put in
    /// place; with `replace`, a daemon of another build there is stopped
    /// for this build's (D204).
    pub fn retry_computer(&mut self, computer: Computer, replace: bool, cx: &mut Context<Self>) {
        if !self.lines.contains_key(&computer) {
            return;
        }
        // The try this one replaces kills its `ssh`: what that one asked
        // goes with it.
        let _ = self.end_try(computer);
        let Some(line) = self.lines.get_mut(&computer) else { return };
        if replace {
            line.link.replace_next();
        }
        line.state = LinkState::Connecting;
        // Asked for: quick tries again (D222).
        line.tries = 0;
        line.link.connect(true);
        cx.notify();
    }

    /// The theme for the mode the desktop is in now, and its colours into
    /// every terminal (T11): the palette belongs to whoever is watching.
    pub fn apply_appearance(&mut self, cx: &mut Context<Self>) {
        let appearance = cx.window_appearance();
        crate::themes::apply(&self.settings().appearance, appearance, cx);
        let look = self.look(cx);
        for (view, _) in self.views.values() {
            view.update(cx, |view, cx| {
                view.set_look(look.clone(), cx);
                view.send_colors(cx);
            });
        }
        cx.refresh_windows();
    }

    /// Choosing a theme is an edit of `settings.json` like any other (C12):
    /// written through the syntax tree, so the person's comments stay; the
    /// mode follows, so the chosen theme is the one shown.
    pub fn select_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((_, mode)) = crate::themes::available(cx).into_iter().find(|(n, _)| n.as_ref() == name) else {
            return;
        };
        let (key, mode) = if mode.is_dark() { ("dark", Mode::Dark) } else { ("light", Mode::Light) };
        self.edit_settings(vec![Edit::set(&["appearance", key], name), Edit::set(&["appearance", "mode"], mode)], cx);
    }

    pub fn select_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.edit_settings(vec![Edit::set(&["appearance", "mode"], mode)], cx);
    }

    /// An edit of `settings.json` like the theme (C12), not a state of the
    /// window: the value survives a restart, reaches every window through
    /// the watch, and the settings window shows it (D159). Reset removes the
    /// key, so the file says nothing about a zoom nobody chose.
    pub fn zoom(&mut self, step: Zoom, cx: &mut Context<Self>) {
        let current = self.config.zoom_asked.unwrap_or_else(|| self.settings().appearance.zoom.get());
        let (next, edit) = match step {
            Zoom::In => {
                let next = scale::zoom_in(current);
                (next, Edit::set(&["appearance", "zoom"], next))
            }
            Zoom::Out => {
                let next = scale::zoom_out(current);
                (next, Edit::set(&["appearance", "zoom"], next))
            }
            Zoom::Reset => (1.0, Edit::remove(&["appearance", "zoom"])),
        };
        self.config.zoom_asked = Some(next);
        self.edit_settings(vec![edit], cx);
    }

    /// Written off this thread (A5), one write at a time: edits made while
    /// one is out go into the next, against what that one left.
    pub fn edit_settings(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) {
        self.config.queued.extend(edits);
        if self.config.writing.is_none() {
            self.write_settings(false, cx);
        }
    }

    fn write_settings(&mut self, retry: bool, cx: &mut Context<Self>) {
        let edits = match (retry, self.config.writing.take()) {
            (true, Some(edits)) => edits,
            _ => std::mem::take(&mut self.config.queued),
        };
        if edits.is_empty() {
            return;
        }
        let job = self.config.settings.edit(self.config.settings.snapshot().revision, edits.clone());
        self.config.writing = Some(edits);
        let written = cx.background_executor().spawn(async move { job.run() });
        cx.spawn(async move |this, cx| {
            let written = written.await;
            let _ = this.update(cx, |shell, cx| {
                match shell.config.settings.settle(written).map(|_| ()) {
                    // Tried once more: a save — ours a moment ago, or an
                    // editor's — that the watch has not delivered yet makes
                    // the first attempt a conflict. The store has taken the
                    // new content in by now, and these edits set values
                    // outright, so they mean the same against it.
                    Err(ApplyError::Conflict(_)) if !retry => return shell.write_settings(true, cx),
                    // Not saved is never shown as saved.
                    Err(error) => shell.notice(super::problems::not_saved(&error), cx),
                    Ok(()) => {}
                }
                shell.config.writing = None;
                if shell.config.queued.is_empty() {
                    shell.config.zoom_asked = None;
                }
                // Even a refused edit may have brought the store up to date.
                shell.apply_config(true, cx);
                shell.write_settings(false, cx);
            });
        })
        .detach();
    }

    /// A change of `keymap.json` from the settings window (C13): `change`
    /// makes the new text from the file as it is and the layers as loaded.
    /// Off this thread (A5), against the revision the keymap was read at; a
    /// save the watch has not delivered yet is taken in and the change made
    /// again over it, once.
    pub fn edit_keymap(&mut self, change: KeymapChange, cx: &mut Context<Self>) {
        self.write_keymap(change, false, cx);
    }

    fn write_keymap(&mut self, change: KeymapChange, retry: bool, cx: &mut Context<Self>) {
        let path = self.config.keymap.path().to_path_buf();
        let expected = self.config.keymap.revision();
        let loaded = self.config.keymap.loaded().clone();
        let job = change.clone();
        let written = cx
            .background_executor()
            .spawn(async move { molf_settings::replace(&path, expected, |current| job(current, &loaded)) });
        cx.spawn(async move |this, cx| {
            let written = written.await;
            let _ = this.update(cx, |shell, cx| match written {
                Ok(content) => {
                    if shell.config.keymap.ingest(content) {
                        shell.apply_config(false, cx);
                    }
                }
                Err(molf_settings::ReplaceError::Conflict(content)) => {
                    if shell.config.keymap.ingest(content) {
                        shell.apply_config(false, cx);
                    }
                    if !retry {
                        shell.write_keymap(change, true, cx);
                    }
                }
                Err(molf_settings::ReplaceError::Rejected(error)) => {
                    let reason = match error {
                        molf_keymap::edit::EditError::Syntax(detail) => t!("settings-keymap-broken", detail = detail),
                        molf_keymap::edit::EditError::NotAKeymap => t!("settings-keymap-not-a-keymap"),
                    };
                    shell.notice(t!("settings-not-saved", reason = reason), cx);
                }
                Err(molf_settings::ReplaceError::Io(error)) => {
                    shell.notice(t!("settings-not-saved", reason = error.to_string()), cx)
                }
            });
        })
        .detach();
    }

    /// `settings::OpenFile` and the two others (C5): the file in a new tab,
    /// in the person's editor; without one, in the desktop's handler. The
    /// file is `computer`'s: the window's own two are this machine's, the
    /// daemon's is its machine's, and only an editor in a session there can
    /// open it — the desktop's handler cannot reach another machine.
    pub fn open_config_file(&mut self, computer: Computer, path: PathBuf, window: WindowId, cx: &mut Context<Self>) {
        // An empty variable is as good as none: `VISUAL=` must not hide `EDITOR`.
        let set = |name: &str| std::env::var(name).ok().filter(|e| !e.trim().is_empty());
        let editor = set("VISUAL").or_else(|| set("EDITOR"));
        let editor = match editor {
            Some(editor) => editor,
            None if computer == HERE => return cx.open_with_system(&path),
            // What a terminal there opens a file in when nobody said.
            None => "${VISUAL:-${EDITOR:-vi}}".to_string(),
        };
        if self.layout.model.window(window).is_none() {
            return;
        }
        let folder = path.parent().map(PathBuf::from).unwrap_or_else(|| self.home_or_root(computer));
        if computer == HERE {
            let _ = std::fs::create_dir_all(&folder);
        }
        // The editor may be a command with arguments of its own; the shell
        // takes it apart the way the person wrote it.
        let command = format!("{editor} {}", shell_quote(&path.display().to_string()));
        let program = (Some("/bin/sh".into()), vec!["-c".into(), command]);
        self.spawn(computer, folder, program, Place::Window(window), cx);
    }

    // ── The settings window (C13) ───────────────────────────────────────

    pub fn settings_window(&self) -> Option<(AnyWindowHandle, Entity<SettingsView>)> {
        self.settings_window.clone()
    }

    pub(super) fn set_settings_window(&mut self, window: Option<(AnyWindowHandle, Entity<SettingsView>)>) {
        self.settings_window = window;
    }

    /// `daemon.json` as the daemon said it; `None` before it has, or without
    /// a daemon.
    pub fn daemon_settings_of(&self, computer: Computer) -> Option<&DaemonView> {
        self.line(computer).daemon_settings.as_ref()
    }

    pub fn daemon_settings_revision_of(&self, computer: Computer) -> u64 {
        self.line(computer).daemon_settings_revision
    }

    /// Once per connection: the answer, and every change after it.
    pub fn ask_daemon_settings(&mut self) {
        let computer = self.settings_computer;
        if !self.connected_to(computer) || self.line(computer).settings_asked {
            return;
        }
        self.line_mut(computer).settings_asked = true;
        self.request(computer, Call::SubscribeDaemonSettings, move |shell, result, cx| match result {
            CallResult::DaemonSettings(state) => shell.take_daemon_settings(computer, state, cx),
            CallResult::Error(error) => shell.fail(computer, &error, cx),
            _ => {}
        });
    }

    fn take_daemon_settings(&mut self, computer: Computer, state: DaemonSettingsState, cx: &mut Context<Self>) {
        match serde_json::from_value::<DaemonSettings>(state.values) {
            Ok(settings) => {
                let line = self.line_mut(computer);
                line.daemon_settings = Some(DaemonView { settings });
                line.daemon_settings_revision += 1;
            }
            // One build with the daemon (D99): a shape this side cannot read
            // is a defect, said in the log rather than to the person.
            Err(error) => tracing::error!("daemon.json values unreadable: {error}"),
        }
        cx.notify();
    }

    /// Changes of `daemon.json`, written by the daemon (C13). A refusal is
    /// said; what is on screen follows the daemon's word either way.
    pub fn edit_daemon(&mut self, edits: Vec<SettingEdit>, cx: &mut Context<Self>) {
        if !self.connected_to(self.settings_computer) {
            return self.notice(t!("settings-daemon-away"), cx);
        }
        self.request(self.settings_computer, Call::EditDaemonSettings { edits }, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.notice(t!("settings-not-saved", reason = crate::errors::describe(&error)), cx);
            }
        });
    }

    /// "Send test notification": one note now, the way an agent's would
    /// come, with the sound the settings say.
    pub fn test_notification(&mut self, cx: &mut Context<Self>) {
        let note = notify::Note {
            title: t!("notify-test-title"),
            status: t!("notify-test-body"),
            folder: self.home_of(HERE).map(|_| "~".to_string()).unwrap_or_default(),
            quiet: self.settings().agent.sound == Sound::None,
        };
        if let Some(desktop) = &self.desktop {
            desktop.show(TEST_NOTE, note);
            return;
        }
        let Some((handle, _)) = self.settings_window.clone() else { return };
        let _ = handle.update(cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            let note = gpui_kit::component::notification::Notification::info(note.body())
                .title(note.title)
                .in_app_and_system();
            window.push_notification(note, cx);
        });
    }

    /// "Restart the daemon": it stops with every session, and this window
    /// starts the next one rather than leaving with it (C13).
    pub fn restart_daemon(&mut self, cx: &mut Context<Self>) {
        let computer = self.settings_computer;
        if !self.connected_to(computer) {
            return;
        }
        let line = self.line_mut(computer);
        line.restarting = true;
        line.restart_tries = 10;
        self.save(cx);
        self.flush();
        self.request(computer, Call::Shutdown, |_, _, _| {});
    }

    /// "Stop every session" of the settings window's computer: each one, by
    /// the process on the row now.
    pub fn stop_all(&mut self, cx: &mut Context<Self>) {
        let computer = self.settings_computer;
        let all: Vec<(Key, u32)> =
            self.sessions_of(computer).iter().map(|s| (key(computer, s.id), s.incarnation)).collect();
        for (session, incarnation) in all {
            self.stop_incarnation(session, incarnation, cx);
        }
    }

    // ── The layout ──────────────────────────────────────────────────────

    /// Run one model operation, then — if it changed anything — bring the
    /// windows in line with it and write the layout down. An operation that
    /// changed nothing (a session with no tab gone, a tab selected again) is
    /// not news for the windows.
    pub fn apply<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace) -> R) -> R {
        let (revision, active) = (self.layout.model.revision(), self.layout.model.active_window());
        let result = f(&mut self.layout.model);
        // Wherever a tab went, and however the list moved meanwhile, every
        // strip shows its sessions in the list's order (D123).
        let table = &self.table;
        self.layout.model.follow_order(|s| table.position(s));
        // A broken invariant is a defect of the model, not of the person;
        // the tests are where it is caught, and a release build does not
        // walk the whole layout on every move of a border.
        #[cfg(debug_assertions)]
        if let Err(broken) = self.layout.model.check() {
            panic!("the layout broke an invariant: {broken}");
        }
        // Another window in front is no change of any layout, but it is of
        // what the person looks at: recency and "seen" follow it (S6, S10).
        let changed = self.layout.model.revision() != revision;
        if changed || self.layout.model.active_window() != active {
            self.after_layout_change(changed, cx);
        }
        result
    }

    /// Where a window is now: written down for the next start (W12), and no
    /// more — it changes no layout, so no window is told.
    pub fn set_bounds(&mut self, window: WindowId, bounds: molf_layout::Bounds, cx: &mut Context<Self>) {
        let moved = self.layout.model.window(window).is_some_and(|w| w.bounds != Some(bounds));
        if moved && self.layout.model.set_bounds(window, bounds).is_ok() {
            self.save(cx);
        }
    }

    /// Something dropped at `place` (W5, S2): into a group, beside it, or
    /// into a window. Where it stands in the strip is the list's to say.
    pub fn drop_at(&mut self, dragged: Dragged, place: Place, cx: &mut Context<Self>) {
        match dragged {
            Dragged::Tab(tab) => {
                let _ = self.apply(cx, |ws| ws.move_tab(tab, place));
            }
            Dragged::Session(session) => self.show_at(session, place, cx),
        }
    }

    /// Something let go in a gap of a strip: before its `index`-th tab, past
    /// the end after the last one, or with `on_line` on the line between the
    /// sections (D123). A strip is the list laid on its side, so the gap is
    /// a place in the list — that of the tab it was dropped before, in that
    /// tab's section; after the last tab, in its section; on the line, last
    /// among the pinned — and the drop is the row's move there. The session
    /// joins the group at the same time.
    pub fn drop_in_strip(
        &mut self,
        dragged: Dragged,
        group: GroupId,
        index: usize,
        on_line: bool,
        cx: &mut Context<Self>,
    ) {
        let slot = self.slot(dragged, group, index, on_line);
        self.drop_at(dragged, Place::Group { group, index: Some(index) }, cx);
        if let Some((session, at, pinned)) = slot {
            self.reorder(session, at, pinned, cx);
        }
    }

    /// The place in the list a gap of a strip stands for, before anything
    /// moves: the session, its index once it is taken out, and its section.
    /// `None` when there is nothing to move against — the list's tab, a
    /// tab dropped on itself, a strip with no other session.
    fn slot(&self, dragged: Dragged, group: GroupId, index: usize, on_line: bool) -> Option<(Key, usize, bool)> {
        let model = &self.layout.model;
        let moving = match dragged {
            Dragged::Tab(tab) => model.tab(tab)?.session()?,
            Dragged::Session(session) => session,
        };
        if !self.table.contains(moving) {
            return None;
        }
        let tabs = model.windows().iter().find_map(|w| w.group(group))?.tabs();
        let index = index.min(tabs.len());
        if !on_line && tabs.get(index).and_then(Tab::session) == Some(moving) {
            return None;
        }
        let others = |range: &[Tab]| -> Vec<Key> {
            range.iter().filter_map(Tab::session).filter(|s| *s != moving && self.table.contains(*s)).collect()
        };
        let (neighbour, after) = match others(&tabs[index..]).first() {
            Some(right) => (*right, false),
            None => (*others(&tabs[..index]).last()?, true),
        };
        let pinned = on_line || self.table.get(neighbour)?.pinned;
        let at = self.rank_without(moving, neighbour)?;
        Some((moving, if after { at + 1 } else { at }, pinned))
    }

    /// Where `of` stands in the list once `taken` is taken out: the index
    /// a move counts with.
    fn rank_without(&self, taken: Key, of: Key) -> Option<usize> {
        self.table.all().iter().filter(|(k, _)| *k != taken).position(|(k, _)| *k == of)
    }

    /// `MoveTabLeft` / `MoveTabRight` (D123): the selected tab steps past
    /// its neighbour in the strip, which is a step past it in the list. The
    /// line between the sections is a step of its own: a neighbour on the
    /// other side of it is not passed, the tab only crosses the line and
    /// stands at that end of the other section. At the end of the strip it
    /// stays; the list's tab does not move.
    pub fn shift_tab(&mut self, window: WindowId, delta: isize, cx: &mut Context<Self>) {
        let Some(group) = self.layout.model.window(window).map(molf_layout::Window::active) else { return };
        let tabs = group.tabs();
        let at = group.selected_index();
        let Some(moving) = tabs.get(at).and_then(Tab::session) else { return };
        let mine = |tab: &Tab| tab.session().filter(|s| self.table.contains(*s));
        let neighbour =
            if delta > 0 { tabs[at + 1..].iter().find_map(mine) } else { tabs[..at].iter().rev().find_map(mine) };
        let Some(neighbour) = neighbour else { return };
        let (Some(from), Some(to)) = (self.table.get(moving), self.table.get(neighbour)) else { return };
        let (pinned, same_side) = (to.pinned, from.pinned == to.pinned);
        let Some(rank) = self.rank_without(moving, neighbour) else { return };
        let after = (delta > 0) == same_side;
        self.reorder(moving, if after { rank + 1 } else { rank }, pinned, cx);
    }

    /// The keyboard into the terminal of `window`, even out of the list; with
    /// the list itself the active tab, the terminal last looked at there.
    pub fn focus_terminal(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let model = &self.layout.model;
        let on_list = model.selected_tab(window).and_then(|t| model.tab(t)).is_some_and(|t| t.is_list());
        if on_list && let Some(tab) = model.first_shown_in(window, self.table.recent().iter().copied()) {
            self.apply(cx, |ws| ws.select(tab)).ok();
        }
        cx.emit(ShellEvent::FocusTerminal(window));
    }

    /// Whether the person is looking at this session: its tab is the selected
    /// one of the active group of the active window (S10). Shown in a second,
    /// inactive group is not looking.
    pub fn in_front(&self, session: Key) -> bool {
        self.layout.model.front_session() == Some(session)
    }

    /// Looked at for real: on view in the window that has the desktop's focus
    /// (S10, S11). Another molf window in front does not count.
    fn in_front_focused(&self, session: Key, cx: &App) -> bool {
        self.in_front(session)
            && self.handle(self.layout.model.active_window()).is_some_and(|handle| cx.active_window() == Some(handle))
    }

    /// "Finished" and "waiting" hold until the person has seen the session
    /// (S10): it is on view in the focused window, or they typed into it.
    pub fn mark_seen_if_looked_at(&mut self, cx: &mut Context<Self>) {
        let looked_at: Vec<Key> = self.table.unseen().into_iter().filter(|id| self.in_front_focused(*id, cx)).collect();
        for session in looked_at {
            self.mark_seen(session, cx);
        }
    }

    fn mark_seen(&mut self, session: Key, cx: &mut Context<Self>) {
        if self.connected_to(session.computer) && self.table.ask_seen(session) {
            self.call(session.computer, Call::MarkSeen { session: wire(session) }, cx);
        }
    }

    /// One system notification per transition into "waiting" or "finished"
    /// (S11), unless the person is looking at that very session. The mark in
    /// the list and on the tab stays whether or not the desktop shows it.
    fn notify_attention(&mut self, session: Key, attention: Attention, cx: &mut Context<Self>) {
        let Some(info) = self.session(session) else { return };
        if self.in_front_focused(session, cx) {
            return;
        }
        let note = notify::Note {
            title: info.name.clone(),
            status: match attention {
                Attention::Waiting => t!("notify-waiting"),
                Attention::Done => t!("notify-done"),
            },
            folder: info.cwd.display_from(self.home_of(session.computer)),
            quiet: self.settings().agent.sound == Sound::None,
        };
        if let Some(desktop) = &self.desktop {
            desktop.show(session, note);
            return;
        }
        let Some(handle) = self.handle(self.layout.model.active_window()) else { return };
        let _ = handle.update(cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            let note = gpui_kit::component::notification::Notification::info(note.body())
                .title(note.title)
                .in_app_and_system()
                .on_click(move |_, _, cx| later(cx, move |shell, cx| shell.open_from_note(session, cx)));
            window.push_notification(note, cx);
        });
    }

    /// The notification's session shown, by its id: one that ended meanwhile
    /// opens nothing.
    fn open_from_note(&mut self, session: Key, cx: &mut Context<Self>) {
        if self.session(session).is_some() {
            let window = self.window_of_session(session).unwrap_or(self.layout.model.active_window());
            self.reveal(session, window, cx);
        }
    }

    /// A session's notification stays while it still says something: its
    /// agent waits or has finished, and the person has not looked.
    fn retract_stale_note(&self, session: Key) {
        let Some(desktop) = &self.desktop else { return };
        let current = self.session(session).and_then(|s| s.agent.as_ref()).is_some_and(|agent| {
            !agent.seen && matches!(agent.state, molf_proto::AgentState::Waiting | molf_proto::AgentState::Done)
        });
        if !current {
            desktop.retract(session);
        }
    }

    /// The desktop's clicks come from its own thread; they enter GPUI here.
    fn connect_desktop(&mut self, cx: &mut Context<Self>) {
        let (sender, mut clicks) = futures::channel::mpsc::unbounded();
        self.desktop = Desktop::connect(move |session| {
            let _ = sender.unbounded_send(session);
        });
        cx.spawn(async move |this, cx| {
            while let Some(session) = clicks.next().await {
                if this.update(cx, |shell: &mut Shell, cx| shell.open_from_note(session, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn after_layout_change(&mut self, layout_changed: bool, cx: &mut Context<Self>) {
        // The session on view is the most recent one (S6), and its tab loses
        // its bell dot (T10).
        if let Some(session) = self.layout.model.front_session() {
            self.table.touch(session);
            self.table.silence(session);
        }
        self.mark_seen_if_looked_at(cx);
        self.save(cx);
        if layout_changed {
            cx.emit(ShellEvent::LayoutChanged);
        }
        cx.notify();
        // Outside the shell's update: a window opening draws at once, and its
        // view reads the shell.
        cx.defer(reconcile);
    }

    /// The layout to its writer, which serialises it on its own thread (A5).
    /// A failed write is said once, not on every change after it.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(writer) = &self.layout.writer else { return };
        let failure = writer.last_error();
        let computers = self.lines.iter().filter_map(|(c, line)| Some((*c, line.name.clone()?))).collect();
        writer.save_owned(WindowsState {
            version: WindowsState::VERSION,
            computers,
            order: self.table.order().clone(),
            layout: self.layout.model.clone(),
        });
        match failure {
            Some(reason) if !self.layout.write_failed => {
                self.layout.write_failed = true;
                self.notice(t!("state-not-saved", reason = reason), cx);
            }
            Some(_) => {}
            None => self.layout.write_failed = false,
        }
    }

    /// The edge the session list goes to when it is shown (`sidebar.side`).
    pub fn list_edge(&self) -> molf_layout::ListEdge {
        match self.settings().sidebar.side {
            molf_settings::gui::Side::Left => molf_layout::ListEdge::Left,
            molf_settings::gui::Side::Right => molf_layout::ListEdge::Right,
        }
    }

    /// The window a session's tab is in, or `None` when it is hidden.
    pub fn window_of_session(&self, session: Key) -> Option<WindowId> {
        self.layout.model.window_of(session)
    }

    /// The computer a new terminal of `window` goes to (D201): the one its
    /// active tab is on, this machine from an empty window.
    pub fn computer_for(&self, window: WindowId) -> Computer {
        self.layout.model.selected_session(window).map_or(HERE, |session| session.computer)
    }

    /// The folder a new terminal opens in, from where the person is (S5):
    /// the active tab's live folder, or home from an empty window.
    pub fn cwd_for(&self, window: WindowId) -> PathBuf {
        let computer = self.computer_for(window);
        self.layout
            .model
            .selected_session(window)
            .and_then(|session| self.session(session))
            // Not checked here: the folder is on the daemon's machine, and
            // the daemon refuses one that is gone (DM9, S5).
            .map(|info| info.cwd.as_path().to_path_buf())
            .unwrap_or_else(|| self.home_or_root(computer))
    }

    /// A new session on `computer` in `cwd`, shown at `place` once its
    /// daemon has it.
    pub fn spawn_at(&mut self, computer: Computer, cwd: PathBuf, place: Place, cx: &mut Context<Self>) {
        self.spawn(computer, cwd, (None, Vec::new()), place, cx);
    }

    fn spawn(
        &mut self,
        computer: Computer,
        cwd: PathBuf,
        (program, args): (Option<String>, Vec<String>),
        place: Place,
        cx: &mut Context<Self>,
    ) {
        if !self.connected_to(computer) {
            return;
        }
        let look = self.look(cx);
        let request = Spawn {
            cwd: WirePath::new(cwd),
            program,
            args,
            cols: 80,
            rows: 24,
            name: None,
            colors: Some((look.colors.foreground, look.colors.background)),
            palette: Some(look.colors.palette),
        };
        // Answered in its place among the updates: a session that ends at
        // once is removed after it was shown, never shown after it was
        // removed.
        self.request(computer, Call::Spawn(request), move |shell, result, cx| match result {
            CallResult::Spawned { session } => shell.show_spawned(computer, session, place, cx),
            CallResult::Error(error) => shell.fail(computer, &error, cx),
            _ => {}
        });
    }

    fn show_spawned(&mut self, computer: Computer, info: SessionInfo, place: Place, cx: &mut Context<Self>) {
        let id = key(computer, info.id);
        if !self.upsert_listed(computer, info, cx) {
            return;
        }
        // The place was chosen when the terminal was asked for; the group may
        // be gone by the time it arrives, and then it goes where the person
        // is now.
        let place = self.layout.model.still_valid(place);
        self.show_at(id, place, cx);
    }

    /// Show a session at `place`: a new tab if it has none, or its tab moved
    /// there if it has one.
    pub fn show_at(&mut self, session: Key, place: Place, cx: &mut Context<Self>) {
        self.ensure_view(session, cx);
        let id = session;
        self.apply(cx, |ws| match ws.tab_of(id) {
            Some(tab) => ws.move_tab(tab, place).map(|_| tab),
            None => ws.open(id, place),
        })
        .ok();
    }

    /// Bring a session into view (S2): select it where it is open; a hidden
    /// one opens in the active group of `window`. Either way the window that
    /// holds it then comes to the front — a click on a notification comes
    /// from outside molf, and a session shown behind other windows is not
    /// shown.
    pub fn reveal(&mut self, session: Key, window: WindowId, cx: &mut Context<Self>) {
        let id = session;
        match self.layout.model.tab_of(id) {
            Some(tab) => {
                self.apply(cx, |ws| ws.select(tab)).ok();
            }
            None => self.show_at(session, Place::Window(window), cx),
        }
        if let Some((window, _)) = self.layout.model.tab_of(id).and_then(|tab| self.layout.model.find_tab(tab))
            && let Some(handle) = self.handle(window)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    fn ensure_view(&mut self, session: Key, cx: &mut Context<Self>) {
        if self.views.contains_key(&session) {
            return;
        }
        let Some(info) = self.session(session).cloned() else { return };
        let look = self.look(cx);
        let view = cx.new(|cx| TerminalView::new(session.computer, info, look, cx));
        // Kept with the view, so it goes when the view goes.
        let subscription =
            cx.subscribe(&view, move |shell, _, event: &TerminalEvent, cx| shell.on_terminal_event(session, event, cx));
        self.views.insert(session, (view, subscription));
    }

    fn on_terminal_event(&mut self, session: Key, event: &TerminalEvent, cx: &mut Context<Self>) {
        match event {
            // Typing into it is looking at it (S10).
            TerminalEvent::Typed => self.mark_seen(session, cx),
            TerminalEvent::Reconnect => self.retry_computer(session.computer, false, cx),
            TerminalEvent::Problem(text) => self.notice(text.clone(), cx),
        }
    }

    // ── The list (S2) ───────────────────────────────────────────────────

    /// A name of the person's; `None` gives the automatic one back (S4).
    pub fn rename(&mut self, session: Key, name: Option<String>, cx: &mut Context<Self>) {
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.call(session.computer, Call::Rename { session: wire(session), name }, cx);
    }

    /// The row put at `index` of the list — counted once it is taken out
    /// — into the section `pinned` names (S3, D115). The place is this
    /// window's (D210) and goes into `windows.json`; a pin is the session's,
    /// and its daemon is told. A row that changed sides takes its tab along
    /// in the strip.
    pub fn reorder(&mut self, session: Key, index: usize, pinned: bool, cx: &mut Context<Self>) {
        let was = self.session(session).map(|s| s.pinned);
        if self.table.move_to(session, index, pinned) {
            if was != Some(pinned) {
                self.call(session.computer, Call::SetPinned { session: wire(session), pinned }, cx);
            }
            self.apply(cx, |_| ());
            // The order is in `windows.json`, though no layout changed.
            self.save(cx);
            cx.notify();
        }
    }

    /// Pinned: to the end of the pinned rows; unpinned: to the head of the
    /// others (D115). The place is the window's order (`Order::pin`); the
    /// daemon is told only the flag.
    pub fn set_pinned(&mut self, session: Key, pinned: bool, cx: &mut Context<Self>) {
        if self.session(session).is_some_and(|s| s.pinned != pinned) && self.table.set_pinned(session, pinned) {
            self.call(session.computer, Call::SetPinned { session: wire(session), pinned }, cx);
            self.apply(cx, |_| ());
            self.save(cx);
            cx.notify();
        }
    }

    pub fn toggle_pin(&mut self, session: Key, cx: &mut Context<Self>) {
        if let Some(pinned) = self.session(session).map(|s| s.pinned) {
            self.set_pinned(session, !pinned, cx);
        }
    }

    /// Closing a tab (D115). The list's tab and a pinned session's are
    /// hidden; any other session ends — at once when only a shell at its
    /// prompt goes with it, after a question otherwise. The daemon checks,
    /// not the window: it is the one that knows what runs, at the moment it
    /// would end it. Without the daemon nothing can end, and the tab is
    /// only hidden.
    pub fn close_tab(&mut self, tab: molf_layout::TabId, cx: &mut Context<Self>) {
        let target = self
            .layout
            .model
            .tab(tab)
            .and_then(|t| t.session())
            .filter(|s| self.connected_to(s.computer))
            .and_then(|s| Some((s, self.session(s)?)))
            .filter(|(_, info)| !info.pinned)
            .map(|(s, info)| (s, info.incarnation));
        let Some((session, incarnation)) = target else {
            self.apply(cx, |ws| drop(ws.close_tab(tab)));
            return;
        };
        // Off in the settings, the tab closes whatever runs in it.
        let if_idle = self.settings().terminal.confirm_close;
        let call = Call::Kill { session: wire(session), incarnation, if_idle };
        self.request(session.computer, call, move |shell, result, cx| {
            let CallResult::Error(error) = result else { return };
            let program = error
                .details
                .as_ref()
                .and_then(|d| d.program.as_deref().map(str::to_string))
                .filter(|_| error.reason() == Some(RefusedReason::ProgramRunning));
            match program {
                Some(program) => shell.ask_close(session, incarnation, program, cx),
                None => shell.fail(session.computer, &error, cx),
            }
        });
    }

    /// The question of a close that would end a program (D115), in the
    /// window that shows the session.
    fn ask_close(&mut self, session: Key, incarnation: u32, program: String, cx: &mut Context<Self>) {
        let Some(name) = self.session(session).map(|s| s.name.clone()) else { return };
        let window = self.window_of_session(session).unwrap_or(self.layout.model.active_window());
        let Some(handle) = self.handle(window) else { return };
        // Outside the shell's update: the dialog reads the shell as it draws.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                super::sessions::confirm_close(session, incarnation, name, program, window, cx)
            });
        });
    }

    /// "Pin & hide" from that question: the session stays, out of sight.
    pub fn pin_and_hide(&mut self, session: Key, cx: &mut Context<Self>) {
        self.set_pinned(session, true, cx);
        self.apply(cx, |ws| ws.tab_of(session).map(|tab| ws.close_tab(tab)));
    }

    /// Where a row is in the list.
    pub fn position(&self, session: Key) -> Option<usize> {
        self.table.position(session)
    }

    /// The list's pinned rows are its first this many (D115).
    pub fn pinned_count(&self) -> usize {
        self.table.pinned_count()
    }

    /// Stop: the process ends and the session leaves the list (S2, DM10).
    /// The question about a living agent is the list's to ask, before this.
    pub fn stop(&mut self, session: Key, cx: &mut Context<Self>) {
        // A Stop names the process the row showed; a row already gone has
        // none left to name.
        let Some(incarnation) = self.session(session).map(|s| s.incarnation) else { return };
        self.stop_incarnation(session, incarnation, cx);
    }

    /// Stop exactly this process: a question answered after the shell was
    /// replaced does not end the new one.
    pub fn stop_incarnation(&mut self, session: Key, incarnation: u32, cx: &mut Context<Self>) {
        self.call(session.computer, Call::Kill { session: wire(session), incarnation, if_idle: false }, cx);
    }

    /// "Open in new window": the session's tab, wherever it was or wasn't,
    /// in a window of its own.
    pub fn open_in_new_window(&mut self, session: Key, cx: &mut Context<Self>) {
        self.show_at(session, Place::NewWindow { bounds: None }, cx);
    }

    /// Whether ending this session ends an agent too: then Stop asks first.
    pub fn agent_alive(&self, session: Key) -> bool {
        self.session(session).is_some_and(|s| s.agent.is_some())
    }

    // ── The line ────────────────────────────────────────────────────────

    /// A call to `computer`'s daemon whose answer is handled in its place
    /// among that daemon's updates (A5). Without a connection the answer is
    /// "not connected", at once.
    pub fn request(
        &mut self,
        computer: Computer,
        call: Call,
        on_reply: impl FnOnce(&mut Shell, CallResult, &mut Context<Shell>) + 'static,
    ) {
        let Some(line) = self.lines.get_mut(&computer) else { return };
        let token = line.next_token;
        line.next_token += 1;
        line.replies.insert(token, Box::new(on_reply));
        line.link.request(call, token);
    }

    /// A call whose only answer of interest is a refusal, which is said.
    /// Without a connection nothing is sent: the window already shows that
    /// nothing can be (W28).
    fn call(&mut self, computer: Computer, call: Call, _: &mut Context<Self>) {
        if !self.connected_to(computer) {
            return;
        }
        self.request(computer, call, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(computer, &error, cx);
            }
        });
    }

    /// A problem, said in the active window; kept until there is one.
    pub fn notice(&mut self, text: String, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.said.push(text.clone());
        self.notices.push(Notice::Problem(text));
        // Outside the shell's update: showing it updates a window.
        cx.defer(show_notices);
    }

    /// A problem with a headline: what, and below it what it means.
    pub fn notice_titled(&mut self, title: String, text: String, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.said.push(format!("{title} / {text}"));
        self.notices.push(Notice::Titled { title, text });
        cx.defer(show_notices);
    }

    /// A call to `computer` was refused: said with the computer's name when
    /// it is not this one, and logged with the daemon's own words — "That
    /// did not work." alone says neither what nor where (D217).
    pub fn fail(&mut self, computer: Computer, error: &CallError, cx: &mut Context<Self>) {
        let host = (computer != HERE).then(|| self.computer_name(computer));
        tracing::warn!(computer, host = host.as_deref().unwrap_or("here"), "refused: {error}");
        // Another computer off the line has its own row at the foot of the
        // session list saying so; a notice on top would say it twice.
        if computer != HERE && !self.connected_to(computer) {
            return;
        }
        self.notice(crate::errors::describe_on(error, host.as_deref()), cx);
    }

    /// News that needs no answer, said in the active window and gone by
    /// itself.
    pub fn inform(&mut self, text: String, cx: &mut Context<Self>) {
        self.notices.push(Notice::Info(text));
        cx.defer(show_notices);
    }

    pub fn active_window(&self) -> WindowId {
        self.layout.model.active_window()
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

    #[cfg(test)]
    pub(super) fn flush_for_tests(&self) {
        self.flush();
    }

    fn flush(&self) {
        if let Some(writer) = &self.layout.writer {
            writer.flush();
        }
    }

    fn on_link_events(&mut self, computer: Computer, batch: Vec<LinkEvent>, cx: &mut Context<Self>) {
        for event in batch {
            // A computer taken out of the window while its news was on the
            // way: nothing of it is wanted any more.
            if !self.lines.contains_key(&computer) {
                return;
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
                    self.on_connected(computer, client, cx)
                }
                LinkEvent::Failed(_) if self.line(computer).restart_tries > 0 => {
                    self.line_mut(computer).restart_tries -= 1;
                    self.line_mut(computer).state = LinkState::Reconnecting;
                    self.connect_later(computer, RECONNECT_AFTER, cx);
                }
                LinkEvent::Failed(reason) => {
                    // The reason is a diagnostic; the sentence is ours.
                    tracing::warn!(computer, "daemon: {reason}");
                    if computer == HERE {
                        self.line_mut(computer).state = LinkState::Failed(reason);
                        self.show_first_window(cx);
                    } else if said_no || sign_in_refused(&reason) {
                        self.line_mut(computer).state = LinkState::SignInFailed(reason);
                    } else if self.line(computer).trial {
                        // Tried from "Add a computer": what ssh said is the
                        // answer, and nothing is tried again behind it.
                        self.line_mut(computer).state = LinkState::Failed(reason);
                    } else {
                        // Unreachable is a state that passes: the machine
                        // wakes, the network comes back (plan/remote.md) —
                        // quickly at first, then once a minute (D222).
                        let line = self.line_mut(computer);
                        line.last_said = Some(reason);
                        line.tries += 1;
                        line.state = LinkState::Reconnecting;
                        line.away_since.get_or_insert_with(std::time::SystemTime::now);
                        let wait = if line.tries < QUICK_TRIES { RECONNECT_REMOTE } else { RECONNECT_SLOW };
                        self.connect_later(computer, wait, cx);
                    }
                    cx.notify();
                }
                // Missing over there, and this machine's server would run
                // there: it is put there, once a run, rather than asked
                // for (D212).
                LinkEvent::Refused(refusal @ link::Refusal::ServerMissing { .. })
                    if computer != HERE && self.installed.insert(computer) && self.can_install(&refusal) =>
                {
                    let link::Refusal::ServerMissing { path, .. } = &refusal else { unreachable!() };
                    tracing::info!(computer, "putting this build's molf-server at {path}");
                    self.line(computer).link.install(path.clone());
                    self.line_mut(computer).state = LinkState::Installing { done: 0, missing: refusal };
                    cx.notify();
                }
                LinkEvent::Installing { sent, size } => {
                    if let LinkState::Installing { done, .. } = &mut self.line_mut(computer).state {
                        *done = (sent * 100 / size.max(1)).min(100) as u8;
                    }
                    cx.notify();
                }
                LinkEvent::Installed(outcome) => {
                    let line = self.line_mut(computer);
                    let LinkState::Installing { missing, .. } = &line.state else { continue };
                    match outcome {
                        Ok(()) => {
                            line.state = LinkState::Connecting;
                            line.link.connect(true);
                        }
                        Err(reason) => {
                            tracing::warn!(computer, "molf-server not put there: {reason}");
                            line.state = LinkState::Refused(missing.clone());
                        }
                    }
                    cx.notify();
                }
                // A daemon of another build with no sessions, before this
                // line first reached a daemon — here as the window starts,
                // or on another computer: nothing of the person's goes with
                // it, so it is replaced without a question and the start
                // goes on — the terminal `molf DIR` asked for included
                // (D223).
                LinkEvent::Refused(link::Refusal::OtherBuild { sessions: Some(0), .. })
                    if self.line(computer).quiet_replace =>
                {
                    tracing::info!(computer, "a daemon of another build with no sessions: replaced");
                    self.line_mut(computer).quiet_replace = false;
                    self.retry_computer(computer, true, cx);
                }
                LinkEvent::Refused(refusal) => {
                    tracing::warn!(computer, "refused: {refusal:?}");
                    self.line_mut(computer).state = LinkState::Refused(refusal);
                    // This machine's: there is no window yet to ask in, and
                    // what is asked is said at the foot of the list (D211),
                    // so the window opens with its list showing.
                    if computer == HERE {
                        if let Some(window) = self.layout.model.windows().first().map(|w| w.id) {
                            let edge = self.list_edge();
                            let _ = self.apply(cx, |ws| ws.show_list(window, edge));
                        }
                        self.show_first_window(cx);
                    }
                    cx.notify();
                }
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

    /// Another attempt at `computer`'s line after `wait`, unless something
    /// else has happened to it meanwhile.
    fn connect_later(&self, computer: Computer, wait: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |shell, _| {
                if let Some(line) = shell.lines.get(&computer)
                    && line.state == LinkState::Reconnecting
                {
                    line.link.connect(true);
                }
            });
        })
        .detach();
    }

    fn on_connected(&mut self, computer: Computer, client: Option<Arc<Client>>, cx: &mut Context<Self>) {
        cx.global_mut::<Connection>().set(computer, client);
        self.line_mut(computer).restart_tries = 0;
        self.line_mut(computer).away_since = None;
        self.line_mut(computer).last_said = None;
        self.line_mut(computer).tries = 0;
        if computer != HERE {
            self.give_name(computer);
            // A window on another machine takes no seat there (D206): the
            // list at once.
            return self.subscribe(computer);
        }
        // The seat first (A4): of two window processes started at the same
        // moment, one keeps the windows and the other hands its request over
        // and leaves.
        self.request(HERE, Call::RegisterGui, |shell, result, cx| shell.on_registered(result, cx));
    }

    fn on_registered(&mut self, result: CallResult, cx: &mut Context<Self>) {
        match result {
            CallResult::Ok => self.line_mut(HERE).told_register_lost = false,
            // Only the daemon's own refusal means another process holds the
            // seat. Any other failure is the line itself going down, and its
            // `Closed` — before or after this answer — brings the reconnect;
            // reading it as a lost seat would stop the reconnecting for good.
            CallResult::Error(error) if error.reason() != Some(RefusedReason::GuiAlreadyRegistered) => {
                if !std::mem::replace(&mut self.line_mut(HERE).told_register_lost, true) {
                    // What ended the line is known to the daemon, not here:
                    // it dropped the connection, and its log says why.
                    tracing::warn!(
                        "daemon: the line went down before the seat was answered ({}); reconnecting. See {}",
                        error.message.as_deref().unwrap_or("no reason given"),
                        self.dirs().daemon_log().display()
                    );
                }
                return;
            }
            _ => return self.on_seat_taken(cx),
        }
        self.subscribe(HERE);
    }

    /// The list and what follows it. Answered in order with the updates:
    /// nothing that follows the snapshot is taken in before it.
    fn subscribe(&mut self, computer: Computer) {
        self.request(computer, Call::SubscribeSessions, move |shell, result, cx| {
            let reason = match result {
                CallResult::Sessions { sessions } => {
                    shell.on_snapshot(computer, sessions, cx);
                    return shell.open_waiting(cx);
                }
                CallResult::Error(error) => crate::errors::describe(&error),
                _ => t!("error-unsupported"),
            };
            shell.line_mut(computer).state = LinkState::NoSessionList(reason);
            if computer == HERE {
                shell.show_first_window(cx);
                shell.open_waiting(cx);
            }
            cx.notify();
        });
    }

    fn on_seat_taken(&mut self, cx: &mut Context<Self>) {
        if self.launch.restored {
            // Lost the seat while away: another window process has it now,
            // and this one would no longer hear of anything.
            self.line_mut(HERE).state = LinkState::SeatTaken;
            cx.notify();
        } else {
            let request =
                Call::OpenWindow { request_id: request_id(), cwd: self.launch.cwd.clone().map(WirePath::new) };
            // Whatever comes back, this process is done: a lost answer is
            // not asked again.
            self.request(HERE, request, |_, _, cx| cx.quit());
        }
    }

    /// A consistent picture of one daemon, and from here on only what
    /// follows it.
    fn on_snapshot(&mut self, computer: Computer, sessions: Vec<SessionInfo>, cx: &mut Context<Self>) {
        self.table.replace(computer, sessions);
        let line = self.line_mut(computer);
        line.state = LinkState::Connected;
        line.quiet_replace = false;
        if self.settings_window.is_some() && computer == self.settings_computer {
            self.ask_daemon_settings();
        }
        if computer == HERE && !self.launch.restored {
            self.restore(cx);
        } else if self.launch.restored {
            // A computer heard from for the first time this run kept the
            // tabs the saved layout gave it until now; those of sessions it
            // no longer has go, as after any reconnect.
            self.reconcile_after_reconnect(computer, cx);
        }
        cx.notify();
    }

    /// W12: the saved layout, minus the sessions this machine's daemon no
    /// longer has; another computer's tabs wait for its own list (it may be
    /// slow, or away). No file — one window with one terminal where `molf`
    /// was started.
    fn restore(&mut self, cx: &mut Context<Self>) {
        self.launch.restored = true;
        let path = self.dirs.windows_state_file();
        let saved = match persist::load::<WindowsState>(&path) {
            Loaded::Ok(state, clearance) => {
                self.layout.writer = Some(layout_writer(clearance));
                Some(state)
            }
            Loaded::Absent(clearance) => {
                self.layout.writer = Some(layout_writer(clearance));
                None
            }
            // Kept aside as evidence and said, and the start is a fresh one:
            // never a silent overwrite.
            Loaded::SetAside { kept_as, reason, clearance } => {
                self.layout.writer = Some(layout_writer(clearance));
                self.notice(t!("state-unusable", path = kept_as.display().to_string(), reason = reason), cx);
                None
            }
            // Neither read nor moved: it stays, and this run saves nothing
            // over it.
            Loaded::Kept { reason } => {
                self.notice(t!("state-untouchable", path = path.display().to_string(), reason = reason), cx);
                None
            }
        };
        // A file that breaks the layout's invariants is refused by reading
        // it, and set aside above like any other unusable file.
        let fresh = match saved {
            Some(state) => {
                // The file names computers by the numbers of the run that
                // wrote it; this run's numbers are found by name.
                let numbers: HashMap<u16, Computer> = state
                    .computers
                    .iter()
                    .filter_map(|(saved, name)| Some((*saved, self.computer_named(name)?)))
                    .chain([(HERE, HERE)])
                    .collect();
                let renumber = |s: &Key| numbers.get(&s.computer).map(|c| Key::new(*c, s.id));
                self.table.set_order(Order::new(state.order.keys().iter().filter_map(renumber).collect()));
                let mut layout = state.layout;
                layout.renumber_sessions(|s| numbers.get(&s.computer).map(|c| Key::new(*c, s.id)));
                let table = &self.table;
                self.layout.model = layout.restore(|s| s.computer != HERE || table.contains(s));
                // Written down in an order the list may have left since.
                self.layout.model.follow_order(|s| table.position(s));
                false
            }
            None => true,
        };
        for tab in self.layout.model.sessions() {
            self.ensure_view(tab, cx);
        }
        self.after_layout_change(true, cx);
        let window = self.layout.model.windows()[0].id;
        if fresh {
            // The first window shows its session list; the moved-out ones
            // start without (W8).
            let edge = self.list_edge();
            self.apply(cx, |ws| ws.show_list(window, edge)).ok();
        }
        // A new daemon starts with no sessions (DM13): the windows written
        // down keep their places, and the one left gets a shell rather than
        // stand empty.
        if fresh || self.layout.model.sessions().is_empty() {
            self.spawn_at(HERE, self.launch.start_dir.clone(), Place::Window(window), cx);
        }
        if let Some(dir) = self.launch.cwd.take() {
            self.spawn_at(HERE, dir, Place::NewWindow { bounds: None }, cx);
        }
    }

    /// Without a daemon there is still a window, saying why.
    fn show_first_window(&mut self, cx: &mut Context<Self>) {
        if self.layout.windows.is_empty() {
            cx.defer(reconcile);
        }
    }

    fn on_closed(&mut self, computer: Computer, intended: bool, cx: &mut Context<Self>) {
        cx.global_mut::<Connection>().set(computer, None);
        let line = self.line_mut(computer);
        // Said by a daemon that is gone; the next one says its own.
        line.problems.clear();
        line.settings_asked = false;
        // A restart: the daemon's end was asked for, and the next one is
        // started as after a crash.
        let intended = intended && !std::mem::take(&mut line.restarting);
        for (_, (view, _)) in self.views.iter().filter(|(k, _)| k.computer == computer) {
            view.update(cx, |view, cx| view.connection_changed(false, cx));
        }
        if self.quitting {
            return;
        }
        if intended && computer == HERE {
            // Normally `ShuttingDown` has already closed everything; this is
            // the same end for a daemon whose last words were lost.
            self.quit(cx);
        } else if intended {
            // Stopped over there on purpose: not started again from here
            // behind the person's back (PR16).
            self.line_mut(computer).state = LinkState::Stopped;
        } else {
            self.line_mut(computer).state = LinkState::Reconnecting;
            self.line_mut(computer).away_since.get_or_insert_with(std::time::SystemTime::now);
            let wait = if computer == HERE { RECONNECT_AFTER } else { RECONNECT_REMOTE };
            self.connect_later(computer, wait, cx);
        }
        cx.notify();
    }

    /// After a reconnect every subscription is made again. Sessions the daemon
    /// no longer has lose their tabs; a new run means new processes, which the
    /// views learn from the incarnations in the snapshot (PR7).
    fn reconcile_after_reconnect(&mut self, computer: Computer, cx: &mut Context<Self>) {
        let table = &self.table;
        let gone: Vec<Key> = self
            .layout
            .model
            .sessions()
            .into_iter()
            .filter(|s| s.computer == computer && !table.contains(*s))
            .collect();
        self.views.retain(|id, _| id.computer != computer || table.contains(*id));
        let emptied = !gone.is_empty();
        self.apply(cx, |ws| {
            for session in gone {
                ws.remove_session(session);
            }
        });
        // A new daemon here starts with no sessions (DM13): a window it left
        // with no terminal gets a shell, as at a start. One the person had
        // emptied themselves stays empty.
        if computer == HERE && emptied && self.layout.model.sessions().is_empty() {
            let window = self.layout.model.active_window();
            self.spawn_at(HERE, self.launch.start_dir.clone(), Place::Window(window), cx);
        }
        for tab in self.layout.model.sessions().into_iter().filter(|s| s.computer == computer) {
            self.ensure_view(tab, cx);
        }
        let look = self.look(cx);
        for (id, (view, _)) in self.views.iter().filter(|(k, _)| k.computer == computer) {
            let info = self.table.get(*id).cloned();
            view.update(cx, |view, cx| {
                if let Some(info) = info {
                    view.set_info(info, cx);
                }
                view.set_look(look.clone(), cx);
                view.connection_changed(true, cx);
            });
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
                        let title = if computer == HERE {
                            t!("input-ended", name = name.as_str())
                        } else {
                            let host = self.computer_name(computer);
                            t!("input-ended-on", name = name.as_str(), host = host.as_str())
                        };
                        self.notice_titled(title, t!("input-ended-body"), cx);
                    }
                    Some(_) => {}
                    None => self.fail(computer, &error, cx),
                }
            }
            // Only the seat's holder is asked, and that is this machine's
            // window (A4).
            Update::OpenWindow { request_id, cwd } if computer == HERE => {
                let cwd = cwd.map(PathBuf::from);
                // The seat is taken before the list of sessions is asked
                // for, so another `molf` can hand its request over in
                // between. Honoured now it would open a window into a
                // layout not yet restored, or be dropped for want of a
                // connection — and the other process waits for the answer
                // for ever.
                if matches!(self.line(HERE).state, LinkState::Connecting | LinkState::Reconnecting) {
                    self.line_mut(HERE).opens_waiting.push((request_id, cwd));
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
            // says so (plan/remote.md).
            Update::ShuttingDown if self.line(computer).restarting => {}
            Update::ShuttingDown if computer == HERE => self.quit(cx),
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

    fn upsert(&mut self, computer: Computer, session: SessionInfo, cx: &mut Context<Self>) {
        let id = key(computer, session.id);
        let flipped = self.session(id).is_some_and(|before| before.pinned != session.pinned);
        let attention = self.table.upsert(computer, session.clone(), self.settings().agent.notify);
        if let Some(attention) = attention {
            self.notify_attention(id, attention, cx);
        }
        if self.in_front_focused(id, cx) {
            self.mark_seen(id, cx);
        }
        self.retract_stale_note(id);
        if let Some((view, _)) = self.views.get(&id) {
            view.update(cx, |view, cx| view.set_info(session, cx));
        }
        // Pinned or unpinned elsewhere: its tab changes sides here too.
        if flipped {
            self.apply(cx, |_| ());
        }
        cx.notify();
    }

    /// The session a `Spawned` answer names, taken in only if the list still
    /// holds it. The answer comes after every update the daemon sent before
    /// it, so a session missing from the list here has already ended: its
    /// removal came first, or a program that exited at once was never listed
    /// at all. Taking the answer in would bring back a row nothing removes.
    fn upsert_listed(&mut self, computer: Computer, session: SessionInfo, cx: &mut Context<Self>) -> bool {
        let listed = self.table.contains(key(computer, session.id));
        if listed {
            self.upsert(computer, session, cx);
        }
        listed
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

    fn open_waiting(&mut self, cx: &mut Context<Self>) {
        for (request_id, cwd) in std::mem::take(&mut self.line_mut(HERE).opens_waiting) {
            self.on_open_window(request_id, cwd, cx);
        }
    }
}

/// The session the test notification is shown for: none has this number,
/// so a click on it opens nothing.
const TEST_NOTE: Key = Key::new(Computer::MAX, u64::MAX);

/// What a program copied (OSC 52). The primary selection exists only on
/// Linux; elsewhere a write to it is dropped rather than moved to the
/// clipboard, which the program did not ask to change.
/// What `ssh` says when it was not let in, as opposed to not getting
/// through: trying again by itself would only fail, or ask, again (D213).
/// Only `ssh`'s own words can say it did not let molf in.
fn sign_in_refused(failure: &link::Failure) -> bool {
    let Some(said) = failure.said() else { return false };
    ["Permission denied", "Host key verification failed", "Too many authentication failures"]
        .iter()
        .any(|words| said.contains(words))
}

fn write_clipboard(primary: bool, text: String, cx: &mut App) {
    let item = ClipboardItem::new_string(text);
    if !primary {
        cx.write_to_clipboard(item);
        return;
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    cx.write_to_primary(item);
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn request_id() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    )
}

/// The notices waiting for a window, into the active one.
fn show_notices(cx: &mut App) {
    let shell = shell(cx);
    let Some(handle) = shell.read(cx).handle(shell.read(cx).layout.model.active_window()) else { return };
    let notices = shell.update(cx, |shell, _| std::mem::take(&mut shell.notices));
    if notices.is_empty() {
        return;
    }
    let shown = handle.update(cx, |_, window, cx| {
        use gpui_kit::component::{WindowExt as _, notification::Notification};
        for notice in &notices {
            let note = match notice {
                // A problem stays until it is read and dismissed.
                Notice::Problem(text) => Notification::error(text.clone()).autohide(false),
                Notice::Titled { title, text } => {
                    Notification::error(text.clone()).title(title.clone()).autohide(false)
                }
                Notice::Info(text) => Notification::info(text.clone()),
            };
            window.push_notification(note, cx);
        }
    });
    // The window closed in between: the notices wait for the next one,
    // ahead of any said since.
    if shown.is_err() {
        shell.update(cx, |shell, _| {
            let later = std::mem::replace(&mut shell.notices, notices);
            shell.notices.extend(later);
        });
    }
}

/// Open a GPUI window for every model window that has none; close the GPUI
/// windows whose model window is gone. The model window exists before its
/// GPUI window is asked for, and the tab left its old place in the same model
/// call — the order of W6, kept by construction.
pub fn reconcile(cx: &mut App) {
    let shell = shell(cx);
    let (wanted, open): (Vec<(WindowId, Option<molf_layout::Bounds>)>, HashSet<WindowId>) = {
        let s = shell.read(cx);
        (
            s.layout.model.windows().iter().map(|w| (w.id, w.bounds)).collect(),
            s.layout.windows.keys().copied().collect(),
        )
    };
    for (id, bounds) in &wanted {
        if open.contains(id) {
            continue;
        }
        let bounds = match bounds {
            Some(b) => Bounds { origin: point(px(b.x), px(b.y)), size: size(px(b.width), px(b.height)) },
            None => Bounds::centered(None, size(px(1100.), px(700.)), cx),
        };
        let id = *id;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("molf".to_string()),
            ..Default::default()
        };
        // The Kit wraps the view in its `Root`, which hosts the widget
        // library's layers — dialogs, notifications, menus, tooltips.
        match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| WindowView::new(id, window, cx))) {
            Ok((handle, view)) => {
                shell.update(cx, |s, _| s.layout.windows.insert(id, (handle, view)));
            }
            Err(error) => tracing::error!("window {id:?} did not open: {error}"),
        }
    }
    let gone: Vec<AnyWindowHandle> = shell.update(cx, |s, _| {
        let gone: Vec<WindowId> =
            s.layout.windows.keys().filter(|id| !wanted.iter().any(|(w, _)| w == *id)).copied().collect();
        gone.into_iter().filter_map(|id| s.layout.windows.remove(&id)).map(|(handle, _)| handle).collect()
    });
    for handle in gone {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    // A hidden tab stops costing screens; shown again, its view attaches on
    // its first frame (DM8).
    let hidden: Vec<Entity<TerminalView>> = {
        let s = shell.read(cx);
        let shown: HashSet<Key> = s.layout.model.sessions().into_iter().collect();
        s.views.iter().filter(|(id, _)| !shown.contains(*id)).map(|(_, (view, _))| view.clone()).collect()
    };
    for view in hidden {
        view.update(cx, |view, cx| view.detach(cx));
    }
    // A notice said before the first window opened is said now.
    show_notices(cx);
}
