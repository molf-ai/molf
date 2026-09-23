//! The one owner of what the window process knows (A3): the layout of every
//! window, the list of sessions as the daemon last said it, one terminal view
//! per session, and the GPUI window of every model window.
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
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Global, Subscription, WindowBounds, WindowOptions,
    point, px, size,
};
use gpui_component::Root;
use molf_client::Client;
use molf_layout::{Place, Workspace};
use molf_platform::persist::{self, Loaded, Versioned, Writer};
use molf_proto::{Call, CallResult, Encoding, SessionId, SessionInfo, Spawn, Update, WirePath};
use molf_platform::Dirs;
use molf_settings::{ApplyError, Edit, GuiSettings, Problem, Store, gui::Mode};
use serde::{Deserialize, Serialize};

use super::{
    daemon::Daemon,
    folders::home_or_root,
    link::{Link, LinkEvent, RECONNECT_AFTER},
    look::{self, TerminalLook},
    terminal::{TerminalEvent, TerminalView},
    window::WindowView,
};
use crate::t;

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
    /// The daemon was stopped on purpose: nothing starts it again by itself.
    Stopped,
    Failed(String),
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

/// How often news from the daemon's thread is taken in, at most: forty deltas
/// of a build scrolling by are one repaint, not forty.
const BATCH: Duration = Duration::from_millis(4);

