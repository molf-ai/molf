//! The one owner of what the window process knows (A3), and the coordinator
//! of its parts: the configuration, the line to the daemon, the layout of
//! every window, the table of sessions as the daemon last said it, and one
//! terminal view per session.
//!
//! Every change of the layout goes through [`Shell::apply`], which runs one
//! model operation and then brings the GPUI windows in line with the model —
//! opening the ones it gained, closing the ones it lost (`reconcile`). Nothing
//! else opens or closes a window, so "the tab is in two windows" has no place
//! to happen (F6 in the archive, D79).

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use futures::StreamExt as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EventEmitter, Global, Subscription, WindowBounds,
    WindowOptions, point, px, size,
};
use gpui_component::Root;
use molf_client::Client;
use molf_layout::{GroupId, Place, Tab, WindowId, Workspace};
use molf_platform::{
    Dirs,
    persist::{self, Loaded, Versioned, Writer},
};
use molf_proto::{
    Call, CallResult, DaemonProblem, DaemonSettingsState, Encoding, PairingClosedReason, RefusedReason, SessionId,
    SessionInfo, SettingEdit, Spawn, Update, WirePath,
};
use molf_settings::{
    ApplyError, DaemonSettings, Edit, GuiSettings, Problem, Store,
    gui::{Bell, Mode, Sound},
};
use serde::{Deserialize, Serialize};

use super::{
    chat::ChatView,
    connection::Connection,
    folders::home_or_root,
    link::{self, Backend, Link, LinkEvent, RECONNECT_AFTER},
    look::{self, TerminalLook},
    notify::{self, Desktop},
    scale,
    settings::SettingsView,
    table::{Attention, SessionTable},
    terminal::{TerminalEvent, TerminalView},
    voice,
    window::WindowView,
};
use crate::t;

/// Which way a zoom key moves `appearance.zoom` (D192).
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
    Session(SessionId),
}

/// Where the line to the daemon stands (PR7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Connected,
    /// Lost; the next attempt is on its way.
    Reconnecting,
    Failed(String),
    /// After a reconnect another window process holds the daemon's seat
    /// (A4): this one no longer hears of changes.
    SeatTaken,
    /// Connected, but the daemon did not send its list of sessions; the
    /// reason as words.
    NoSessionList(String),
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
    layout: Workspace,
}

impl Versioned for WindowsState {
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

type Reply = Box<dyn FnOnce(&mut Shell, CallResult, &mut Context<Shell>)>;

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
    /// from the one before it, not from what the store still says (D192).
    zoom_asked: Option<f32>,
}

/// The line to the daemon.
struct Line {
    link: Link,
    state: LinkState,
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
    /// The last window closed leaves molf running: macOS (W9).
    stays_open: bool,
}

pub struct Shell {
    dirs: Dirs,
    config: Config,
    line: Line,
    layout: Layout,
    table: SessionTable,
    views: HashMap<SessionId, (Entity<TerminalView>, Subscription)>,
    /// Sessions shown as a chat rather than as their terminal (D200), each
    /// attached to its chat in the daemon. Not written down: a restart shows
    /// terminals.
    chats: HashMap<SessionId, Entity<ChatView>>,
    /// What to say, waiting for a window to say it in.
    notices: Vec<Notice>,
    launch: Launch,
    /// The one dictation there can be (V1); its methods are in `voice`.
    pub(super) voice: voice::Voice,
    /// The desktop's notification server; without it, GPUI's notifications
    /// stand in.
    desktop: Option<Desktop>,
    /// The settings window, while it is open (C13): one at a time.
    settings_window: Option<(AnyWindowHandle, Entity<SettingsView>)>,
    quitting: bool,
    /// macOS: every window closed and molf still running, in the Dock and
    /// in the menu bar (W9). The layout stays in the model; `show_windows`
    /// brings it back as it was.
    closed: bool,
}