pub struct Shell {
    pub dirs: Dirs,
    pub settings: Store<GuiSettings>,
    pub keymap: molf_keymap::Keymap,
    /// What is wrong in `settings.json` and `keymap.json` right now, with
    /// its place (C3). Replaced on every read, not accumulated; put into
    /// words when shown, so a change of language reaches them too.
    pub config_problems: Vec<Problem>,
    config_watch: Option<molf_settings::Watch>,
    /// Sessions by when they were last looked at, newest first: the order of
    /// the switcher (S6).
    pub recent: Vec<SessionId>,
    /// A window moves the keyboard when its `revision` moves, and not on
    /// news that leaves the layout as it was — a session's folder changing
    /// must not pull focus out of a search field.
    pub model: Workspace,
    /// In the list's order (S3), as the daemon says it.
    pub sessions: Vec<SessionInfo>,
    views: HashMap<SessionId, Entity<TerminalView>>,
    windows: HashMap<molf_layout::WindowId, (AnyWindowHandle, Entity<WindowView>)>,
    pub drag: Option<Dragged>,
    pub link_state: LinkState,
    link: Link,
    run: Option<String>,
    /// Made when `windows.json` is first read, not before: an empty layout
    /// written ahead of the saved one would replace it. Stays `None` when the
    /// file could be neither read nor set aside (ST8).
    writer: Option<Writer>,
    restored: bool,
    /// `molf DIR`: a window with a terminal there once the daemon answers.
    launch_cwd: Option<PathBuf>,
    /// Where `molf` was started: the first terminal opens here (W12).
    start_dir: PathBuf,
    /// Spawns asked for and not answered yet, and sessions that went away
    /// while one was out: a late answer must not open a tab for them.
    pending_spawns: usize,
    removed_during_spawn: HashSet<SessionId>,
    /// Problems to say in the window, newest last.
    pub notices: Vec<String>,
    /// Calls answered in order with the updates (`Link::request`).
    replies: HashMap<u64, Box<dyn FnOnce(&mut Shell, CallResult, &mut Context<Shell>)>>,
    next_token: u64,
    quitting: bool,
    _subscriptions: Vec<Subscription>,
    /// Layer 2 of the tests (TS2) runs the window without a daemon: a
    /// terminal asked for is made up on the spot, with this id next.
    #[cfg(test)]
    pub fake_sessions: Option<u64>,
}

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
    pub fn start(
        dirs: Dirs,
        settings: Store<GuiSettings>,
        keymap: molf_keymap::Keymap,
        launch_cwd: Option<PathBuf>,
        json: bool,
        cx: &mut App,
    ) -> Entity<Shell> {
        let encoding = if json { Encoding::Json } else { Encoding::MessagePack };
        let (link, mut events) = Link::new(dirs.clone(), encoding);
        let start_dir = std::env::current_dir().ok().and_then(|d| std::fs::canonicalize(d).ok()).unwrap_or_else(|| home_or_root(&dirs));
        let shell = cx.new(|cx| {
            // The one place a foreign thread's news enters GPUI (A5).
            cx.spawn(async move |this, cx| {
                while let Some(first) = events.next().await {
                    let mut batch = vec![first];
                    while let Ok(next) = events.try_recv() {
                        batch.push(next);
                    }
                    if this.update(cx, |shell: &mut Shell, cx| shell.on_link_events(batch, cx)).is_err() {
                        break;
                    }
                    cx.background_executor().timer(BATCH).await;
                }
            })
            .detach();
            Shell {
                writer: None,
                dirs,
                settings,
                keymap,
                config_problems: Vec::new(),
                config_watch: None,
                recent: Vec::new(),
                model: Workspace::new(),
                sessions: Vec::new(),
                views: HashMap::new(),
                windows: HashMap::new(),
                drag: None,
                link_state: LinkState::Connecting,
                link,
                run: None,
                restored: false,
                launch_cwd,
                start_dir,
                pending_spawns: 0,
                removed_during_spawn: HashSet::new(),
                notices: Vec::new(),
                replies: HashMap::new(),
                next_token: 1,
                quitting: false,
                _subscriptions: Vec::new(),
                #[cfg(test)]
                fake_sessions: None,
            }
        });
        cx.set_global(GlobalShell(shell.clone()));
        shell.update(cx, |shell, cx| {
            shell.watch_config(cx);
            shell.link.connect(true);
        });
        shell
    }

    // ── Configuration (C2–C4) ───────────────────────────────────────────

    /// One watch of the directory, not of the inodes: an editor that saves
    /// through a rename is still seen, and a deleted file is the defaults.
    /// It starts from the revisions the two files were read at, so a save in
    /// between arrives as a change like any other.
    fn watch_config(&mut self, cx: &mut Context<Self>) {
        let (sender, mut events) = futures::channel::mpsc::unbounded();
        let files = vec![
            (ConfigFile::Settings, self.dirs.settings_file(), self.settings.snapshot().revision),
            (ConfigFile::Keymap, self.dirs.keymap_file(), self.keymap.revision()),
        ];
        let started = molf_settings::Watch::start(files, molf_settings::watch::DEBOUNCE, move |file, content| {
            let _ = sender.unbounded_send((file, content));
        });
        match started {
            Ok(watch) => self.config_watch = Some(watch),
            Err(error) => eprintln!("settings are not watched: {error}"),
        }
        self.apply_config(true, cx);
        cx.spawn(async move |this, cx| {
            while let Some((file, content)) = events.next().await {
                let changed = this.update(cx, |shell: &mut Shell, cx| {
                    let changed = match file {
                        ConfigFile::Settings => shell.settings.ingest(content),
                        ConfigFile::Keymap => shell.keymap.ingest(content),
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
    pub fn apply_config(&mut self, appearance_changed: bool, cx: &mut Context<Self>) {
        let refused = molf_keymap::install(cx, self.keymap.loaded());
        self.config_problems =
            self.settings.snapshot().problems.iter().chain(&self.keymap.loaded().problems).cloned().chain(refused).collect();
        if appearance_changed {
            crate::i18n::select(&self.settings.settings().appearance.language);
            self.apply_appearance(cx);
        }
        cx.notify();
    }

    /// The theme for the mode the desktop is in now, and its colours into
    /// every terminal (T11): the palette belongs to whoever is watching.
    pub fn apply_appearance(&mut self, cx: &mut Context<Self>) {
        let appearance = cx.window_appearance();
        crate::themes::apply(&self.settings.settings().appearance, appearance, cx);
        let look = self.look(cx);
        for view in self.views.values() {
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
        let Some((_, mode)) = crate::themes::available(cx).into_iter().find(|(n, _)| n.as_ref() == name) else { return };
        let (key, mode) = if mode.is_dark() { ("dark", Mode::Dark) } else { ("light", Mode::Light) };
        self.edit_settings(vec![Edit::set(&["appearance", key], name), Edit::set(&["appearance", "mode"], mode)], cx);
    }

    pub fn select_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.edit_settings(vec![Edit::set(&["appearance", "mode"], mode)], cx);
    }

    fn edit_settings(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) {
        let mut result = self.settings.apply(self.settings.snapshot().revision, &edits).map(|_| ());
        // Tried once more: a save — ours a moment ago, or an editor's — that
        // the watch has not delivered yet makes the first attempt a conflict.
        // The store has taken the new content in by then, and these edits set
        // values outright, so they mean the same against it.
        if let Err(ApplyError::Conflict(_)) = result {
            result = self.settings.apply(self.settings.snapshot().revision, &edits).map(|_| ());
        }
        // Even a refused edit may have brought the store up to date.
        self.apply_config(true, cx);
        if let Err(error) = result {
            // Not saved is never shown as saved.
            self.notice(super::problems::not_saved(&error), cx);
        }
    }

    /// `settings::OpenFile` and the two others (C5): the file in a new tab,
    /// in the person's editor; without one, in the desktop's handler.
    pub fn open_config_file(&mut self, path: PathBuf, window: molf_layout::WindowId, cx: &mut Context<Self>) {
        let editor = std::env::var("VISUAL").ok().or_else(|| std::env::var("EDITOR").ok()).filter(|e| !e.trim().is_empty());
        let Some(editor) = editor else {
            cx.open_with_system(&path);
            return;
        };
        if self.model.window(window).is_none() {
            return;
        }
        let folder = path.parent().map(PathBuf::from).unwrap_or_else(|| home_or_root(&self.dirs));
        let _ = std::fs::create_dir_all(&folder);
        // The editor may be a command with arguments of its own; the shell
        // takes it apart the way the person wrote it.
        let command = format!("{editor} {}", shell_quote(&path.display().to_string()));
        self.spawn_program(folder, "/bin/sh".into(), vec!["-c".into(), command], Place::Window(window), cx);
    }

    /// A window process with no daemon behind it and `sessions` made-up
    /// terminals in one window: the stand for layer 2 (TS2).
    #[cfg(test)]
    pub fn start_for_tests(dirs: Dirs, sessions: u64, cx: &mut App) -> Entity<Shell> {
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), molf_platform::Platform::Linux);
        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), molf_platform::Platform::Linux);
        let (link, _events) = Link::new(dirs.clone(), Encoding::Json);
        let start_dir = home_or_root(&dirs);
        let writer = match persist::load::<WindowsState>(&dirs.windows_state_file()) {
            Loaded::Absent(clearance) | Loaded::Ok(_, clearance) => Some(Writer::start(clearance)),
            _ => None,
        };
        let shell = cx.new(|_| Shell {
            writer,
            dirs,
            settings,
            keymap,
            config_problems: Vec::new(),
            config_watch: None,
            recent: Vec::new(),
            model: Workspace::new(),
            sessions: Vec::new(),
            views: HashMap::new(),
            windows: HashMap::new(),
            drag: None,
            link_state: LinkState::Connected,
            link,
            run: None,
            restored: true,
            launch_cwd: None,
            start_dir,
            pending_spawns: 0,
            removed_during_spawn: HashSet::new(),
            notices: Vec::new(),
            replies: HashMap::new(),
            next_token: 1,
            quitting: false,
            _subscriptions: Vec::new(),
            fake_sessions: Some(1),
        });
        cx.set_global(GlobalShell(shell.clone()));
        shell.update(cx, |shell, cx| {
            let window = shell.model.windows()[0].id;
            for _ in 0..sessions {
                shell.spawn_at(home_or_root(&shell.dirs), Place::Window(window), cx);
            }
            let _ = shell.model.show_list(window, shell.list_edge());
            shell.after_layout_change(cx);
        });
        shell
    }

    pub fn client(&self, cx: &App) -> Option<Arc<Client>> {
        cx.global::<Daemon>().client()
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionInfo> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn view(&self, session: molf_layout::SessionId) -> Option<&Entity<TerminalView>> {
        self.views.get(&wire_id(session))
    }

    pub fn handle(&self, window: molf_layout::WindowId) -> Option<AnyWindowHandle> {
        self.windows.get(&window).map(|(handle, _)| *handle)
    }

    pub fn window_view(&self, window: molf_layout::WindowId) -> Option<&Entity<WindowView>> {
        self.windows.get(&window).map(|(_, view)| view)
    }

    /// Something dropped at `place` (W5, S2).
    pub fn place(&mut self, dragged: Dragged, place: Place, cx: &mut Context<Self>) {
        match dragged {
            Dragged::Tab(tab) => {
                let _ = self.apply(cx, |ws| ws.move_tab(tab, place));
            }
            Dragged::Session(session) => self.show_at(session, place, cx),
        }
    }

    pub fn look(&self, cx: &App) -> TerminalLook {
        look::terminal_look(&self.settings.settings().terminal, cx)
    }

    // ── The layout ──────────────────────────────────────────────────────

    /// Run one model operation, then — if it changed anything — bring the
    /// windows in line with it and write the layout down. An operation that
    /// changed nothing (a session with no tab gone, a tab selected again) is
    /// not news for the windows.
    pub fn apply<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace) -> R) -> R {
        let (revision, active) = (self.model.revision(), self.model.active_window());
        let result = f(&mut self.model);
        if let Err(broken) = self.model.check() {
            // A broken invariant is a defect of the model, not of the person;
            // the tests are where it is caught.
            panic!("the layout broke an invariant: {broken}");
        }
        // Another window in front is no change of any layout, but it is of
        // what the person looks at: recency and "seen" follow it (S6, S10).
        if self.model.revision() != revision || self.model.active_window() != active {
            self.after_layout_change(cx);
        }
        result
    }

    /// Where a window is now: written down for the next start (W12), and no
    /// more — it changes no layout, so no window is told.
    pub fn set_bounds(&mut self, window: molf_layout::WindowId, bounds: molf_layout::Bounds) {
        if self.model.set_bounds(window, bounds).is_ok() {
            self.save();
        }
    }

    /// Whether the person is looking at this session: its tab is the selected
    /// one of the active group of the active window (S10). Shown in a second,
    /// inactive group is not looking.
    pub fn in_front(&self, session: SessionId) -> bool {
        self.model.front_session() == Some(layout_id(session))
    }

    /// Looked at for real: on view in the window that has the desktop's focus
    /// (S10, S11). Another molf window in front does not count.
    pub fn in_front_focused(&self, session: SessionId, cx: &App) -> bool {
        self.in_front(session)
            && self.handle(self.model.active_window()).is_some_and(|handle| cx.active_window() == Some(handle))
    }

    /// "Finished" and "waiting" hold until the person has seen the session
    /// (S10): it is on view in the focused window, or they typed into it.
    pub fn mark_seen_if_looked_at(&mut self, cx: &mut Context<Self>) {
        let unseen: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|s| s.agent.as_ref().is_some_and(|a| !a.seen))
            .map(|s| s.id)
            .filter(|id| self.in_front_focused(*id, cx))
            .collect();
        for session in unseen {
            self.mark_seen(session, cx);
        }
    }

    pub fn mark_seen(&mut self, session: SessionId, cx: &mut Context<Self>) {
        if self.session(session).and_then(|s| s.agent.as_ref()).is_some_and(|a| !a.seen) {
            self.call(Call::MarkSeen { session }, cx);
        }
    }

    /// One system notification per transition into "waiting" or "finished"
    /// (S11), unless the person is looking at that very session. The mark in
    /// the list and on the tab stays whether or not the desktop shows it.
    fn notify_transition(&mut self, before: Option<&SessionInfo>, now: &SessionInfo, cx: &mut Context<Self>) {
        use molf_proto::AgentState;
        use molf_settings::gui::Notify;
        let Some(agent) = now.agent.as_ref() else { return };
        let was = before.and_then(|s| s.agent.as_ref()).map(|a| (a.state, a.what.clone()));
        // A repeated hook that changes nothing is not a new request.
        if was == Some((agent.state, agent.what.clone())) || agent.seen {
            return;
        }
        let wanted = self.settings.settings().agent.notify;
        let title = match (agent.state, wanted) {
            (AgentState::Waiting, Notify::Waiting | Notify::Done) => t!("notify-waiting", name = now.name.as_str()),
            (AgentState::Done, Notify::Done) => t!("notify-done", name = now.name.as_str()),
            _ => return,
        };
        if self.in_front_focused(now.id, cx) {
            return;
        }
        let session = now.id;
        let Some(handle) = self.handle(self.model.active_window()) else { return };
        let _ = handle.update(cx, |_, window, cx| {
            use gpui_component::WindowExt as _;
            let note = gpui_component::notification::Notification::info(title).in_app_and_system().on_click(move |_, _, cx| {
                // The click shows the session by its id; one that ended
                // meanwhile opens nothing.
                later(cx, move |shell, cx| {
                    if shell.session(session).is_some() {
                        let window = shell.window_of_session(session).unwrap_or(shell.model.active_window());
                        shell.reveal(session, window, cx);
                    }
                });
            });
            window.push_notification(note, cx);
        });
    }

    fn after_layout_change(&mut self, cx: &mut Context<Self>) {
        // The session on view is the most recent one (S6).
        if let Some(session) = self.model.front_session().map(wire_id) {
            self.recent.retain(|s| *s != session);
            self.recent.insert(0, session);
        }
        self.mark_seen_if_looked_at(cx);
        // A tab looked at loses its bell dot (T10).
        let seen: Vec<Entity<TerminalView>> =
            self.views.iter().filter(|(id, _)| self.in_front(**id)).map(|(_, view)| view.clone()).collect();
        for view in seen {
            view.update(cx, |view, cx| {
                if view.bell {
                    view.bell = false;
                    cx.notify();
                }
            });
        }
        self.save();
        cx.notify();
        // Outside the shell's update: a window opening draws at once, and its
        // view reads the shell.
        cx.defer(reconcile);
    }

    fn save(&self) {
        if let Some(writer) = &self.writer {
            writer.save(&WindowsState { version: WindowsState::VERSION, layout: self.model.clone() });
        }
    }

    fn flush(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
    }

    /// The edge the session list goes to when it is shown (`sidebar.side`).
    pub fn list_edge(&self) -> molf_layout::ListEdge {
        match self.settings.settings().sidebar.side {
            molf_settings::gui::Side::Left => molf_layout::ListEdge::Left,
            molf_settings::gui::Side::Right => molf_layout::ListEdge::Right,
        }
    }

    /// The window a session's tab is in, or `None` when it is hidden.
    pub fn window_of_session(&self, session: SessionId) -> Option<molf_layout::WindowId> {
        self.model.window_of(layout_id(session))
    }

    /// The folder a new terminal opens in, from where the person is (S5):
    /// the active tab's live folder, or home from an empty window.
    pub fn cwd_for(&self, window: molf_layout::WindowId) -> PathBuf {
        self.model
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

    fn spawn_program(&mut self, cwd: PathBuf, program: String, args: Vec<String>, place: Place, cx: &mut Context<Self>) {
        self.spawn(cwd, Some(program), args, place, cx);
    }

    fn spawn(&mut self, cwd: PathBuf, program: Option<String>, args: Vec<String>, place: Place, cx: &mut Context<Self>) {
        #[cfg(test)]
        if let Some(next) = self.fake_sessions.as_mut() {
            let id = SessionId(*next);
            *next += 1;
            let info = SessionInfo {
                id,
                ordinal: id.0 as u32,
                incarnation: 1,
                name: format!("session {}", id.0),
                user_name: None,
                cwd: WirePath::new(cwd),
                title: String::new(),
                cols: 80,
                rows: 24,
                lifecycle: molf_proto::Lifecycle::Running,
                foreground: None,
                agent: None,
                history_lost: false,
                attached: false,
                bytes: 0,
            };
            return self.show_spawned(info, place, cx);
        }
        let Some(client) = self.client(cx) else { return };
        let look = self.look(cx);
        let request = Spawn {
            cwd: WirePath::new(cwd),
            program,
            args,
            cols: 80,
            rows: 24,
            name: None,
            colors: Some(vec![look.colors.foreground, look.colors.background]),
            palette: Some(look.colors.palette.to_vec()),
        };
        let reply = client.request(Call::Spawn(request));
        self.pending_spawns += 1;
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |shell, cx| {
                shell.pending_spawns = shell.pending_spawns.saturating_sub(1);
                match result {
                    Ok(CallResult::Spawned { session }) => shell.show_spawned(session, place, cx),
                    Ok(CallResult::Error(error)) => shell.notice(crate::errors::describe(&error), cx),
                    _ => {}
                }
                if shell.pending_spawns == 0 {
                    shell.removed_during_spawn.clear();
                }
            });
        })
        .detach();
    }

    fn show_spawned(&mut self, info: SessionInfo, place: Place, cx: &mut Context<Self>) {
        if self.removed_during_spawn.contains(&info.id) {
            return;
        }
        let id = info.id;
        self.upsert(info, cx);
        // The place was chosen when the terminal was asked for; the group may
        // be gone by the time it arrives, and then it goes where the person
        // is now.
        let place = self.model.still_valid(place);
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

    /// Bring a session into view (S2): raise the window it is open in and
    /// select it; a hidden one opens in the active group of `window`.
    pub fn reveal(&mut self, session: SessionId, window: molf_layout::WindowId, cx: &mut Context<Self>) {
        let id = layout_id(session);
        match self.model.tab_of(id) {
            Some(tab) => {
                self.apply(cx, |ws| ws.select(tab)).ok();
                if let Some((window, _)) = self.model.find_tab(tab)
                    && let Some(handle) = self.handle(window)
                {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                }
            }
            None => self.show_at(session, Place::Window(window), cx),
        }
    }

    fn ensure_view(&mut self, session: SessionId, cx: &mut Context<Self>) {
        if self.views.contains_key(&session) {
            return;
        }
        let Some(info) = self.session(session).cloned() else { return };
        let look = self.look(cx);
        let view = cx.new(|cx| TerminalView::new(info, look, cx));
        let subscription = cx.subscribe(&view, move |shell, _, event: &TerminalEvent, cx| shell.on_terminal_event(session, event, cx));
        self._subscriptions.push(subscription);
        self.views.insert(session, view);
    }

    fn on_terminal_event(&mut self, session: SessionId, event: &TerminalEvent, cx: &mut Context<Self>) {
        match event {
            // Typing into it is looking at it (S10).
            TerminalEvent::Typed => self.mark_seen(session, cx),
            // The tab's bell dot is drawn by the window, from the view.
            TerminalEvent::Focused => cx.notify(),
            TerminalEvent::Retry => self.restart(session, None, cx),
            TerminalEvent::ChooseFolder => {
                let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = paths.await
                        && let Some(folder) = paths.into_iter().next()
                    {
                        let _ = this.update(cx, |shell, cx| shell.restart(session, Some(folder), cx));
                    }
                })
                .detach();
            }
            TerminalEvent::Problem(text) => self.notice(text.clone(), cx),
        }
    }

    /// Retry or Choose folder for a session with no process (DM13).
    fn restart(&mut self, session: SessionId, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        let (Some(client), Some(info)) = (self.client(cx), self.session(session)) else { return };
        let reply = client.request(Call::RestartSession {
            session,
            expected_incarnation: info.incarnation,
            cwd: cwd.map(WirePath::new),
        });
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |shell, cx| match result {
                Ok(CallResult::Spawned { session }) => shell.upsert(session, cx),
                Ok(CallResult::Error(error)) => shell.notice(crate::errors::describe(&error), cx),
                _ => {}
            });
        })
        .detach();
    }

    // ── The list (S2) ───────────────────────────────────────────────────

    /// A name of the person's; `None` gives the automatic one back (S4).
    pub fn rename(&mut self, session: SessionId, name: Option<String>, cx: &mut Context<Self>) {
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.call(Call::Rename { session, name }, cx);
    }

    /// The row moved to `index` (S3).
    pub fn reorder(&mut self, session: SessionId, index: usize, cx: &mut Context<Self>) {
        // Shown at once, confirmed by the daemon's `SessionsReordered`.
        if let Some(from) = self.sessions.iter().position(|s| s.id == session) {
            let row = self.sessions.remove(from);
            self.sessions.insert(index.min(self.sessions.len()), row);
            cx.notify();
        }
        self.call(Call::ReorderSession { session, index: index as u32 }, cx);
    }

    /// Stop: the process ends and the session leaves the list (S2, DM10).
    /// The question about a living agent is the list's to ask, before this.
    pub fn stop(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let expected_incarnation = self.session(session).map(|s| s.incarnation);
        self.call(Call::Kill { session, expected_incarnation }, cx);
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

    /// A call whose answer is handled in its place among the updates (A5).
    pub fn request(&mut self, call: Call, on_reply: impl FnOnce(&mut Shell, CallResult, &mut Context<Shell>) + 'static, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else { return };
        let token = self.next_token;
        self.next_token += 1;
        self.replies.insert(token, Box::new(on_reply));
        self.link.request(&client, call, token);
    }

    fn call(&mut self, call: Call, cx: &mut Context<Self>) {
        #[cfg(test)]
        if self.fake_sessions.is_some() {
            // What the daemon would answer, for the stand without one.
            match call {
                Call::Rename { session, name } => {
                    if let Some(info) = self.sessions.iter_mut().find(|s| s.id == session) {
                        info.user_name = name.clone();
                        info.name = name.unwrap_or_else(|| format!("session {}", session.0));
                    }
                    cx.notify();
                }
                Call::Kill { session, .. } => self.on_update(Update::SessionRemoved { session }, cx),
                _ => {}
            }
            return;
        }
        let Some(client) = self.client(cx) else { return };
        let reply = client.request(call);
        cx.spawn(async move |this, cx| {
            if let Ok(CallResult::Error(error)) = reply.await {
                let _ = this.update(cx, |shell, cx| shell.notice(crate::errors::describe(&error), cx));
            }
        })
        .detach();
    }

    pub fn notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.notices.push(text);
        if self.notices.len() > 5 {
            self.notices.remove(0);
        }
        cx.notify();
    }

    /// The window process ends: the layout is written down, the daemon and
    /// its sessions live on (W9).
    pub fn quit(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        self.save();
        self.flush();
        cx.quit();
    }

    /// `workspace::QuitAndStopSessions` (DM4): the daemon stops with every
    /// session, the window with it; and it is not started again by itself.
    pub fn quit_and_stop(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        self.save();
        self.flush();
        let reply = self.client(cx).map(|client| client.request(Call::Shutdown));
        cx.spawn(async move |_, cx| {
            if let Some(reply) = reply {
                let _ = reply.await;
            }
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    }

    // ── The link ────────────────────────────────────────────────────────

    fn on_link_events(&mut self, batch: Vec<LinkEvent>, cx: &mut Context<Self>) {
        for event in batch {
            match event {
                LinkEvent::Connected(client) => self.on_connected(client, cx),
                LinkEvent::Failed(reason) => {
                    // The reason is a diagnostic; the sentence is ours.
                    eprintln!("daemon: {reason}");
                    self.link_state = LinkState::Failed(reason);
                    self.show_first_window(cx);
                    cx.notify();
                }
                LinkEvent::Closed { intended } => self.on_closed(intended, cx),
                LinkEvent::Update(update) => self.on_update(update, cx),
                LinkEvent::Reply { token, result } => {
                    if let Some(handler) = self.replies.remove(&token) {
                        handler(self, result, cx);
                    }
                }
            }
        }
    }

    fn on_connected(&mut self, client: Arc<Client>, cx: &mut Context<Self>) {
        let new_run = self.run.as_deref() != Some(client.hello.run.as_str());
        self.run = Some(client.hello.run.clone());
        cx.global_mut::<Daemon>().set(Some(client.clone()));

        // The seat first (A4): of two window processes started at the same
        // moment, one keeps the windows and the other hands its request over
        // and leaves.
        let register = client.request(Call::RegisterGui);
        let launch_cwd = self.launch_cwd.clone();
        let first_connect = !self.restored;
        cx.spawn(async move |this, cx| {
            let seated = matches!(register.await, Ok(CallResult::Ok));
            if !seated {
                if first_connect {
                    let request = Call::OpenWindow { request_id: request_id(), cwd: launch_cwd.map(WirePath::new) };
                    // Whatever comes back, this process is done: a lost answer
                    // is not asked again.
                    let _ = client.request(request).await;
                    let _ = cx.update(|cx| cx.quit());
                }
                return;
            }
            let Ok(CallResult::Sessions { sessions }) = client.request(Call::SubscribeSessions).await else { return };
            let _ = this.update(cx, |shell, cx| shell.on_snapshot(sessions, new_run, cx));
        })
        .detach();
    }

    /// A consistent picture of the daemon, and from here on only what follows
    /// it.
    fn on_snapshot(&mut self, sessions: Vec<SessionInfo>, _new_run: bool, cx: &mut Context<Self>) {
        self.sessions = sessions;
        self.link_state = LinkState::Connected;
        if !self.restored {
            self.restore(cx);
        } else {
            self.reconcile_after_reconnect(cx);
        }
        cx.notify();
    }

    /// W12: the saved layout, minus the sessions the daemon no longer has.
    /// No file — one window with one terminal where `molf` was started.
    fn restore(&mut self, cx: &mut Context<Self>) {
        self.restored = true;
        let alive: HashSet<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        let path = self.dirs.windows_state_file();
        let saved = match persist::load::<WindowsState>(&path) {
            Loaded::Ok(state, clearance) => {
                self.writer = Some(Writer::start(clearance));
                Some(state.layout)
            }
            Loaded::Absent(clearance) => {
                self.writer = Some(Writer::start(clearance));
                None
            }
            // Kept aside as evidence and said, and the start is a fresh one:
            // never a silent overwrite.
            Loaded::SetAside { kept_as, reason, clearance } => {
                self.writer = Some(Writer::start(clearance));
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
                self.model = layout.restore(|s| alive.contains(&wire_id(s)));
                false
            }
            None => true,
        };
        for tab in self.model.sessions() {
            self.ensure_view(wire_id(tab), cx);
        }
        self.after_layout_change(cx);
        if fresh {
            // The first window shows its session list; the moved-out ones
            // start without (W8).
            let window = self.model.windows()[0].id;
            let edge = self.list_edge();
            self.apply(cx, |ws| ws.show_list(window, edge)).ok();
            self.spawn_at(self.start_dir.clone(), Place::Window(window), cx);
        }
        if let Some(dir) = self.launch_cwd.take() {
            self.spawn_at(dir, Place::NewWindow { bounds: None }, cx);
        }
    }

    /// Without a daemon there is still a window, saying why.
    fn show_first_window(&mut self, cx: &mut Context<Self>) {
        if self.windows.is_empty() {
            cx.defer(reconcile);
        }
    }

    fn on_closed(&mut self, intended: bool, cx: &mut Context<Self>) {
        cx.global_mut::<Daemon>().set(None);
        for view in self.views.values() {
            view.update(cx, |view, cx| view.connection_changed(false, cx));
        }
        if self.quitting {
            return;
        }
        if intended {
            // Stopped on purpose. A window that merely stayed open does not
            // undo that by starting the service again (DM4).
            self.link_state = LinkState::Stopped;
        } else {
            self.link_state = LinkState::Reconnecting;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RECONNECT_AFTER).await;
                let _ = this.update(cx, |shell, _| {
                    if shell.link_state == LinkState::Reconnecting {
                        shell.link.connect(true);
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
        let alive: HashSet<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        let gone: Vec<molf_layout::SessionId> = self.model.sessions().into_iter().filter(|s| !alive.contains(&wire_id(*s))).collect();
        self.apply(cx, |ws| {
            for session in gone {
                ws.remove_session(session);
            }
        });
        self.views.retain(|id, _| alive.contains(id));
        let look = self.look(cx);
        for (id, view) in &self.views {
            let info = self.sessions.iter().find(|s| s.id == *id).cloned();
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
                if let Some(view) = self.views.get(&delta.session) {
                    view.update(cx, |view, cx| view.apply_delta(&delta, cx));
                }
            }
            Update::Meta(meta) => {
                if let Some(title) = &meta.title
                    && let Some(session) = self.sessions.iter_mut().find(|s| s.id == meta.session)
                {
                    // Kept for the tooltip and the switcher; never a name (S4).
                    session.title = title.clone();
                }
                let behind = meta.bell && !self.in_front(meta.session);
                if let Some(view) = self.views.get(&meta.session) {
                    view.update(cx, |view, cx| {
                        view.apply_meta(&meta, cx);
                        // A dot on a tab nobody is looking at, until it is (T10).
                        if behind && view.look.visual_bell {
                            view.bell = true;
                        }
                    });
                }
                if meta.bell {
                    cx.notify();
                }
            }
            Update::SessionAdded { session } | Update::SessionChanged { session } => self.upsert(session, cx),
            Update::SessionRemoved { session } => {
                if self.pending_spawns > 0 {
                    self.removed_during_spawn.insert(session);
                }
                self.sessions.retain(|s| s.id != session);
                self.views.remove(&session);
                // The tab goes with it, in any window (DM10); the list loses
                // its row whether or not there was a tab.
                self.apply(cx, |ws| ws.remove_session(layout_id(session)));
                cx.notify();
            }
            Update::SessionsReordered { order } => {
                self.sessions.sort_by_key(|s| order.iter().position(|id| *id == s.id).unwrap_or(usize::MAX));
                cx.notify();
            }
            Update::InputRejected { error, .. } => {
                // What was typed did not reach the program. Said, never
                // swallowed — and never sent again by us (PR5).
                self.notice(crate::errors::describe(&error), cx);
            }
            Update::OpenWindow { request_id, cwd } => self.on_open_window(request_id, cwd.map(PathBuf::from), cx),
            Update::ShuttingDown => {
                self.link_state = LinkState::Stopped;
                cx.notify();
            }
            Update::Unknown => {}
        }
    }

    fn upsert(&mut self, session: SessionInfo, cx: &mut Context<Self>) {
        let before = self.session(session.id).cloned();
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(slot) => *slot = session.clone(),
            None => self.sessions.push(session.clone()),
        }
        self.notify_transition(before.as_ref(), &session, cx);
        if session.agent.as_ref().is_some_and(|a| !a.seen) && self.in_front_focused(session.id, cx) {
            self.mark_seen(session.id, cx);
        }
        if let Some(view) = self.views.get(&session.id) {
            view.update(cx, |view, cx| view.set_info(session, cx));
        }
        cx.notify();
    }

    /// A second `molf` handed its request over (A4): a new window with a
    /// terminal in its folder, or, without a folder, the last window raised.
    fn on_open_window(&mut self, request_id: String, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        match cwd {
            Some(dir) => self.spawn_at(dir, Place::NewWindow { bounds: None }, cx),
            None => {
                if let Some(handle) = self.handle(self.model.active_window()) {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                }
            }
        }
        if let Some(client) = self.client(cx) {
            let _ = client.request(Call::WindowOpened { request_id });
        }
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn request_id() -> String {
    format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0))
}

/// Open a GPUI window for every model window that has none; close the GPUI
/// windows whose model window is gone. The model window exists before its
/// GPUI window is asked for, and the tab left its old place in the same model
/// call — the order of W6, kept by construction.
pub fn reconcile(cx: &mut App) {
    let shell = shell(cx);
    let (wanted, open): (Vec<(molf_layout::WindowId, Option<molf_layout::Bounds>)>, Vec<molf_layout::WindowId>) = {
        let s = shell.read(cx);
        (s.model.windows().iter().map(|w| (w.id, w.bounds)).collect(), s.windows.keys().copied().collect())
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
                shell.update(cx, |s, _| s.windows.insert(id, (handle.into(), view)));
            }
            (Err(error), _) => eprintln!("window {id:?} did not open: {error}"),
            _ => {}
        }
    }
    let gone: Vec<AnyWindowHandle> = shell.update(cx, |s, _| {
        let gone: Vec<molf_layout::WindowId> = s.windows.keys().filter(|id| !wanted.iter().any(|(w, _)| w == *id)).copied().collect();
        gone.into_iter().filter_map(|id| s.windows.remove(&id)).map(|(handle, _)| handle).collect()
    });
    for handle in gone {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    // A hidden tab stops costing screens; shown again, its view attaches on
    // its first frame (DM8).
    let hidden: Vec<Entity<TerminalView>> = {
        let s = shell.read(cx);
        let shown: HashSet<SessionId> = s.model.sessions().into_iter().map(wire_id).collect();
        s.views.iter().filter(|(id, _)| !shown.contains(*id)).map(|(_, view)| view.clone()).collect()
    };
    for view in hidden {
        view.update(cx, |view, cx| view.detach(cx));
    }
}