/// Something said in a window: a problem stays until dismissed, news goes
/// by itself.
enum Notice {
    Problem(String),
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

/// The one bridge between the daemon's name for a session and the layout's.
/// The layout does not depend on the protocol (W1), and neither type can
/// have a `From` for the other here, both being foreign to this crate.
pub fn layout_id(session: SessionId) -> molf_layout::SessionId {
    molf_layout::SessionId(session.0)
}

/// The way back from [`layout_id`].
pub fn wire_id(session: molf_layout::SessionId) -> SessionId {
    SessionId(session.0)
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
        // Finder, the Dock and login items start an app at the root of the
        // disk, where no one means to work: the first terminal opens at home
        // then, as in Terminal.app.
        let start_dir = std::env::current_dir()
            .ok()
            .and_then(|d| std::fs::canonicalize(d).ok())
            .filter(|dir| dir.parent().is_some())
            .unwrap_or_else(|| home_or_root(&dirs));
        let launch = Launch { restored: false, cwd: launch_cwd, start_dir, stays_open: cfg!(target_os = "macos") };
        let shell = Self::new(dirs, settings, keymap, backend, launch, BATCH, cx);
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
    fn new(
        dirs: Dirs,
        settings: Store<GuiSettings>,
        keymap: molf_keymap::Keymap,
        backend: Box<dyn Backend>,
        launch: Launch,
        batch: Duration,
        cx: &mut App,
    ) -> Entity<Shell> {
        let (link, mut events) = Link::new(backend);
        let shell = cx.new(|cx| {
            // The one place a foreign thread's news enters GPUI (A5).
            cx.spawn(async move |this, cx| {
                while let Some(first) = events.next().await {
                    let mut gathered = vec![first];
                    while let Ok(next) = events.try_recv() {
                        gathered.push(next);
                    }
                    if this.update(cx, |shell: &mut Shell, cx| shell.on_link_events(gathered, cx)).is_err() {
                        break;
                    }
                    cx.background_executor().timer(batch).await;
                }
            })
            .detach();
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
                line: Line {
                    link,
                    state: LinkState::Connecting,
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
                },
                layout: Layout {
                    model: Workspace::new(),
                    writer: None,
                    write_failed: false,
                    windows: HashMap::new(),
                    drag: None,
                },
                table: SessionTable::default(),
                views: HashMap::new(),
                chats: HashMap::new(),
                notices: Vec::new(),
                launch,
                voice: voice::Voice::default(),
                desktop: None,
                settings_window: None,
                quitting: false,
                closed: false,
            }
        });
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
            shell.line.link.connect(true);
        });
        shell
    }

    /// Layer 2 (TS2): the window process against a stand-in daemon, with
    /// the first terminal in `start_dir`.
    #[cfg(test)]
    pub(super) fn start_for_tests(
        dirs: Dirs,
        backend: Box<dyn Backend>,
        start_dir: PathBuf,
        cx: &mut App,
    ) -> Entity<Shell> {
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), molf_platform::Platform::Linux);
        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), molf_platform::Platform::Linux);
        let launch = Launch { restored: false, cwd: None, start_dir, stays_open: false };
        Self::new(dirs, settings, keymap, backend, launch, Duration::ZERO, cx)
    }

    // ── What the views read ─────────────────────────────────────────────

    pub fn dirs(&self) -> &Dirs {
        &self.dirs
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

    pub fn daemon_problems(&self) -> &[DaemonProblem] {
        &self.line.problems
    }

    pub fn model(&self) -> &Workspace {
        &self.layout.model
    }

    pub fn link_state(&self) -> &LinkState {
        &self.line.state
    }

    pub fn connected(&self) -> bool {
        self.line.state == LinkState::Connected
    }

    /// In the list's order (S3), as the daemon says it.
    pub fn sessions(&self) -> &[SessionInfo] {
        self.table.all()
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionInfo> {
        self.table.get(id)
    }

    /// Every session, the most recently looked at first (S6).
    pub fn sessions_by_recency(&self) -> Vec<&SessionInfo> {
        self.table.by_recency()
    }

    /// A bell rang in this session since its tab was last looked at (T10).
    pub fn bell(&self, session: SessionId) -> bool {
        self.table.bell(session)
    }

    pub fn view(&self, session: molf_layout::SessionId) -> Option<&Entity<TerminalView>> {
        self.views.get(&wire_id(session)).map(|(view, _)| view)
    }

    /// The session's chat, if it is shown as one (D200).
    pub fn chat_view(&self, session: molf_layout::SessionId) -> Option<&Entity<ChatView>> {
        self.chats.get(&wire_id(session))
    }

    /// Whether the session's agent reports through molf's plugin: only then
    /// is there a chat to show (D200).
    pub fn can_chat(&self, session: SessionId) -> bool {
        self.session(session).and_then(|s| s.agent.as_ref()).is_some_and(|agent| agent.chat)
    }

    /// The session as a chat, or back as its terminal. The agent is the
    /// same either way; the daemon is told who shows the chat, because a
    /// permission request waits for the chat only while somebody does.
    pub fn toggle_chat(&mut self, session: SessionId, cx: &mut Context<Self>) {
        if self.chats.remove(&session).is_some() {
            self.call(Call::ChatDetach { session }, cx);
        } else if self.can_chat(session) {
            let view = cx.new(|cx| ChatView::new(session, cx));
            self.chats.insert(session, view);
            self.call(Call::ChatAttach { session }, cx);
        } else {
            return;
        }
        if let Some((window, _)) =
            self.layout.model.tab_of(layout_id(session)).and_then(|tab| self.layout.model.find_tab(tab))
        {
            cx.emit(ShellEvent::FocusTerminal(window));
        }
        cx.notify();
    }

    /// What the chat sends: refusals are said like any call's.
    pub fn chat_call(&mut self, call: Call, cx: &mut Context<Self>) {
        if let Call::ChatSend { session, .. } = &call {
            // Writing to it is looking at it (S10).
            self.mark_seen(*session, cx);
        }
        self.call(call, cx);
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
    pub fn windows_closed(&self) -> bool {
        self.closed
    }

    #[cfg(test)]
    pub(super) fn stay_open_after_the_last_window(&mut self) {
        self.launch.stays_open = true;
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
        super::app::set_menus(cx);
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
    /// the watch, and the settings window shows it (D192). Reset removes the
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
    /// in the person's editor; without one, in the desktop's handler.
    pub fn open_config_file(&mut self, path: PathBuf, window: WindowId, cx: &mut Context<Self>) {
        // An empty variable is as good as none: `VISUAL=` must not hide `EDITOR`.
        let set = |name: &str| std::env::var(name).ok().filter(|e| !e.trim().is_empty());
        let editor = set("VISUAL").or_else(|| set("EDITOR"));
        let Some(editor) = editor else {
            cx.open_with_system(&path);
            return;
        };
        if self.layout.model.window(window).is_none() {
            return;
        }
        let folder = path.parent().map(PathBuf::from).unwrap_or_else(|| home_or_root(&self.dirs));
        let _ = std::fs::create_dir_all(&folder);
        // The editor may be a command with arguments of its own; the shell
        // takes it apart the way the person wrote it.
        let command = format!("{editor} {}", shell_quote(&path.display().to_string()));
        self.spawn(folder, Some("/bin/sh".into()), vec!["-c".into(), command], Place::Window(window), cx);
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
    pub fn daemon_settings(&self) -> Option<&DaemonView> {
        self.line.daemon_settings.as_ref()
    }

    pub fn daemon_settings_revision(&self) -> u64 {
        self.line.daemon_settings_revision
    }

    /// Once per connection: the answer, and every change after it.
    pub fn ask_daemon_settings(&mut self) {
        if !self.connected() || self.line.settings_asked {
            return;
        }
        self.line.settings_asked = true;
        self.request(Call::SubscribeDaemonSettings, |shell, result, cx| match result {
            CallResult::DaemonSettings(state) => shell.take_daemon_settings(state, cx),
            CallResult::Error(error) => shell.notice(crate::errors::describe(&error), cx),
            _ => {}
        });
    }

    fn take_daemon_settings(&mut self, state: DaemonSettingsState, cx: &mut Context<Self>) {
        match serde_json::from_value::<DaemonSettings>(state.values) {
            Ok(settings) => {
                self.line.daemon_settings = Some(DaemonView { settings });
                self.line.daemon_settings_revision += 1;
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
        if !self.connected() {
            return self.notice(t!("settings-daemon-away"), cx);
        }
        self.request(Call::EditDaemonSettings { edits }, |shell, result, cx| {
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
            folder: self.dirs.home.as_deref().map(|_| "~".to_string()).unwrap_or_default(),
            answerable: false,
            quiet: self.settings().agent.sound == Sound::None,
        };
        if let Some(desktop) = &self.desktop {
            desktop.show(TEST_NOTE, note);
            return;
        }
        let Some((handle, _)) = self.settings_window.clone() else { return };
        let _ = handle.update(cx, |_, window, cx| {
            use gpui_component::WindowExt as _;
            let note =
                gpui_component::notification::Notification::info(note.body()).title(note.title).in_app_and_system();
            window.push_notification(note, cx);
        });
    }

    /// "Restart the daemon": it stops with every session, and this window
    /// starts the next one rather than leaving with it (C13).
    pub fn restart_daemon(&mut self, cx: &mut Context<Self>) {
        if !self.connected() {
            return;
        }
        self.line.restarting = true;
        self.line.restart_tries = 10;
        self.save(cx);
        self.flush();
        self.request(Call::Shutdown, |_, _, _| {});
    }

    /// "Stop every session": each one, by the process on the row now.
    pub fn stop_all(&mut self, cx: &mut Context<Self>) {
        let all: Vec<(SessionId, u32)> = self.sessions().iter().map(|s| (s.id, s.incarnation)).collect();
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
        self.layout.model.follow_order(|s| table.position(wire_id(s)));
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
    fn slot(&self, dragged: Dragged, group: GroupId, index: usize, on_line: bool) -> Option<(SessionId, usize, bool)> {
        let model = &self.layout.model;
        let moving = match dragged {
            Dragged::Tab(tab) => wire_id(model.tab(tab)?.session()?),
            Dragged::Session(session) => session,
        };
        if !self.table.contains(moving) {
            return None;
        }
        let tabs = model.windows().iter().find_map(|w| w.group(group))?.tabs();
        let index = index.min(tabs.len());
        if !on_line && tabs.get(index).and_then(Tab::session).map(wire_id) == Some(moving) {
            return None;
        }
        let others = |range: &[Tab]| -> Vec<SessionId> {
            range.iter().filter_map(Tab::session).map(wire_id).filter(|s| *s != moving).collect()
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
    /// `ReorderSession` counts with.
    fn rank_without(&self, taken: SessionId, of: SessionId) -> Option<usize> {
        self.table.all().iter().filter(|s| s.id != taken).position(|s| s.id == of)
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
        let Some(moving) = tabs.get(at).and_then(Tab::session).map(wire_id) else { return };
        let neighbour = if delta > 0 {
            tabs[at + 1..].iter().find_map(Tab::session)
        } else {
            tabs[..at].iter().rev().find_map(Tab::session)
        };
        let Some(neighbour) = neighbour.map(wire_id) else { return };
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
        if on_list && let Some(tab) = model.first_shown_in(window, self.table.recent().iter().copied().map(layout_id)) {
            self.apply(cx, |ws| ws.select(tab)).ok();
        }
        cx.emit(ShellEvent::FocusTerminal(window));
    }

    /// Whether the person is looking at this session: its tab is the selected
    /// one of the active group of the active window (S10). Shown in a second,
    /// inactive group is not looking.
    pub fn in_front(&self, session: SessionId) -> bool {
        self.layout.model.front_session() == Some(layout_id(session))
    }

    /// Looked at for real: on view in the window that has the desktop's focus
    /// (S10, S11). Another molf window in front does not count.
    fn in_front_focused(&self, session: SessionId, cx: &App) -> bool {
        self.in_front(session)
            && self.handle(self.layout.model.active_window()).is_some_and(|handle| cx.active_window() == Some(handle))
    }

    /// "Finished" and "waiting" hold until the person has seen the session
    /// (S10): it is on view in the focused window, or they typed into it.
    pub fn mark_seen_if_looked_at(&mut self, cx: &mut Context<Self>) {
        let looked_at: Vec<SessionId> = self.table.unseen().filter(|id| self.in_front_focused(*id, cx)).collect();
        for session in looked_at {
            self.mark_seen(session, cx);
        }
    }

    fn mark_seen(&mut self, session: SessionId, cx: &mut Context<Self>) {
        if self.connected() && self.table.ask_seen(session) {
            self.call(Call::MarkSeen { session }, cx);
        }
    }

    /// One system notification per transition into "waiting" or "finished"
    /// (S11), unless the person is looking at that very session. The mark in
    /// the list and on the tab stays whether or not the desktop shows it.
    fn notify_attention(&mut self, session: SessionId, attention: Attention, cx: &mut Context<Self>) {
        let Some(info) = self.session(session) else { return };
        if self.in_front_focused(session, cx) {
            return;
        }
        let home = self.dirs.home.as_deref();
        let note = notify::Note {
            title: info.name.clone(),
            status: match attention {
                Attention::Waiting => super::status::line(info, home),
                Attention::Done => t!("notify-done"),
            },
            folder: t!("status-item-where", host = molf_platform::host::name(), folder = info.cwd.display_from(home)),
            answerable: matches!(attention, Attention::Waiting)
                && info.agent.as_ref().is_some_and(|agent| agent.ask.is_some()),
            quiet: self.settings().agent.sound == Sound::None,
        };
        if let Some(desktop) = &self.desktop {
            desktop.show(session, note);
            return;
        }
        let Some(handle) = self.handle(self.layout.model.active_window()) else { return };
        let _ = handle.update(cx, |_, window, cx| {
            use gpui_component::WindowExt as _;
            let note = gpui_component::notification::Notification::info(note.body())
                .title(note.title)
                .in_app_and_system()
                .on_click(move |_, _, cx| later(cx, move |shell, cx| shell.open_from_note(session, cx)));
            window.push_notification(note, cx);
        });
    }

    /// The notification's session shown, by its id: one that ended meanwhile
    /// opens nothing.
    pub fn open_from_note(&mut self, session: SessionId, cx: &mut Context<Self>) {
        if self.session(session).is_some() {
            self.show_windows(cx);
            let window = self.window_of_session(session).unwrap_or(self.layout.model.active_window());
            self.reveal(session, window, cx);
        }
    }

    /// A session's notification stays while it still says something: its
    /// agent waits or has finished, and the person has not looked.
    fn retract_stale_note(&self, session: SessionId) {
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
        let (sender, mut replies) = futures::channel::mpsc::unbounded();
        self.desktop = Desktop::connect(
            move |session, reply| {
                let _ = sender.unbounded_send((session, reply));
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            while let Some((session, reply)) = replies.next().await {
                let replied = this.update(cx, |shell: &mut Shell, cx| match reply {
                    notify::Reply::Show => shell.open_from_note(session, cx),
                    notify::Reply::Yes => shell.answer_yes(session, cx),
                });
                if replied.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// `Yes` on a note: Enter into the session, which takes the prompt's
    /// first choice, "1. Yes" — as the iPhone's Live Activity does (D161).
    /// Only while the agent still waits: a late tap must not type into
    /// whatever came after.
    pub fn answer_yes(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let Some(info) = self.session(session) else { return };
        let waiting = info.agent.as_ref().is_some_and(|agent| agent.state == molf_proto::AgentState::Waiting);
        if let Some(client) = super::connection::client(cx).filter(|_| waiting) {
            let enter =
                molf_proto::KeyInput { key: "enter".into(), mods: 0, text: None, action: molf_proto::KeyAction::Press };
            client.input(session, info.incarnation, molf_proto::InputEvent::Key(enter));
        }
    }

    fn after_layout_change(&mut self, layout_changed: bool, cx: &mut Context<Self>) {
        // The session on view is the most recent one (S6), and its tab loses
        // its bell dot (T10).
        if let Some(session) = self.layout.model.front_session().map(wire_id) {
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
        writer.save_owned(WindowsState { version: WindowsState::VERSION, layout: self.layout.model.clone() });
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
    pub fn window_of_session(&self, session: SessionId) -> Option<WindowId> {
        self.layout.model.window_of(layout_id(session))
    }

    /// The folder a new terminal opens in, from where the person is (S5):
    /// the active tab's live folder, or home from an empty window.
    pub fn cwd_for(&self, window: WindowId) -> PathBuf {
        self.layout
            .model
            .selected_session(window)
            .and_then(|session| self.session(wire_id(session)))
            .map(|info| info.cwd.as_path().to_path_buf())
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(|| home_or_root(&self.dirs))
    }

    /// A new session in `cwd`, shown at `place` once the daemon has it.
    pub fn spawn_at(&mut self, cwd: PathBuf, place: Place, cx: &mut Context<Self>) {
        self.spawn(cwd, None, Vec::new(), place, cx);
    }

    #[cfg(feature = "snapshots")]
    pub(super) fn spawn_program(
        &mut self,
        cwd: PathBuf,
        program: &str,
        args: Vec<String>,
        place: Place,
        cx: &mut Context<Self>,
    ) {
        self.spawn(cwd, Some(program.to_string()), args, place, cx);
    }

    fn spawn(
        &mut self,
        cwd: PathBuf,
        program: Option<String>,
        args: Vec<String>,
        place: Place,
        cx: &mut Context<Self>,
    ) {
        if !self.connected() {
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
            accents: Default::default(),
        };
        // Answered in its place among the updates: a session that ends at
        // once is removed after it was shown, never shown after it was
        // removed.
        self.request(Call::Spawn(request), move |shell, result, cx| match result {
            CallResult::Spawned { session } => shell.show_spawned(session, place, cx),
            CallResult::Error(error) => shell.notice(crate::errors::describe(&error), cx),
            _ => {}
        });
    }

    fn show_spawned(&mut self, info: SessionInfo, place: Place, cx: &mut Context<Self>) {
        let id = info.id;
        if !self.upsert_listed(info, cx) {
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
    pub fn show_at(&mut self, session: SessionId, place: Place, cx: &mut Context<Self>) {
        self.ensure_view(session, cx);
        let id = layout_id(session);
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
    pub fn reveal(&mut self, session: SessionId, window: WindowId, cx: &mut Context<Self>) {
        let id = layout_id(session);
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

    fn ensure_view(&mut self, session: SessionId, cx: &mut Context<Self>) {
        if self.views.contains_key(&session) {
            return;
        }
        let Some(info) = self.session(session).cloned() else { return };
        let look = self.look(cx);
        let view = cx.new(|cx| TerminalView::new(info, look, cx));
        // Kept with the view, so it goes when the view goes.
        let subscription =
            cx.subscribe(&view, move |shell, _, event: &TerminalEvent, cx| shell.on_terminal_event(session, event, cx));
        self.views.insert(session, (view, subscription));
    }

    fn on_terminal_event(&mut self, session: SessionId, event: &TerminalEvent, cx: &mut Context<Self>) {
        match event {
            // Typing into it is looking at it (S10).
            TerminalEvent::Typed => self.mark_seen(session, cx),
            TerminalEvent::Retry => self.restart(session, None),
            TerminalEvent::ChooseFolder => {
                let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: None,
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = paths.await
                        && let Some(folder) = paths.into_iter().next()
                    {
                        let _ = this.update(cx, |shell, _| shell.restart(session, Some(folder)));
                    }
                })
                .detach();
            }
            TerminalEvent::Problem(text) => self.notice(text.clone(), cx),
        }
    }

    /// Retry or Choose folder for a session with no process (DM13).
    fn restart(&mut self, session: SessionId, cwd: Option<PathBuf>) {
        let Some(info) = self.session(session) else { return };
        if !self.connected() {
            return;
        }
        let call = Call::RestartSession { session, incarnation: info.incarnation, cwd: cwd.map(WirePath::new) };
        self.request(call, |shell, result, cx| match result {
            CallResult::Spawned { session } => {
                shell.upsert_listed(session, cx);
            }
            CallResult::Error(error) => shell.notice(crate::errors::describe(&error), cx),
            _ => {}
        });
    }

    // ── The list (S2) ───────────────────────────────────────────────────

    /// A name of the person's; `None` gives the automatic one back (S4).
    pub fn rename(&mut self, session: SessionId, name: Option<String>, cx: &mut Context<Self>) {
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.call(Call::Rename { session, name }, cx);
    }

    /// The row moved to `index`, into the section `pinned` names (S3,
    /// D115): shown at once, confirmed by the daemon's `SessionsReordered`.
    /// A row that changed sides takes its tab along in the strip.
    pub fn reorder(&mut self, session: SessionId, index: usize, pinned: bool, cx: &mut Context<Self>) {
        if self.table.move_to(session, index, pinned) {
            self.call(Call::ReorderSession { session, index: index as u32, pinned }, cx);
            self.apply(cx, |_| ());
            cx.notify();
        }
    }

    /// Pinned: to the end of the pinned rows; unpinned: to the head of the
    /// others (D115). Asked where it stands, the section's boundary is where
    /// it lands.
    pub fn set_pinned(&mut self, session: SessionId, pinned: bool, cx: &mut Context<Self>) {
        if let Some(at) = self.position(session)
            && self.session(session).is_some_and(|s| s.pinned != pinned)
        {
            self.reorder(session, at, pinned, cx);
        }
    }

    pub fn toggle_pin(&mut self, session: SessionId, cx: &mut Context<Self>) {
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
            .and_then(|s| self.session(wire_id(s)))
            .filter(|info| !info.pinned && self.connected())
            .map(|info| (info.id, info.incarnation));
        let Some((session, incarnation)) = target else {
            self.apply(cx, |ws| drop(ws.close_tab(tab)));
            return;
        };
        // Off in the settings, the tab closes whatever runs in it.
        let if_idle = self.settings().terminal.confirm_close;
        self.request(Call::Kill { session, incarnation, if_idle }, move |shell, result, cx| {
            let CallResult::Error(error) = result else { return };
            let program = error
                .details
                .as_ref()
                .and_then(|d| d.program.as_deref().map(str::to_string))
                .filter(|_| error.reason() == Some(RefusedReason::ProgramRunning));
            match program {
                Some(program) => shell.ask_close(session, incarnation, program, cx),
                None => shell.notice(crate::errors::describe(&error), cx),
            }
        });
    }

    /// The question of a close that would end a program (D115), in the
    /// window that shows the session.
    fn ask_close(&mut self, session: SessionId, incarnation: u32, program: String, cx: &mut Context<Self>) {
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
    pub fn pin_and_hide(&mut self, session: SessionId, cx: &mut Context<Self>) {
        self.set_pinned(session, true, cx);
        self.apply(cx, |ws| ws.tab_of(layout_id(session)).map(|tab| ws.close_tab(tab)));
    }

    /// Where a row is in the list.
    pub fn position(&self, session: SessionId) -> Option<usize> {
        self.table.position(session)
    }

    /// The pinned rows are the first this many (D115).
    pub fn pinned_count(&self) -> usize {
        self.table.pinned_count()
    }

    /// Stop: the process ends and the session leaves the list (S2, DM10).
    /// The question about a living agent is the list's to ask, before this.
    pub fn stop(&mut self, session: SessionId, cx: &mut Context<Self>) {
        // A Stop names the process the row showed; a row already gone has
        // none left to name.
        let Some(incarnation) = self.session(session).map(|s| s.incarnation) else { return };
        self.stop_incarnation(session, incarnation, cx);
    }

    /// Stop exactly this process: a question answered after the shell was
    /// replaced does not end the new one.
    pub fn stop_incarnation(&mut self, session: SessionId, incarnation: u32, cx: &mut Context<Self>) {
        self.call(Call::Kill { session, incarnation, if_idle: false }, cx);
    }

    /// "Open in new window": the session's tab, wherever it was or wasn't,
    /// in a window of its own.
    pub fn open_in_new_window(&mut self, session: SessionId, cx: &mut Context<Self>) {
        self.show_at(session, Place::NewWindow { bounds: None }, cx);
    }

    /// Whether ending this session ends an agent too: then Stop asks first.
    pub fn agent_alive(&self, session: SessionId) -> bool {
        self.session(session).is_some_and(|s| s.agent.is_some())
    }

    // ── The line ────────────────────────────────────────────────────────

    /// A call whose answer is handled in its place among the updates (A5).
    /// Without a connection the answer is "not connected", at once.
    pub fn request(
        &mut self,
        call: Call,
        on_reply: impl FnOnce(&mut Shell, CallResult, &mut Context<Shell>) + 'static,
    ) {
        let token = self.line.next_token;
        self.line.next_token += 1;
        self.line.replies.insert(token, Box::new(on_reply));
        self.line.link.request(call, token);
    }

    /// A call whose only answer of interest is a refusal, which is said.
    /// Without a connection nothing is sent: the window already shows that
    /// nothing can be (W28).
    fn call(&mut self, call: Call, _: &mut Context<Self>) {
        if !self.connected() {
            return;
        }
        self.request(call, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.notice(crate::errors::describe(&error), cx);
            }
        });
    }

    /// A problem, said in the active window; kept until there is one.
    pub fn notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.notices.push(Notice::Problem(text));
        // Outside the shell's update: showing it updates a window.
        cx.defer(show_notices);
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

    /// A window's close button or `workspace::CloseWindow`. Another window
    /// alive: this one's tabs are hidden and reconcile closes it. The last
    /// one: on macOS every window goes and molf stays, as a Mac app does;
    /// elsewhere the window process ends with the layout kept (W9).
    pub fn close_window(&mut self, id: WindowId, cx: &mut Context<Self>) {
        if let Err(molf_layout::Error::LastWindow) = self.apply(cx, |ws| ws.close_window(id)) {
            if self.launch.stays_open {
                self.close_all(cx);
            } else {
                self.quit(cx);
            }
        }
    }

    fn close_all(&mut self, cx: &mut Context<Self>) {
        self.closed = true;
        self.save(cx);
        cx.defer(reconcile);
        cx.notify();
    }

    /// The windows as they were before the last one closed, and molf in
    /// front: the Dock icon, the menu bar extra, `⌘N` with nothing open, a
    /// notification clicked.
    pub fn show_windows(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.closed) {
            cx.defer(reconcile);
            cx.notify();
        }
        cx.activate(true);
    }

    /// The pairing dialog in the active window, opening one if none is.
    pub fn pair_phone(&mut self, cx: &mut Context<Self>) {
        self.show_windows(cx);
        let window = self.active_window();
        cx.defer(move |cx| {
            let Some(handle) = shell(cx).read(cx).handle(window) else { return };
            let _ = handle.update(cx, |_, window, cx| super::pairing::open_pairing(window, cx));
        });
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
        self.request(Call::Shutdown, |_, _, cx| cx.quit());
    }

    /// Quit by the system rather than by molf — the Dock's Quit, logging
    /// out: the layout is written down all the same.
    pub fn save_before_quit(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
        self.flush();
    }

    fn flush(&self) {
        if let Some(writer) = &self.layout.writer {
            writer.flush();
        }
    }

    fn on_link_events(&mut self, batch: Vec<LinkEvent>, cx: &mut Context<Self>) {
        for event in batch {
            match event {
                LinkEvent::Connected(client) => self.on_connected(client, cx),
                LinkEvent::Failed(_) if self.line.restart_tries > 0 => {
                    self.line.restart_tries -= 1;
                    self.line.state = LinkState::Reconnecting;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(RECONNECT_AFTER).await;
                        let _ = this.update(cx, |shell, _| shell.line.link.connect(true));
                    })
                    .detach();
                }
                LinkEvent::Failed(reason) => {
                    // The reason is a diagnostic; the sentence is ours.
                    tracing::warn!("daemon: {reason}");
                    self.line.state = LinkState::Failed(reason);
                    self.show_first_window(cx);
                    cx.notify();
                }
                LinkEvent::Closed { intended } => self.on_closed(intended, cx),
                LinkEvent::Update(update) => self.on_update(update, cx),
                LinkEvent::Reply { token, result } => {
                    if let Some(handler) = self.line.replies.remove(&token) {
                        handler(self, result, cx);
                    }
                }
            }
        }
    }

    fn on_connected(&mut self, client: Option<Arc<Client>>, cx: &mut Context<Self>) {
        cx.global_mut::<Connection>().set(client);
        self.line.restart_tries = 0;
        // The seat first (A4): of two window processes started at the same
        // moment, one keeps the windows and the other hands its request over
        // and leaves.
        self.request(Call::RegisterGui, |shell, result, cx| shell.on_registered(result, cx));
    }

    fn on_registered(&mut self, result: CallResult, cx: &mut Context<Self>) {
        match result {
            CallResult::Ok => self.line.told_register_lost = false,
            // Only the daemon's own refusal means another process holds the
            // seat. Any other failure is the line itself going down, and its
            // `Closed` — before or after this answer — brings the reconnect;
            // reading it as a lost seat would stop the reconnecting for good.
            CallResult::Error(error) if error.reason() != Some(RefusedReason::GuiAlreadyRegistered) => {
                if !std::mem::replace(&mut self.line.told_register_lost, true) {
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
        // Answered in order with the updates: nothing that follows the
        // snapshot is taken in before it.
        self.request(Call::SubscribeSessions, |shell, result, cx| {
            let reason = match result {
                CallResult::Sessions { sessions } => {
                    shell.on_snapshot(sessions, cx);
                    return shell.open_waiting(cx);
                }
                CallResult::Error(error) => crate::errors::describe(&error),
                _ => t!("error-unsupported"),
            };
            shell.line.state = LinkState::NoSessionList(reason);
            shell.show_first_window(cx);
            shell.open_waiting(cx);
            cx.notify();
        });
    }

    fn on_seat_taken(&mut self, cx: &mut Context<Self>) {
        if self.launch.restored {
            // Lost the seat while away: another window process has it now,
            // and this one would no longer hear of anything.
            self.line.state = LinkState::SeatTaken;
            cx.notify();
        } else {
            let request =
                Call::OpenWindow { request_id: request_id(), cwd: self.launch.cwd.clone().map(WirePath::new) };
            // Whatever comes back, this process is done: a lost answer is
            // not asked again.
            self.request(request, |_, _, cx| cx.quit());
        }
    }

    /// A consistent picture of the daemon, and from here on only what follows
    /// it.
    fn on_snapshot(&mut self, sessions: Vec<SessionInfo>, cx: &mut Context<Self>) {
        self.table.replace(sessions);
        self.line.state = LinkState::Connected;
        if self.settings_window.is_some() {
            self.ask_daemon_settings();
        }
        if !self.launch.restored {
            self.restore(cx);
        } else {
            self.reconcile_after_reconnect(cx);
        }
        // A new connection is a new client to the daemon: the chats shown
        // here are asked for again, and any whose agent is gone go.
        let chats: Vec<SessionId> = self.chats.keys().copied().collect();
        for session in chats {
            if self.can_chat(session) {
                self.call(Call::ChatAttach { session }, cx);
            } else {
                self.chats.remove(&session);
            }
        }
        cx.notify();
    }

    /// W12: the saved layout, minus the sessions the daemon no longer has.
    /// No file — one window with one terminal where `molf` was started.
    fn restore(&mut self, cx: &mut Context<Self>) {
        self.launch.restored = true;
        let path = self.dirs.windows_state_file();
        let saved = match persist::load::<WindowsState>(&path) {
            Loaded::Ok(state, clearance) => {
                self.layout.writer = Some(layout_writer(clearance));
                Some(state.layout)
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
            Some(layout) => {
                let table = &self.table;
                self.layout.model = layout.restore(|s| table.contains(wire_id(s)));
                // Written down in an order the list may have left since.
                self.layout.model.follow_order(|s| table.position(wire_id(s)));
                false
            }
            None => true,
        };
        for tab in self.layout.model.sessions() {
            self.ensure_view(wire_id(tab), cx);
        }
        self.after_layout_change(true, cx);
        if fresh {
            // The first window shows its session list; the moved-out ones
            // start without (W8).
            let window = self.layout.model.windows()[0].id;
            let edge = self.list_edge();
            self.apply(cx, |ws| ws.show_list(window, edge)).ok();
            self.spawn_at(self.launch.start_dir.clone(), Place::Window(window), cx);
        }
        if let Some(dir) = self.launch.cwd.take() {
            self.spawn_at(dir, Place::NewWindow { bounds: None }, cx);
        }
    }

    /// Without a daemon there is still a window, saying why.
    fn show_first_window(&mut self, cx: &mut Context<Self>) {
        if self.layout.windows.is_empty() {
            cx.defer(reconcile);
        }
    }

    fn on_closed(&mut self, intended: bool, cx: &mut Context<Self>) {
        cx.global_mut::<Connection>().set(None);
        // Said by a daemon that is gone; the next one says its own.
        self.line.problems.clear();
        self.line.settings_asked = false;
        // A restart: the daemon's end was asked for, and the next one is
        // started as after a crash.
        let intended = intended && !std::mem::take(&mut self.line.restarting);
        for (view, _) in self.views.values() {
            view.update(cx, |view, cx| view.connection_changed(false, cx));
        }
        if self.quitting {
            return;
        }
        if intended {
            // Normally `ShuttingDown` has already closed everything; this is
            // the same end for a daemon whose last words were lost.
            self.quit(cx);
        } else {
            self.line.state = LinkState::Reconnecting;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RECONNECT_AFTER).await;
                let _ = this.update(cx, |shell, _| {
                    if shell.line.state == LinkState::Reconnecting {
                        shell.line.link.connect(true);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// After a reconnect every subscription is made again. Sessions the daemon
    /// no longer has lose their tabs; a new run means new processes, which the
    /// views learn from the incarnations in the snapshot (PR7).
    fn reconcile_after_reconnect(&mut self, cx: &mut Context<Self>) {
        let table = &self.table;
        let gone: Vec<molf_layout::SessionId> =
            self.layout.model.sessions().into_iter().filter(|s| !table.contains(wire_id(*s))).collect();
        self.views.retain(|id, _| table.contains(*id));
        self.apply(cx, |ws| {
            for session in gone {
                ws.remove_session(session);
            }
        });
        let look = self.look(cx);
        for (id, (view, _)) in &self.views {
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

    pub(super) fn on_update(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Screen { delta } => {
                if let Some((view, _)) = self.views.get(&delta.session) {
                    view.update(cx, |view, cx| view.apply_delta(&delta, cx));
                }
            }
            Update::Chat { session, reset, first, items, live, .. } => {
                if let Some(view) = self.chats.get(&session)
                    && !view.update(cx, |view, cx| view.apply(reset, first, items, live, cx))
                {
                    // Items went past unseen: the conversation again, whole.
                    self.call(Call::ChatAttach { session }, cx);
                }
            }
            Update::Meta(meta) => {
                if let Some(title) = &meta.title {
                    self.table.set_title(meta.session, title);
                }
                // A dot on a tab nobody is looking at, until it is (T10).
                if meta.bell && self.settings().terminal.bell == Bell::Visual && !self.in_front(meta.session) {
                    self.table.ring(meta.session);
                }
                if let Some((view, _)) = self.views.get(&meta.session) {
                    view.update(cx, |view, cx| view.apply_meta(&meta, cx));
                }
                if meta.bell || meta.title.is_some() {
                    cx.notify();
                }
            }
            Update::SessionAdded { session } | Update::SessionChanged { session } => self.upsert(session, cx),
            Update::SessionRemoved { session } => {
                self.table.remove(session);
                self.retract_stale_note(session);
                self.views.remove(&session);
                self.chats.remove(&session);
                // The tab goes with it, in any window (DM10); the list loses
                // its row whether or not there was a tab.
                self.apply(cx, |ws| ws.remove_session(layout_id(session)));
                cx.notify();
            }
            Update::SessionsReordered { order } => {
                self.table.reorder(&order);
                // Moved in another window, or by the daemon's own hand:
                // the strips here follow (D123).
                self.apply(cx, |_| ());
                cx.notify();
            }
            Update::InputRejected { error, .. } => {
                // What was typed did not reach the program. Said, never
                // swallowed — and never sent again by us (PR5).
                self.notice(crate::errors::describe(&error), cx);
            }
            Update::OpenWindow { request_id, cwd } => {
                let cwd = cwd.map(PathBuf::from);
                // The seat is taken before the list of sessions is asked
                // for, so another `molf` can hand its request over in
                // between. Honoured now it would open a window into a
                // layout not yet restored, or be dropped for want of a
                // connection — and the other process waits for the answer
                // for ever.
                if matches!(self.line.state, LinkState::Connecting | LinkState::Reconnecting) {
                    self.line.opens_waiting.push((request_id, cwd));
                } else {
                    self.on_open_window(request_id, cwd, cx);
                }
            }
            // Stopped on purpose — from a window, the tray or `molf --stop` —
            // is molf switched off: every window closes with the daemon, the
            // layout written down for the next start (D105). Left open, a
            // window would only show terminals that are gone.
            Update::ShuttingDown if self.line.restarting => {}
            Update::ShuttingDown => self.quit(cx),
            // Beside the configuration's problems, with the same badge.
            Update::Problems { problems } => {
                self.line.problems = problems;
                cx.notify();
            }
            // A phone came in through the pairing dialog or `molf --pair`
            // (MB4): said where the person is, whichever of the two it was.
            Update::DevicePaired { device } => self.notice(t!("device-paired", name = device.name), cx),
            Update::PairingClosed { id, reason } => self.pairing_closed(id, reason, cx),
            // Only phones are sent this; a window that gets it has nothing
            // to show it on.
            Update::MobileSettings { .. } => {}
            Update::Voice { enabled } => {
                self.voice.enabled = enabled;
                cx.notify();
            }
            Update::DaemonSettings(state) => self.take_daemon_settings(state, cx),
        }
    }

    /// The pairing window closed: the dialog that opened it hears why.
    fn pairing_closed(&mut self, id: u64, reason: PairingClosedReason, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::PairingClosed { id, reason });
    }

    fn upsert(&mut self, session: SessionInfo, cx: &mut Context<Self>) {
        let id = session.id;
        let flipped = self.session(id).is_some_and(|before| before.pinned != session.pinned);
        let notify = self.settings().agent.notify_for(session.agent.as_ref().map(|agent| agent.name.as_str()));
        let attention = self.table.upsert(session.clone(), notify);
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
        // The agent stopped reporting — it exited, or a run without the
        // plugin replaced it: there is no chat left, and the terminal shows.
        if !self.can_chat(id) && self.chats.contains_key(&id) {
            self.toggle_chat(id, cx);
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
    fn upsert_listed(&mut self, session: SessionInfo, cx: &mut Context<Self>) -> bool {
        let listed = self.table.contains(session.id);
        if listed {
            self.upsert(session, cx);
        }
        listed
    }

    /// A second `molf` handed its request over (A4): a new window with a
    /// terminal in its folder, or, without a folder, the last window raised.
    fn on_open_window(&mut self, request_id: String, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        self.show_windows(cx);
        match cwd {
            Some(dir) => self.spawn_at(dir, Place::NewWindow { bounds: None }, cx),
            None => {
                if let Some(handle) = self.handle(self.layout.model.active_window()) {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                }
            }
        }
        // Not `call`, which sends nothing unless the list is in: without
        // the list the window still exists, and the other `molf` is waiting
        // for this answer to leave.
        self.request(Call::WindowOpened { request_id }, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.notice(crate::errors::describe(&error), cx);
            }
        });
    }

    fn open_waiting(&mut self, cx: &mut Context<Self>) {
        for (request_id, cwd) in std::mem::take(&mut self.line.opens_waiting) {
            self.on_open_window(request_id, cwd, cx);
        }
    }
}

/// The session the test notification is shown for: none has this number,
/// so a click on it opens nothing.
const TEST_NOTE: SessionId = SessionId(u64::MAX);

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
        use gpui_component::{WindowExt as _, notification::Notification};
        for notice in &notices {
            let note = match notice {
                // A problem stays until it is read and dismissed.
                Notice::Problem(text) => Notification::error(text.clone()).autohide(false),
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
        let wanted =
            if s.closed { Vec::new() } else { s.layout.model.windows().iter().map(|w| (w.id, w.bounds)).collect() };
        (wanted, s.layout.windows.keys().copied().collect())
    };
    for (id, bounds) in &wanted {
        if open.contains(id) {
            continue;
        }
        let bounds = match bounds {
            Some(b) => Bounds { origin: point(px(b.x), px(b.y)), size: size(px(b.width), px(b.height)) },
            None => Bounds::centered(None, size(px(1100.), px(700.)), cx),
        };
        #[cfg(feature = "snapshots")]
        let bounds = if cx.has_global::<super::snapshots::Offscreen>() {
            Bounds { origin: point(px(-10000.), px(-10000.)), size: size(px(1280.), px(800.)) }
        } else {
            bounds
        };
        let id = *id;
        // The traffic lights sit on the sidebar, centred in its top strip,
        // and the window is dragged by the toolbar the app draws (D170).
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: None,
                appears_transparent: true,
                traffic_light_position: Some(point(px(24.), px(21.))),
            }),
            app_owns_titlebar_drag: true,
            window_min_size: Some(size(px(560.), px(360.))),
            app_id: Some("molf".to_string()),
            ..Default::default()
        };
        let mut view = None;
        let opened = cx.open_window(options, |window, cx| {
            let window_view = cx.new(|cx| WindowView::new(id, window, cx));
            view = Some(window_view.clone());
            // The widget library's layers — dialogs, menus, tooltips — hang
            // off its `Root`, which must be the window's first view.
            cx.new(|cx| Root::new(window_view, window, cx))
        });
        match (opened, view) {
            (Ok(handle), Some(view)) => {
                shell.update(cx, |s, _| s.layout.windows.insert(id, (handle.into(), view)));
            }
            (Err(error), _) => tracing::error!("window {id:?} did not open: {error}"),
            _ => {}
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
        let shown: HashSet<SessionId> =
            if s.closed { HashSet::new() } else { s.layout.model.sessions().into_iter().map(wire_id).collect() };
        s.views.iter().filter(|(id, _)| !shown.contains(*id)).map(|(_, (view, _))| view.clone()).collect()
    };
    for view in hidden {
        view.update(cx, |view, cx| view.detach(cx));
    }
    // A notice said before the first window opened is said now.
    show_notices(cx);
}
