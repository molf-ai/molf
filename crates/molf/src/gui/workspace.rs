//! The window process's own state (A3): windows, tabs, what is shown where —
//! and a mirror of what the daemon says about sessions and projects.
//!
//! Nothing about the map is decided here. Projects, homes, names, the
//! "elsewhere" mark and an agent's state arrive from the daemon and are shown
//! as they come (P29); what a person does to them goes back as a call (P30).
//! What *is* decided here is layout: which tab sits in which window, which
//! sessions are shown at all, where Files and Source Control are looking. That
//! is what `windows.json` keeps.

#[path = "git_bridge.rs"]
mod git_bridge;
#[path = "git_operations.rs"]
mod git_operations;

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures::StreamExt as _;
use gpui::{
    AnyView, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EventEmitter, Focusable as _, Hsla,
    SharedString, WeakEntity, WindowBounds, WindowOptions, point, px, size,
};
use gpui_component::{
    ActiveTheme as _, Root, TitleBar,
    dock::{DockArea, DockPlacement, InsertTarget, PanelId, panel_handle},
};
use molf_client::Client;
use molf_model::persist::{Loaded, Versioned, Writer};
use molf_proto::{
    AgentState, Call, CallResult, Encoding, Lifecycle, MapSnapshot, ProjectInfo, SessionId, SessionInfo, Spawn, Update,
    WirePath,
};
use molf_settings::{GuiSettings, Store, paths::Dirs};

use super::{
    daemon::Daemon,
    dock_skin::{AgentDot, GroupBounds, TabInfo, TabRegistry},
    link::{Link, LinkEvent, RECONNECT_AFTER},
    look::{self, TerminalLook},
    state::{FilesPanelState, GitPanelState, TabAddress, TabId, TabState, WindowId, WindowState, WindowsState},
    tabs::{Removal, TabPanel},
    terminal::{TerminalEvent, TerminalView},
    window::WindowView,
};
use crate::t;

/// How many project colours the daemon deals out (its `PROJECT_COLORS`).
const PROJECT_COLORS: usize = 8;

/// Where a new window opens when nothing says otherwise.
const DEFAULT_BOUNDS: [f32; 4] = [120., 80., 1280., 800.];

/// Screen updates are folded in batches this far apart at most: a burst of
/// deltas becomes one repaint instead of one per delta.
const BATCH: Duration = Duration::from_millis(4);

#[derive(Debug, Clone, PartialEq)]
pub enum LinkState {
    Connecting,
    Connected,
    /// Lost, and being looked for again.
    Reconnecting,
    /// The daemon said it was stopping on purpose: not started again (PR16).
    Stopped,
    Failed(String),
}

/// The map changed: projects, sessions, names, marks, agent states. The list
/// redraws on this and on nothing else (D20).
pub struct MapChanged;

/// Something for the status bar to say.
pub struct Notice(pub String);

/// `daemon.json` changed; the Settings tab re-reads it.
pub struct DaemonSettingsChanged;

pub enum TabContent {
    Terminal(Entity<TerminalView>),
    /// A file, a diff or Markdown: one read-only viewer for all three (V1).
    Document(Entity<super::viewer::DocumentView>),
    Settings(Entity<super::settings_tab::SettingsTab>),
    Keymap(Entity<super::keymap_tab::KeymapTab>),
}

impl TabContent {
    pub fn terminal(&self) -> Option<&Entity<TerminalView>> {
        match self {
            TabContent::Terminal(view) => Some(view),
            _ => None,
        }
    }
}

pub struct Tab {
    pub id: TabId,
    pub address: TabAddress,
    /// The window that shows it; `None` for a session whose tab was closed and
    /// which runs on in the list (D23, P34).
    pub window: Option<WindowId>,
    pub panel: Entity<TabPanel>,
    pub content: TabContent,
}

impl Tab {
    pub fn session(&self) -> Option<SessionId> {
        match &self.address {
            TabAddress::Terminal { session } => Some(*session),
            _ => None,
        }
    }
}

/// Where a new terminal comes from (P31): the visible source of the command
/// decides the folder and the home, and nothing else does.
#[derive(Debug, Clone)]
pub struct Source {
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
pub struct SplitFrom {
    pub beside: TabId,
    pub placement: gpui_component::Placement,
}

pub struct WindowRecord {
    pub handle: Option<AnyWindowHandle>,
    pub view: Option<WeakEntity<WindowView>>,
    pub dock: Option<Entity<DockArea>>,
    pub groups: GroupBounds,
    pub bounds: [f32; 4],
    pub dock_state: Option<serde_json::Value>,
    pub active_tab: Option<TabId>,
    restore_active: Option<TabId>,
    pub git: GitPanelState,
    pub git_context: Option<u32>,
    pub files: FilesPanelState,
    /// Tabs waiting for this window's dock to exist.
    pub pending: Vec<(TabId, Option<SplitFrom>)>,
    /// A torn-off window opens with its docks folded (W23).
    pub docks_closed: bool,
    /// The window a lone tab here was taken from, for "put back" (W22).
    pub came_from: Option<WindowId>,
    pub projects_panel: Option<WeakEntity<super::panels::projects::ProjectsPanel>>,
    pub files_panel: Option<WeakEntity<super::panels::files::FilesPanel>>,
    pub git_panel: Option<WeakEntity<super::panels::git::GitPanel>>,
}

pub struct Workspace {
    pub dirs: Dirs,
    pub settings: Store<GuiSettings>,
    pub link_state: LinkState,
    link: Link,
    /// Identifies the daemon run we are talking to; another value after a
    /// reconnect means every incarnation and subscription we held is void.
    run: Option<String>,
    pub sessions: Vec<SessionInfo>,
    pub map: MapSnapshot,
    pub tabs: BTreeMap<TabId, Tab>,
    by_session: HashMap<SessionId, TabId>,
    pending_spawns: usize,
    // Only needed while replies may race SessionRemoved; cleared once all
    // outstanding launches have answered, not a lifetime tombstone archive.
    removed_during_spawn: std::collections::HashSet<SessionId>,
    pub windows: BTreeMap<WindowId, WindowRecord>,
    /// The window that was in front last, to raise on `molf` with no DIR (A1).
    pub last_active: Option<WindowId>,
    pub git_operations: HashMap<PathBuf, molf_proto::GitOperation>,
    git_commit_messages: HashMap<String, String>,
    pub commit_drafts: BTreeMap<PathBuf, String>,
    /// Sessions by when they were last looked at, newest first (P20).
    pub recent: Vec<SessionId>,
    pub problems: Vec<String>,
    pub config_problems: Vec<String>,
    pub(super) config_watch: Option<molf_settings::watch::Watch>,
    dir_watches: HashMap<(PathBuf, PathBuf), usize>,
    git_control: Option<git_bridge::Control>,
    next_git_context: u32,
    /// Open documents by the id the daemon knows them under, so an update
    /// finds its viewer and a late one finds nobody (V3).
    pub documents: HashMap<u64, WeakEntity<super::viewer::DocumentView>>,
    next_document: u64,
    deferred_documents: Vec<(TabId, TabAddress, WindowId, u32, Option<f32>)>,
    pub keymap: molf_keymap::Keymap,
    pub daemon_settings: Option<molf_proto::DaemonSettingsSnapshot>,
    saved: Option<WindowsState>,
    writer: Writer,
    next_tab: u64,
    next_window: u64,
    /// `molf DIR`: one more window in that folder once the daemon answers.
    launch_cwd: Option<PathBuf>,
    /// The folder `molf` was started from, for the very first session (P38).
    start_dir: PathBuf,
    restored: bool,
    quitting: bool,
}

impl EventEmitter<MapChanged> for Workspace {}
impl EventEmitter<Notice> for Workspace {}
impl EventEmitter<DaemonSettingsChanged> for Workspace {}

impl Workspace {
    pub fn new(dirs: Dirs, settings: Store<GuiSettings>, keymap: molf_keymap::Keymap, launch_cwd: Option<PathBuf>, json: bool, cx: &mut Context<Self>) -> Self {
        let mut problems = Vec::new();
        let saved = match molf_model::persist::load::<WindowsState>(&dirs.windows_state_file()) {
            Loaded::Ok(state) => Some(state),
            Loaded::Absent => None,
            // Kept aside as evidence, said out loud, and the start is a safe
            // one: never a silent overwrite (ST8).
            Loaded::Unusable { kept_as, reason } => {
                problems.push(t!("state-unusable", path = kept_as.display().to_string(), reason = reason));
                None
            }
        };
        let encoding = if json { Encoding::Json } else { Encoding::MessagePack };
        let (link, mut events) = Link::new(dirs.clone(), encoding);

        // The one place a foreign thread's news enters GPUI (A7). Whatever has
        // piled up is taken in one go: forty deltas of a build scrolling by
        // are one repaint, not forty.
        cx.spawn(async move |this, cx| {
            while let Some(first) = events.next().await {
                let mut batch = vec![first];
                while let Ok(Some(next)) = events.try_next() {
                    batch.push(next);
                }
                if this.update(cx, |ws, cx| ws.on_link_events(batch, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(BATCH).await;
            }
        })
        .detach();

        link.connect(true);
        let start_dir = std::env::current_dir().ok().and_then(|d| std::fs::canonicalize(d).ok()).unwrap_or_else(home_dir);
        let (next_tab, next_window) = saved.as_ref().map(|s| (s.next_tab.max(1), s.next_window.max(1))).unwrap_or((1, 1));
        Self {
            writer: Writer::start(dirs.windows_state_file()),
            dirs,
            settings,
            link_state: LinkState::Connecting,
            link,
            run: None,
            sessions: Vec::new(),
            map: MapSnapshot::default(),
            tabs: BTreeMap::new(),
            by_session: HashMap::new(),
            pending_spawns: 0,
            removed_during_spawn: Default::default(),
            windows: BTreeMap::new(),
            last_active: saved.as_ref().and_then(|s| s.last_active).map(WindowId),
            git_operations: HashMap::new(),
            git_commit_messages: HashMap::new(),
            commit_drafts: saved.as_ref().map(|s| s.commit_drafts.clone()).unwrap_or_default(),
            recent: Vec::new(),
            problems,
            config_problems: Vec::new(),
            config_watch: None,
            dir_watches: HashMap::new(),
            git_control: None,
            next_git_context: 1,
            documents: HashMap::new(),
            next_document: 1,
            deferred_documents: Vec::new(),
            keymap,
            daemon_settings: None,
            saved,
            next_tab,
            next_window,
            launch_cwd,
            start_dir,
            restored: false,
            quitting: false,
        }
    }

    pub fn client(&self, cx: &App) -> Option<Arc<Client>> {
        cx.global::<Daemon>().client()
    }

    pub fn connected(&self) -> bool {
        self.link_state == LinkState::Connected
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionInfo> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn project(&self, root: &Path) -> Option<&ProjectInfo> {
        self.map.projects.iter().find(|p| p.root.as_path() == root)
    }

    pub fn tab_of(&self, session: SessionId) -> Option<&Tab> {
        self.by_session.get(&session).and_then(|id| self.tabs.get(id))
    }

    /// A project's colour out of the theme's own hues, so that it follows the
    /// theme and every window agrees on it (P3).
    pub fn project_color(&self, index: u8, cx: &App) -> Hsla {
        let theme = cx.theme();
        let hues = [theme.blue, theme.green, theme.magenta, theme.yellow, theme.cyan, theme.red, theme.blue_light, theme.green_light];
        hues[index as usize % PROJECT_COLORS]
    }

    pub fn look(&self, cx: &App) -> TerminalLook {
        look::terminal_look(&self.settings.settings().terminal, cx)
    }

    // ------------------------------------------------------------ the link

    fn on_link_events(&mut self, batch: Vec<LinkEvent>, cx: &mut Context<Self>) {
        for event in batch {
            match event {
                LinkEvent::Connected(client) => self.on_connected(client, cx),
                LinkEvent::Failed(reason) => {
                    // The reason is a diagnostic; the sentence is ours (L5).
                    eprintln!("daemon: {reason}");
                    self.link_state = LinkState::Failed(reason);
                    cx.notify();
                }
                LinkEvent::Closed { intended } => self.on_closed(intended, cx),
                LinkEvent::Update(update) => self.on_update(update, cx),
            }
        }
    }

    fn on_connected(&mut self, client: Arc<Client>, cx: &mut Context<Self>) {
        let new_run = self.run.as_deref() != Some(client.hello.run.as_str());
        self.run = Some(client.hello.run.clone());
        cx.global_mut::<Daemon>().set(Some(client.clone()));

        // The seat first (A4): of two windows started at the same moment, one
        // is the GUI and the other hands its request over and leaves.
        let register = client.request(Call::RegisterGui);
        let launch_cwd = self.launch_cwd.clone();
        let first_connect = !self.restored;
        cx.spawn(async move |this, cx| {
            let seated = matches!(register.await, Ok(CallResult::Ok));
            if !seated {
                if first_connect {
                    let request = Call::OpenWindow { request_id: request_id(), cwd: launch_cwd.map(WirePath::new) };
                    // Whatever comes back, this process is done: a lost
                    // answer is not asked again (A4).
                    let _ = client.request(request).await;
                    let _ = cx.update(|cx| cx.quit());
                }
                return;
            }
            let Ok(CallResult::Sessions { sessions, map }) = client.request(Call::SubscribeSessions).await else { return };
            let _ = this.update(cx, |ws, cx| ws.on_snapshot(sessions, map, new_run, cx));
            if let Ok(CallResult::DaemonSettings(snapshot)) = client.request(Call::DaemonSettings).await {
                let _ = this.update(cx, |ws, cx| ws.daemon_settings_changed(snapshot, cx));
            }
        })
        .detach();
    }

    /// A consistent picture of the daemon, and from here on only what follows
    /// it (PR11).
    fn on_snapshot(&mut self, sessions: Vec<SessionInfo>, map: MapSnapshot, new_run: bool, cx: &mut Context<Self>) {
        self.sessions = sessions;
        self.map = map;
        self.link_state = LinkState::Connected;
        self.git_check_operations(cx);
        if !self.restored {
            self.restored = true;
            self.restore(cx);
        } else {
            self.reconcile_after_reconnect(new_run, cx);
        }
        cx.emit(MapChanged);
        cx.notify();
    }

    fn on_closed(&mut self, intended: bool, cx: &mut Context<Self>) {
        self.git_control = None;
        for operation in self.git_operations.values_mut() {
            if operation.outcome == molf_proto::GitOutcome::Running {
                operation.outcome = molf_proto::GitOutcome::Unknown;
            }
        }
        cx.global_mut::<Daemon>().set(None);
        for tab in self.tabs.values() {
            match &tab.content {
                TabContent::Terminal(view) => view.update(cx, |view, cx| view.connection_changed(false, cx)),
                TabContent::Document(view) => view.update(cx, |view, cx| view.connection_changed(false, cx)),
                TabContent::Settings(_) | TabContent::Keymap(_) => {}
            }
        }
        if self.quitting {
            return;
        }
        if intended {
            // Stopped on purpose. A window that merely stayed open does not
            // undo that by starting the service again (PR16, W28).
            self.link_state = LinkState::Stopped;
        } else {
            self.link_state = LinkState::Reconnecting;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RECONNECT_AFTER).await;
                let _ = this.update(cx, |ws, _| {
                    if ws.link_state == LinkState::Reconnecting {
                        ws.link.connect(true);
                    }
                });
            })
            .detach();
        }
        cx.emit(MapChanged);
        cx.notify();
    }

    /// The person asked for the daemon again after it was stopped.
    pub fn start_daemon(&mut self, cx: &mut Context<Self>) {
        self.link_state = LinkState::Connecting;
        self.link.connect(true);
        cx.notify();
    }

    /// After a reconnect every subscription is made again. Sessions the daemon
    /// no longer has lose their tabs; a new run means new processes, which the
    /// views learn from the incarnations in the snapshot (PR16).
    fn reconcile_after_reconnect(&mut self, _new_run: bool, cx: &mut Context<Self>) {
        let gone: Vec<TabId> = self
            .tabs
            .values()
            .filter(|tab| tab.session().is_some_and(|s| self.session(s).is_none()))
            .map(|tab| tab.id)
            .collect();
        for tab in gone {
            self.drop_tab(tab, cx);
        }
        let look = self.look(cx);
        for tab in self.tabs.values() {
            match &tab.content {
                TabContent::Terminal(view) => {
                    let info = tab.session().and_then(|s| self.session(s)).cloned();
                    view.update(cx, |view, cx| {
                        if let Some(info) = info {
                            view.set_info(info, cx);
                        }
                        view.set_look(look.clone(), cx);
                        view.connection_changed(true, cx);
                    });
                }
                // Every document is opened again: the ids and revisions of
                // the old connection mean nothing to a new one (PR16).
                TabContent::Document(view) => view.update(cx, |view, cx| view.connection_changed(true, cx)),
                TabContent::Settings(_) | TabContent::Keymap(_) => {}
            }
        }
    }

    fn on_update(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Screen { delta } => {
                if let Some(view) = self.tab_of(delta.session).and_then(|t| t.content.terminal()) {
                    view.update(cx, |view, cx| view.apply_delta(&delta, cx));
                }
            }
            Update::Meta(meta) => {
                if let Some(title) = &meta.title
                    && let Some(session) = self.sessions.iter_mut().find(|s| s.id == meta.session)
                {
                    // The title is kept for the tooltip and the switcher and
                    // repaints neither the list nor the tab (P13).
                    session.title = title.clone();
                }
                if let Some(view) = self.tab_of(meta.session).and_then(|t| t.content.terminal()) {
                    view.update(cx, |view, cx| view.apply_meta(&meta, cx));
                }
                if meta.bell {
                    cx.notify();
                }
            }
            Update::SessionAdded { session } | Update::SessionChanged { session } => self.upsert_session(session, cx),
            Update::SessionExited { .. } => {}
            Update::SessionRemoved { session } => {
                if self.pending_spawns > 0 {
                    self.removed_during_spawn.insert(session);
                }
                self.sessions.retain(|s| s.id != session);
                self.recent.retain(|s| *s != session);
                if let Some(tab) = self.by_session.get(&session).copied() {
                    self.drop_tab(tab, cx);
                }
                cx.emit(MapChanged);
                cx.notify();
            }
            Update::Map { map } => {
                self.map = map;
                cx.emit(MapChanged);
                cx.notify();
            }
            Update::InputRejected { error, .. } => {
                // What was typed did not reach the program. Said, never
                // swallowed — and never sent again by us (PR12).
                cx.emit(Notice(crate::errors::describe(&error)));
            }
            Update::OpenWindow { request_id, cwd } => self.on_open_window(request_id, cwd.map(PathBuf::from), cx),
            Update::ShuttingDown => {
                self.link_state = LinkState::Stopped;
                cx.notify();
            }
            // Git, documents, directories and daemon settings are routed by
            // the panels and viewers that asked for them.
            other => super::routes::deliver(self, other, cx),
        }
    }

    fn upsert_session(&mut self, session: SessionInfo, cx: &mut Context<Self>) {
        let before = self.sessions.iter().find(|s| s.id == session.id).cloned();
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(slot) => *slot = session.clone(),
            None => self.sessions.push(session.clone()),
        }
        if let Some(view) = self.tab_of(session.id).and_then(|t| t.content.terminal()) {
            view.update(cx, |view, cx| view.set_info(session.clone(), cx));
        }
        super::notify::agent_changed(self, before.as_ref(), &session, cx);
        // An agent finishing in the tab the person is looking at is seen at
        // once; anywhere else it waits to be looked at (P36).
        if session.agent.as_ref().is_some_and(|a| !a.seen) && self.is_in_front(session.id, cx) {
            self.mark_seen(session.id, cx);
        }
        cx.emit(MapChanged);
        cx.notify();
    }

    /// Whether the session is the active tab of the focused window — the only
    /// thing that counts as "the person is looking at it" (P33, P36).
    pub fn is_in_front(&self, session: SessionId, cx: &App) -> bool {
        let Some(tab) = self.tab_of(session) else { return false };
        let Some(record) = tab.window.and_then(|w| self.windows.get(&w)) else { return false };
        record.active_tab == Some(tab.id) && record.handle.is_some_and(|handle| cx.active_window() == Some(handle))
    }

    pub fn mark_seen(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let unseen = self.session(session).and_then(|s| s.agent.as_ref()).is_some_and(|a| !a.seen);
        if unseen && let Some(client) = self.client(cx) {
            let _ = client.request(Call::MarkSeen { session });
        }
    }

    // ------------------------------------------------------------ persistence

    fn snapshot(&self, cx: &App) -> WindowsState {
        WindowsState {
            version: WindowsState::VERSION,
            windows: self
                .windows
                .iter()
                .map(|(id, record)| WindowState {
                    id: id.0,
                    bounds: Some(record.bounds),
                    dock: record
                        .dock
                        .as_ref()
                        .and_then(|dock| serde_json::to_value(dock.read(cx).dump(cx)).ok())
                        .or_else(|| record.dock_state.clone()),
                    tabs: self
                        .tabs
                        .values()
                        .filter(|tab| tab.window == Some(*id))
                        .map(|tab| {
                            let (top_line, preview_offset) = match &tab.content {
                                TabContent::Document(view) => {
                                    let view = view.read(cx);
                                    (view.top_line(cx), Some(view.preview_offset()))
                                }
                                _ => (0, None),
                            };
                            TabState { id: tab.id, address: tab.address.clone(), top_line, preview_offset }
                        })
                        .collect(),
                    active: record.active_tab,
                    git: record.git.clone(),
                    files: record.files.clone(),
                })
                .collect(),
            last_active: self.last_active.map(|w| w.0),
            commit_drafts: self.commit_drafts.clone(),
            next_tab: self.next_tab,
            next_window: self.next_window,
        }
    }

    /// Incremental by construction (W17): every change of layout ends here,
    /// and the writer debounces. Nothing of a terminal's output and nothing of
    /// a file's content is in what is written (ST5).
    pub fn save(&self, cx: &App) {
        if self.restored && !self.quitting {
            self.writer.save(&self.snapshot(cx));
        }
    }

    // ------------------------------------------------------------ restore (W27, ST11)

    fn restore(&mut self, cx: &mut Context<Self>) {
        let saved = self.saved.take();
        let mut opened = false;
        if let Some(saved) = saved {
            for window in saved.windows {
                let id = WindowId(window.id);
                self.next_window = self.next_window.max(window.id + 1);
                let mut record = self.new_record(window.bounds.unwrap_or(DEFAULT_BOUNDS));
                record.dock_state = window.dock;
                record.git = window.git;
                record.files = window.files;
                self.windows.insert(id, record);
                for tab in window.tabs {
                    self.next_tab = self.next_tab.max(tab.id.0 + 1);
                    // A session the daemon no longer has is not replaced by
                    // another one that happens to look alike (W27).
                    let session = match tab.address {
                        TabAddress::Terminal { session } => session,
                        // A viewer comes back by its address; what it shows
                        // is read again from the daemon, and a file that is
                        // gone shows as missing rather than vanishing (V10).
                        other => {
                            self.deferred_documents.push((tab.id, other, id, tab.top_line, tab.preview_offset));
                            continue;
                        }
                    };
                    if self.session(session).is_none() || self.by_session.contains_key(&session) {
                        continue;
                    }
                    self.make_terminal_tab(tab.id, session, Some(id), cx);
                    self.windows.get_mut(&id).expect("just inserted").pending.push((tab.id, None));
                }
                let active = window.active.filter(|tab| self.tabs.contains_key(tab)
                    || self.deferred_documents.iter().any(|(pending, _, owner, _, _)| pending == tab && *owner == id));
                let record = self.windows.get_mut(&id).expect("just inserted");
                record.active_tab = active;
                record.restore_active = active;
                self.open_window(id, cx);
                opened = true;
            }
        }

        // `molf DIR`: whatever was restored comes back, and one more window
        // opens in DIR with a free session, in front (A1). With nothing to
        // restore that window is the only one: an empty first window beside
        // it would be a window nobody asked for.
        if let Some(cwd) = self.launch_cwd.take() {
            let id = self.add_window(offset(DEFAULT_BOUNDS, self.windows.len()), cx);
            self.new_terminal(id, Source { cwd, home: None }, None, cx);
            self.last_active = Some(id);
        } else if !opened {
            // The first start, or nothing worth restoring: one window. With no
            // sessions at all, one free session where molf was started (P38);
            // sessions a command line left behind stay hidden in the list.
            let id = self.add_window(DEFAULT_BOUNDS, cx);
            if self.sessions.is_empty() {
                let cwd = self.start_dir.clone();
                self.new_terminal(id, Source { cwd, home: None }, None, cx);
            }
        }
        self.save(cx);
    }

    /// Somebody ran `molf` or `molf DIR` while this process holds the seat.
    fn on_open_window(&mut self, request_id: String, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        match cwd {
            Some(cwd) => {
                let id = self.add_window(offset(DEFAULT_BOUNDS, self.windows.len()), cx);
                self.new_terminal(id, Source { cwd, home: None }, None, cx);
            }
            // No DIR: the window that was in front last comes to the front,
            // and no session is made (A1).
            None => {
                let target = self.last_active.filter(|w| self.windows.contains_key(w)).or_else(|| self.windows.keys().next().copied());
                match target {
                    Some(id) => self.raise(id, cx),
                    None => drop(self.add_window(DEFAULT_BOUNDS, cx)),
                }
            }
        }
        // The confirmation is what lets the other process leave knowing the
        // window exists.
        if let Some(client) = self.client(cx) {
            let _ = client.request(Call::WindowOpened { request_id });
        }
    }

    // ------------------------------------------------------------ windows

    fn new_record(&self, bounds: [f32; 4]) -> WindowRecord {
        WindowRecord {
            handle: None,
            view: None,
            dock: None,
            groups: Default::default(),
            bounds,
            dock_state: None,
            active_tab: None,
            restore_active: None,
            git: Default::default(),
            git_context: None,
            files: Default::default(),
            pending: Vec::new(),
            docks_closed: false,
            came_from: None,
            projects_panel: None,
            files_panel: None,
            git_panel: None,
        }
    }

    pub fn add_window(&mut self, bounds: [f32; 4], cx: &mut Context<Self>) -> WindowId {
        let id = WindowId(self.next_window);
        self.next_window += 1;
        let record = self.new_record(bounds);
        self.windows.insert(id, record);
        self.open_window(id, cx);
        id
    }

    fn open_window(&mut self, id: WindowId, cx: &mut Context<Self>) {
        self.open_window_with_tab(id, None, cx);
    }

    fn open_window_with_tab(&mut self, id: WindowId, transfer: Option<TabId>, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get(&id) else { return };
        let [x, y, w, h] = record.bounds;
        let bounds = Bounds::new(point(px(x), px(y)), size(px(w.max(480.)), px(h.max(320.))));
        let workspace = cx.entity();
        let numbered = self.windows.len() > 1;
        let mut titlebar = TitleBar::title_bar_options();
        titlebar.title = Some(window_title(id, numbered).into());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(480.), px(320.))),
            titlebar: Some(titlebar),
            #[cfg(target_os = "linux")]
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            #[cfg(target_os = "linux")]
            window_decorations: Some(gpui::WindowDecorations::Client),
            ..TitleBar::window_options()
        };
        // Deferred: a window cannot be opened from inside an entity update
        // that the new window's own constructor will want to read.
        cx.defer(move |cx| {
            let opened = cx.open_window(options, |window, cx| {
                let view = cx.new(|cx| WindowView::new(id, workspace.clone(), window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            });
            match opened {
                Ok(handle) => workspace.update(cx, |ws, cx| {
                    if let Some(record) = ws.windows.get_mut(&id) {
                        record.handle = Some(handle.into());
                    }
                    if let Some(tab) = transfer {
                        ws.move_tab_now(tab, id, cx);
                    }
                    ws.finish_restoring_window(id, cx);
                    ws.retitle(cx);
                    // A window that exists is part of the layout from this
                    // moment, not from its first resize: a crash right after a
                    // tear-off must bring both windows back (W16, W27).
                    ws.save(cx);
                }),
                Err(error) => {
                    eprintln!("window not opened: {error}");
                    // The tabs it was to show go back to being hidden
                    // sessions: nothing is closed or killed for it (W22).
                    workspace.update(cx, |ws, cx| ws.forget_window(id, cx));
                }
            }
        });
    }

    /// `molf`, and from two windows on `molf — N` (W23).
    fn retitle(&mut self, cx: &mut Context<Self>) {
        let numbered = self.windows.len() > 1;
        for (id, record) in &self.windows {
            if let Some(handle) = record.handle {
                let title = window_title(*id, numbered);
                let _ = handle.update(cx, |_, window, _| window.set_window_title(&title));
            }
        }
    }

    pub fn raise(&mut self, id: WindowId, cx: &mut Context<Self>) {
        if let Some(handle) = self.windows.get(&id).and_then(|r| r.handle) {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    pub fn other_windows(&self, here: WindowId) -> Vec<WindowId> {
        self.windows.keys().copied().filter(|w| *w != here).collect()
    }

    pub fn window_registered(&mut self, id: WindowId, view: WeakEntity<WindowView>, dock: Entity<DockArea>, groups: GroupBounds) -> Vec<(TabId, Option<SplitFrom>)> {
        let Some(record) = self.windows.get_mut(&id) else { return Vec::new() };
        record.view = Some(view);
        record.dock = Some(dock);
        record.groups = groups;
        std::mem::take(&mut record.pending)
    }

    pub fn window_bounds_changed(&mut self, id: WindowId, bounds: [f32; 4], cx: &mut Context<Self>) {
        if let Some(record) = self.windows.get_mut(&id)
            && record.bounds != bounds
        {
            record.bounds = bounds;
            self.save(cx);
        }
    }

    pub fn window_focused(&mut self, id: WindowId, cx: &mut Context<Self>) {
        self.last_active = Some(id);
        if let Some(session) = self.windows.get(&id).and_then(|r| r.active_tab).and_then(|t| self.tabs.get(&t)).and_then(Tab::session) {
            self.mark_seen(session, cx);
        }
    }

    /// The platform window is gone. With other windows alive its tabs become
    /// closed tabs — sessions run on (P28); the last window going is the
    /// process going, with the layout written first (W25).
    pub fn window_closed(&mut self, id: WindowId, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        if self.windows.len() <= 1 {
            self.quit(cx);
            return;
        }
        self.forget_window(id, cx);
    }

    fn forget_window(&mut self, id: WindowId, cx: &mut Context<Self>) {
        self.git_window_closed(id, cx);
        let here: Vec<TabId> = self.tabs.values().filter(|t| t.window == Some(id)).map(|t| t.id).collect();
        for tab in here {
            self.hide_or_drop(tab, true, cx);
        }
        self.windows.remove(&id);
        if self.last_active == Some(id) {
            self.last_active = self.windows.keys().next().copied();
        }
        self.retitle(cx);
        cx.emit(MapChanged);
        self.save(cx);
        cx.notify();
    }

    /// A window with nothing shown closes itself, except the last one: it
    /// stays, empty, for the sake of the list (W25, D23).
    fn close_window_if_empty(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let empty = !self.tabs.values().any(|t| t.window == Some(id));
        if !empty {
            return;
        }
        if self.windows.len() > 1 {
            if let Some(handle) = self.windows.get(&id).and_then(|r| r.handle) {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
            self.forget_window(id, cx);
        } else if let Some(view) = self.windows.get(&id).and_then(|r| r.view.clone()).and_then(|v| v.upgrade())
            && let Some(handle) = self.windows.get(&id).and_then(|r| r.handle)
        {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| view.update(cx, |view, cx| view.focus_after_close(window, cx)));
            });
        }
    }

    /// Closes the windows; the daemon and its sessions live on (DM4, W25).
    pub fn quit(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        let state = self.snapshot(cx);
        self.quitting = true;
        self.writer.save(&state);
        self.writer.flush();
        cx.quit();
    }

    /// The one way to end everything at once (DM5).
    pub fn quit_and_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(client) = self.client(cx) {
            let reply = client.request(Call::Shutdown);
            cx.spawn(async move |this, cx| {
                let _ = reply.await;
                let _ = this.update(cx, |ws, cx| ws.quit(cx));
            })
            .detach();
        } else {
            self.quit(cx);
        }
    }

    // ------------------------------------------------------------ tabs

    fn make_terminal_tab(&mut self, id: TabId, session: SessionId, window: Option<WindowId>, cx: &mut Context<Self>) {
        let Some(info) = self.session(session).cloned() else { return };
        let look = self.look(cx);
        let view = cx.new(|cx| TerminalView::new(info, look, cx));
        cx.subscribe(&view, move |ws, _, event: &TerminalEvent, cx| ws.on_terminal_event(session, event, cx)).detach();
        let focus = view.focus_handle(cx);
        let workspace = cx.entity();
        let panel = cx.new(|_| TabPanel::new(id, window.unwrap_or(WindowId(0)), AnyView::from(view.clone()), focus, workspace));
        let weak = cx.weak_entity();
        let registered = panel_id(&panel, cx);
        TabRegistry::register(cx, registered, move |cx| {
            weak.upgrade().and_then(|ws| ws.read(cx).describe_tab(id, cx))
        });
        self.by_session.insert(session, id);
        self.tabs.insert(
            id,
            Tab { id, address: TabAddress::Terminal { session }, window, panel, content: TabContent::Terminal(view) },
        );
    }

    /// What the tab strip draws for a tab (W19): the name from the ladder,
    /// never the terminal's title (P13).
    fn describe_tab(&self, id: TabId, cx: &App) -> Option<TabInfo> {
        let tab = self.tabs.get(&id)?;
        match &tab.content {
            TabContent::Terminal(_) => {}
            TabContent::Document(view) => return Some(view.read(cx).describe(cx)),
            TabContent::Settings(view) => return Some(view.read(cx).describe(cx)),
            TabContent::Keymap(view) => return Some(view.read(cx).describe(cx)),
        }
        let session = tab.session().and_then(|s| self.session(s))?;
        let project = session.home.as_ref().and_then(|home| self.project(home.as_path()));
        let bell = tab.content.terminal().is_some_and(|view| view.read(cx).bell);
        let name = if session.name.is_empty() { t!("tab-untitled") } else { session.name.clone() };
        Some(TabInfo {
            label: SharedString::from(name),
            tooltip: Some(SharedString::from(session.cwd.display())),
            color: project.map(|p| self.project_color(p.color, cx)),
            agent: session.agent.as_ref().map(|agent| match (agent.state, agent.seen) {
                (AgentState::Waiting, _) => AgentDot::Waiting,
                (AgentState::Done, false) => AgentDot::Done,
                (AgentState::Done, true) | (AgentState::Present, _) => AgentDot::Present,
                (AgentState::Working, _) => AgentDot::Working,
                (AgentState::Unknown, _) => AgentDot::Unknown,
            }),
            bell,
            dimmed: !session.lifecycle.is_running() || !self.connected(),
        })
    }

    fn on_terminal_event(&mut self, session: SessionId, event: &TerminalEvent, cx: &mut Context<Self>) {
        match event {
            // Typing into a session is looking at it (P36).
            TerminalEvent::Typed => self.mark_seen(session, cx),
            TerminalEvent::Problem(text) => cx.emit(Notice(text.clone())),
            TerminalEvent::Restart => self.restart(session, None, cx),
            TerminalEvent::ConfirmPaste { session, incarnation, text } => {
                super::dialogs::confirm_paste(self, *session, *incarnation, text.clone(), cx);
            }
        }
    }

    pub fn restart(&mut self, session: SessionId, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        let (Some(client), Some(info)) = (self.client(cx), self.session(session)) else { return };
        let reply = client.request(Call::RestartSession {
            session,
            expected_incarnation: info.incarnation,
            cwd: cwd.map(WirePath::new),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(CallResult::Error(error)) = reply.await {
                let _ = this.update(cx, |_, cx| cx.emit(Notice(crate::errors::describe(&error))));
            }
        })
        .detach();
    }

    /// The source of a new terminal when the command came from a tab (P31).
    pub fn source_of(&self, tab: Option<TabId>) -> Option<Source> {
        let session = tab.and_then(|t| self.tabs.get(&t)).and_then(Tab::session).and_then(|s| self.session(s))?;
        Some(Source { cwd: session.cwd.0.clone(), home: session.home.clone().map(PathBuf::from) })
    }

    pub fn new_terminal(&mut self, window: WindowId, source: Source, split: Option<SplitFrom>, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else {
            cx.emit(Notice(t!("session-not-connected")));
            return;
        };
        self.pending_spawns += 1;
        let run = client.hello.run.clone();
        let colors = self.look(cx).colors;
        let reply = client.request(Call::Spawn(Spawn {
            cwd: WirePath::new(source.cwd),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            home: source.home.map(WirePath::new),
            name: None,
            colors: Some(vec![colors.foreground, colors.background]),
            palette: Some(colors.palette.to_vec()),
        }));
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |ws, cx| {
                match result {
                    Ok(CallResult::Spawned { session })
                        if ws.run.as_ref() == Some(&run)
                            && !matches!(session.lifecycle, Lifecycle::Exited { .. })
                            && !ws.removed_during_spawn.contains(&session.id) => {
                        let id = session.id;
                        ws.upsert_session(session, cx);
                        ws.show_session(id, window, split, cx);
                    }
                    // A folder that is gone is an error with a name, not a shell
                    // in some other folder (DM11).
                    Ok(CallResult::Error(error)) => cx.emit(Notice(crate::errors::describe(&error))),
                    _ => {}
                }
                ws.pending_spawns -= 1;
                if ws.pending_spawns == 0 {
                    ws.removed_during_spawn.clear();
                }
            });
        })
        .detach();
    }

    /// Puts a session into a window: its hidden tab comes back, or a tab is
    /// made for it (P26). A session already shown elsewhere is moved here.
    pub fn show_session(&mut self, session: SessionId, window: WindowId, split: Option<SplitFrom>, cx: &mut Context<Self>) {
        if !self.windows.contains_key(&window) {
            return;
        }
        let tab = match self.by_session.get(&session).copied() {
            Some(tab) => tab,
            None => {
                let id = TabId(self.next_tab);
                self.next_tab += 1;
                self.make_terminal_tab(id, session, None, cx);
                id
            }
        };
        if !self.tabs.contains_key(&tab) {
            return;
        }
        match self.tabs[&tab].window {
            Some(current) if current == window => self.activate_tab(tab, cx),
            Some(_) => self.move_tab(tab, window, cx),
            None => self.place_tab(tab, window, split, cx),
        }
    }

    /// Inserts a tab that is in no dock into a window's dock.
    fn place_tab(&mut self, tab: TabId, window: WindowId, split: Option<SplitFrom>, cx: &mut Context<Self>) {
        let Some(entry) = self.tabs.get_mut(&tab) else { return };
        entry.window = Some(window);
        let panel = entry.panel.clone();
        panel.update(cx, |panel, _| {
            panel.window = window;
            panel.removal = Removal::Hide;
        });
        let Some(record) = self.windows.get_mut(&window) else { return };
        record.active_tab = Some(tab);
        let (Some(dock), Some(handle)) = (record.dock.clone(), record.handle) else {
            // The window is still being built; it takes its tabs when it is.
            record.pending.push((tab, split));
            return;
        };
        let beside = split.and_then(|s| self.tabs.get(&s.beside).map(|t| (panel_id(&t.panel, cx), s.placement)));
        let _ = handle.update(cx, |_, window, cx| {
            dock.update(cx, |dock, cx| {
                dock.add_panel_view(panel_handle(panel.clone()), DockPlacement::Center, None, window, cx);
                let id = panel_id(&panel, cx);
                let node = beside.and_then(|(other, placement)| {
                    dock.layout(DockPlacement::Center).and_then(|tree| tree.find_panel_node(other)).map(|node| (node, placement))
                });
                if let Some((node, placement)) = node {
                    dock.move_panel(id, InsertTarget::Split { node, placement, size: None }, window, cx);
                }
            });
            window.focus(&panel.focus_handle(cx), cx);
        });
        cx.emit(MapChanged);
        self.save(cx);
        cx.notify();
    }

    pub fn activate_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        // Input callbacks still own their Window. Re-entering it through its
        // handle would fail, so finish the callback before editing the dock.
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| ws.activate_tab_now(tab, cx));
        });
    }

    fn activate_tab_now(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(entry) = self.tabs.get(&tab) else { return };
        let Some(record) = entry.window.and_then(|w| self.windows.get(&w)) else { return };
        let (Some(dock), Some(handle)) = (record.dock.clone(), record.handle) else { return };
        let panel = entry.panel.clone();
        let _ = handle.update(cx, |_, window, cx| {
            let id = panel_id(&panel, cx);
            dock.update(cx, |dock, cx| {
                // Through the dock, so that its idea of the active tab and
                // ours stay one.
                super::dock_ops::activate(dock, id, window, cx);
            });
            window.activate_window();
            window.focus(&panel.focus_handle(cx), cx);
        });
    }

    /// A click in the list: the session becomes active in *its* window, and
    /// that window comes up (P14). A closed tab opens where the click was.
    pub fn activate_session(&mut self, session: SessionId, here: WindowId, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| {
                match ws.tab_of(session).and_then(|t| t.window.map(|_| t.id)) {
                    Some(tab) => ws.activate_tab_now(tab, cx),
                    None => ws.show_session(session, here, None, cx),
                }
            });
        });
    }

    /// The dock says a tab became the active one of its group.
    pub fn tab_activated(&mut self, window: WindowId, tab: TabId, cx: &mut Context<Self>) {
        // Activation is deferred by the panel; a move may already have made
        // a notification from the old dock obsolete.
        if self.tabs.get(&tab).and_then(|entry| entry.window) != Some(window) {
            return;
        }
        let Some(record) = self.windows.get_mut(&window) else { return };
        let session = self.tabs.get(&tab).and_then(Tab::session);
        if record.active_tab == Some(tab) && (session.is_none() || self.recent.first().copied() == session) {
            return;
        }
        record.active_tab = Some(tab);
        if let Some(session) = self.tabs.get(&tab).and_then(Tab::session) {
            self.recent.retain(|s| *s != session);
            self.recent.insert(0, session);
            if self.is_in_front(session, cx) {
                self.mark_seen(session, cx);
            }
        }
        cx.emit(MapChanged);
        self.save(cx);
        cx.notify();
    }

    /// "Close tab" (D23): out of the window; a terminal's session runs on.
    pub fn close_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| ws.close_tab_now(tab, cx));
        });
    }

    fn close_tab_now(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.take_out_of_dock(tab, Removal::Hide, cx);
    }

    fn take_out_of_dock(&mut self, tab: TabId, removal: Removal, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.tabs.get(&tab) else { return false };
        let panel = entry.panel.clone();
        let record = entry.window.and_then(|w| self.windows.get(&w));
        let (Some(dock), Some(handle)) = (record.and_then(|r| r.dock.clone()), record.and_then(|r| r.handle)) else {
            self.tab_removed_from_dock(tab, removal, cx);
            return true;
        };
        panel.update(cx, |panel, _| panel.removal = removal);
        match handle.update(cx, |_, window, cx| dock.update(cx, |dock, cx| dock.remove_panel(panel.clone(), window, cx))) {
            Ok(()) => true,
            Err(error) => {
                panel.update(cx, |panel, _| panel.removal = Removal::Hide);
                eprintln!("could not remove tab from its window: {error}");
                false
            }
        }
    }

    /// The dock let go of a panel, and this is why.
    pub fn tab_removed_from_dock(&mut self, tab: TabId, removal: Removal, cx: &mut Context<Self>) {
        match removal {
            Removal::Move => {}
            Removal::Hide => self.hide_or_drop(tab, true, cx),
            Removal::Drop => self.hide_or_drop(tab, false, cx),
        }
    }

    /// A terminal tab that leaves a window stays, hidden, as long as its
    /// session exists. Anything else has nothing to stay for.
    fn hide_or_drop(&mut self, tab: TabId, keep_terminal: bool, cx: &mut Context<Self>) {
        let Some(entry) = self.tabs.get_mut(&tab) else { return };
        let window = entry.window.take();
        // A terminal's tab stays, hidden, for as long as its session exists
        // (D23). Anything else has nothing to stay for once it is out of sight.
        let keep = match &entry.content {
            TabContent::Terminal(view) => {
                view.update(cx, |view, cx| view.detach(cx));
                keep_terminal
            }
            _ => false,
        };
        if !keep {
            self.forget_tab(tab, cx);
        }
        if let Some(window) = window {
            if let Some(record) = self.windows.get_mut(&window)
                && record.active_tab == Some(tab)
            {
                record.active_tab = None;
            }
            self.close_window_if_empty(window, cx);
            if let Some(record) = self.windows.get(&window)
                && let (Some(handle), Some(view)) = (record.handle, record.view.clone().and_then(|v| v.upgrade()))
                && self.tabs.values().any(|entry| entry.window == Some(window))
            {
                // The removed terminal's focus handle still lives with the
                // hidden session. Hand focus to the remaining tab so keys do
                // not disappear into an entity that is no longer rendered.
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| view.update(cx, |view, cx| view.focus_active_tab(window, cx)));
                });
            }
        }
        cx.emit(MapChanged);
        self.save(cx);
        cx.notify();
    }

    fn drop_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(entry) = self.tabs.get(&tab) else { return };
        if entry.window.is_some() {
            // The dock's removal callback completes disposal, after the
            // panel has left the layout and the next tab has become active.
            self.take_out_of_dock(tab, Removal::Drop, cx);
            return;
        }
        self.forget_tab(tab, cx);
        cx.emit(MapChanged);
        self.save(cx);
        cx.notify();
    }

    /// The tab stops existing: its registrations go, and a document tells the
    /// daemon it is no longer interested (V9).
    fn forget_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(entry) = self.tabs.remove(&tab) else { return };
        if let Some(session) = entry.session() {
            self.by_session.remove(&session);
        }
        if let TabContent::Document(view) = &entry.content {
            let document = view.update(cx, |view, cx| view.close(cx));
            self.documents.remove(&document);
        }
        let forgotten = panel_id(&entry.panel, cx);
        TabRegistry::forget(cx, forgotten);
    }

    /// Carries a tab to another window (W22). The target is made sure of
    /// first; only then does the tab leave where it was.
    pub fn move_tab(&mut self, tab: TabId, target: WindowId, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| ws.move_tab_now(tab, target, cx));
        });
    }

    fn move_tab_now(&mut self, tab: TabId, target: WindowId, cx: &mut Context<Self>) {
        let Some(source) = self.tabs.get(&tab).and_then(|t| t.window) else { return };
        if source == target || !self.windows.contains_key(&target) {
            return;
        }
        if !self.take_out_of_dock(tab, Removal::Move, cx) {
            return;
        }
        if let Some(entry) = self.tabs.get_mut(&tab) {
            entry.window = None;
        }
        if let Some(record) = self.windows.get_mut(&source)
            && record.active_tab == Some(tab)
        {
            record.active_tab = None;
        }
        // The focus handle travels with the panel. Give the source its own
        // focus before focusing the destination, so shortcuts work on return.
        if let Some(record) = self.windows.get(&source)
            && let (Some(handle), Some(view)) = (record.handle, record.view.clone().and_then(|v| v.upgrade()))
        {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| view.update(cx, |view, cx| view.focus_active_tab(window, cx)));
            });
        }
        self.place_tab(tab, target, None, cx);
        self.raise(target, cx);
        self.close_window_if_empty(source, cx);
    }

    /// Tears a tab off into a window of its own, at a point on the screen when
    /// the platform can say where (X11), and wherever the compositor likes
    /// when it cannot (Wayland — an accepted degradation, W22).
    pub fn detach(&mut self, tab: TabId, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| ws.detach_now(tab, at, cx));
        });
    }

    fn detach_now(&mut self, tab: TabId, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let Some(source) = self.tabs.get(&tab).and_then(|t| t.window) else { return };
        let base = self.windows.get(&source).map(|r| r.bounds).unwrap_or(DEFAULT_BOUNDS);
        let bounds = match at {
            Some((x, y)) => [x - 80., y - 20., base[2] * 0.7, base[3] * 0.7],
            None => offset([base[0], base[1], base[2] * 0.7, base[3] * 0.7], 1),
        };
        let id = WindowId(self.next_window);
        self.next_window += 1;
        let mut record = self.new_record(bounds);
        record.docks_closed = true;
        record.came_from = Some(source);
        self.windows.insert(id, record);
        // Keep the source intact until the native target window exists.
        // Failure to create it must not hide the tab or close its old window.
        self.open_window_with_tab(id, Some(tab), cx);
    }

    /// From a window holding one tab: put it back where it was taken from.
    pub fn reattach_target(&self, window: WindowId) -> Option<WindowId> {
        let lone = self.tabs.values().filter(|t| t.window == Some(window)).count() == 1;
        let target = self.windows.get(&window)?.came_from.filter(|w| self.windows.contains_key(w)).or_else(|| self.other_windows(window).first().copied());
        target.filter(|_| lone)
    }

    pub fn close_session(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let (Some(client), Some(info)) = (self.client(cx), self.session(session)) else { return };
        // Aimed at the process the person was looking at when they said so:
        // a shell that replaced it in the meantime is not killed instead (P19).
        let reply = client.request(Call::Kill { session, expected_incarnation: Some(info.incarnation) });
        cx.spawn(async move |this, cx| {
            if let Ok(CallResult::Error(error)) = reply.await {
                let _ = this.update(cx, |_, cx| cx.emit(Notice(crate::errors::describe(&error))));
            }
        })
        .detach();
    }

    /// Whether ending this session deserves a question first (P19): a hook of
    /// the current process said an agent is there, or its process is in front.
    pub fn agent_alive(&self, session: SessionId) -> bool {
        self.session(session).is_some_and(|s| s.lifecycle == Lifecycle::Running && s.agent.is_some())
    }

    // ------------------------------------------------------------ settings

    /// `settings.json` changed, or the theme did: everything that is live
    /// follows at once (S11).
    pub fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let look = self.look(cx);
        for tab in self.tabs.values() {
            match &tab.content {
                TabContent::Terminal(view) => view.update(cx, |view, cx| {
                    view.set_look(look.clone(), cx);
                    view.send_colors(cx);
                }),
                // An editor may be the caller. Notify without borrowing it
                // again while its edit callback still owns the entity.
                TabContent::Document(view) => App::notify(cx, view.entity_id()),
                TabContent::Settings(view) => App::notify(cx, view.entity_id()),
                TabContent::Keymap(view) => App::notify(cx, view.entity_id()),
            }
        }
        cx.emit(MapChanged);
        cx.notify();
    }
}

fn panel_id(panel: &Entity<TabPanel>, cx: &App) -> PanelId {
    use gpui_component::dock::BasePanelView as _;
    panel_handle(panel.clone()).panel_id(cx)
}

pub fn window_title(id: WindowId, numbered: bool) -> String {
    if numbered { t!("window-title-numbered", n = id.0) } else { t!("window-title") }
}

fn offset(bounds: [f32; 4], step: usize) -> [f32; 4] {
    let shift = 32.0 * step as f32;
    [bounds[0] + shift, bounds[1] + shift, bounds[2], bounds[3]]
}

fn request_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}-{nanos:x}", std::process::id())
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// `~/work/molf` rather than `/home/someone/work/molf`.
pub fn short_path(path: &Path) -> String {
    let home = home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

// ---------------------------------------------------------------- gestures (P30)
//
// Everything a person does to the map is a call; only the daemon changes it,
// and the change comes back as `Update::Map` / `SessionChanged`. A refusal is
// shown as it is — nothing is replayed here.
impl Workspace {
    fn gesture(&mut self, call: Call, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else {
            cx.emit(Notice(t!("session-not-connected")));
            return;
        };
        let reply = client.request(call);
        cx.spawn(async move |this, cx| {
            if let Ok(CallResult::Error(error)) = reply.await {
                let _ = this.update(cx, |_, cx| cx.emit(Notice(crate::errors::describe(&error))));
            }
        })
        .detach();
    }

    /// An empty name hands the session back to the ladder (P12).
    pub fn rename_session(&mut self, session: SessionId, name: &str, cx: &mut Context<Self>) {
        let name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
        self.gesture(Call::Rename { session, name }, cx);
    }

    pub fn move_session(&mut self, session: SessionId, home: Option<PathBuf>, cx: &mut Context<Self>) {
        self.gesture(Call::MoveSession { session, home: home.map(WirePath::new) }, cx);
    }

    pub fn create_project(&mut self, root: PathBuf, then_move: Option<SessionId>, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else { return };
        let reply = client.request(Call::CreateProject { root: WirePath::new(root.clone()) });
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |ws, cx| match result {
                // "Move to new project…": the second step, once the first held.
                Ok(CallResult::Ok) => {
                    if let Some(session) = then_move {
                        ws.move_session(session, Some(root), cx);
                    }
                }
                Ok(CallResult::Error(error)) => cx.emit(Notice(crate::errors::describe(&error))),
                _ => {}
            });
        })
        .detach();
    }

    pub fn remove_project(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.gesture(Call::RemoveProject { root: WirePath::new(root) }, cx);
    }

    pub fn rename_project(&mut self, root: PathBuf, name: &str, cx: &mut Context<Self>) {
        let name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
        self.gesture(Call::RenameProject { root: WirePath::new(root), name }, cx);
    }

    pub fn close_project_sessions(&mut self, root: &Path, cx: &mut Context<Self>) {
        let sessions: Vec<SessionId> =
            self.sessions.iter().filter(|s| s.home.as_ref().is_some_and(|h| h.as_path() == root)).map(|s| s.id).collect();
        for session in sessions {
            self.close_session(session, cx);
        }
    }
}

// ---------------------------------------------------------------- files and documents
impl Workspace {
    /// The daemon's settings moved — by a window's edit or by an editor. Kept
    /// for the Settings tab, which shows them next to the window's own (S14).
    pub fn daemon_settings_changed(&mut self, snapshot: molf_proto::DaemonSettingsSnapshot, cx: &mut Context<Self>) {
        self.daemon_settings = Some(snapshot);
        cx.emit(DaemonSettingsChanged);
        cx.notify();
    }

    /// Several windows may have the same folder open; the daemon's watch is
    /// one per client, so the count is kept here (V12).
    pub fn watch_directory(&mut self, root: &Path, folder: &Path, cx: &mut Context<Self>) {
        let key = (root.to_path_buf(), folder.to_path_buf());
        let count = self.dir_watches.entry(key).or_insert(0);
        *count += 1;
        if *count == 1
            && let Some(client) = self.client(cx)
        {
            let _ = client.request(Call::DirectoryWatch { root: WirePath::new(root), path: WirePath::new(folder) });
        }
    }

    pub fn unwatch_directory(&mut self, root: &Path, folder: &Path, cx: &mut Context<Self>) {
        let key = (root.to_path_buf(), folder.to_path_buf());
        let Some(count) = self.dir_watches.get_mut(&key) else { return };
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.dir_watches.remove(&key);
            if let Some(client) = self.client(cx) {
                let _ = client.request(Call::DirectoryUnwatch { root: WirePath::new(root), path: WirePath::new(folder) });
            }
        }
    }

    /// A fresh id for a document, unique within this connection's lifetime.
    pub fn next_document_id(&mut self) -> u64 {
        let id = self.next_document;
        self.next_document += 1;
        id
    }

    /// Opens a file, a diff, Settings or Keyboard shortcuts as an ordinary tab
    /// (V2): its own TabId, the same split, move, close and restore as a
    /// terminal. The same address again activates the tab that is already
    /// there in this window; `split` asks for a second showing beside it (V11).
    pub fn open_document(&mut self, window: WindowId, address: TabAddress, split: bool, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| ws.open_document_now(window, address, split, cx));
        });
    }

    fn open_document_now(&mut self, window: WindowId, address: TabAddress, split: bool, cx: &mut Context<Self>) {
        if !self.windows.contains_key(&window) {
            return;
        }
        if !split
            && let Some(existing) = self.tabs.values().find(|t| t.window == Some(window) && t.address.same_target(&address)).map(|t| t.id)
        {
            return self.activate_tab(existing, cx);
        }
        let beside = self.windows.get(&window).and_then(|r| r.active_tab);
        let id = TabId(self.next_tab);
        self.next_tab += 1;
        self.make_document_tab(id, address, window, None, cx);
        let split = split.then_some(()).and(beside).map(|beside| SplitFrom { beside, placement: gpui_component::Placement::Right });
        self.place_tab(id, window, split, cx);
    }

    /// Builds the tab and its panel; the view itself needs a window, so it is
    /// made inside the window it is for.
    fn make_document_tab(&mut self, id: TabId, address: TabAddress, window: WindowId, native: Option<&mut gpui::Window>, cx: &mut Context<Self>) {
        let handle = self.windows.get(&window).and_then(|r| r.handle);
        if native.is_none() && handle.is_none() {
            self.deferred_documents.push((id, address, window, 0, None));
            return;
        }
        let workspace = cx.entity();
        let document = self.next_document_id();
        let build = |win: &mut gpui::Window, cx: &mut App| {
            let (content, focus) = match &address {
                TabAddress::Settings => {
                    let view = cx.new(|cx| super::settings_tab::SettingsTab::new(workspace.clone(), win, cx));
                    let focus = view.focus_handle(cx);
                    (TabContent::Settings(view), focus)
                }
                TabAddress::Keymap => {
                    let view = cx.new(|cx| super::keymap_tab::KeymapTab::new(workspace.clone(), win, cx));
                    let focus = view.focus_handle(cx);
                    (TabContent::Keymap(view), focus)
                }
                _ => {
                    let view = cx.new(|cx| super::viewer::DocumentView::new(workspace.clone(), window, id, document, address.clone(), win, cx));
                    let focus = view.focus_handle(cx);
                    (TabContent::Document(view), focus)
                }
            };
            (content, focus)
        };
        let built = match native {
            Some(win) => Ok(build(win, cx)),
            None => handle.unwrap().update(cx, |_, win, cx| build(win, cx)),
        };
        let Ok((content, focus)) = built else { return };
        let any: AnyView = match &content {
            TabContent::Terminal(view) => view.clone().into(),
            TabContent::Document(view) => view.clone().into(),
            TabContent::Settings(view) => view.clone().into(),
            TabContent::Keymap(view) => view.clone().into(),
        };
        if let TabContent::Document(view) = &content {
            self.documents.insert(document, view.downgrade());
        }
        let workspace = cx.entity();
        let panel = cx.new(|_| TabPanel::new(id, window, any, focus, workspace));
        let weak = cx.weak_entity();
        let registered = panel_id(&panel, cx);
        TabRegistry::register(cx, registered, move |cx| weak.upgrade().and_then(|ws| ws.read(cx).describe_tab(id, cx)));
        self.tabs.insert(id, Tab { id, address, window: None, panel, content });
    }

    /// The dock must find document panels by id while loading its saved tree.
    pub fn build_deferred_documents(&mut self, window: WindowId, native: &mut gpui::Window, cx: &mut Context<Self>) {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.deferred_documents).into_iter().partition(|(_, _, w, _, _)| *w == window);
        self.deferred_documents = rest;
        for (id, address, window, top_line, preview_offset) in mine {
            self.make_document_tab(id, address, window, Some(native), cx);
            if let Some(tab) = self.tabs.get(&id) {
                if let TabContent::Document(view) = &tab.content { view.update(cx, |view, _| { view.restore_line(top_line); view.restore_preview_offset(preview_offset); }); }
                self.tabs.get_mut(&id).unwrap().window = Some(window);
                if let Some(record) = self.windows.get_mut(&window) { record.pending.push((id, None)); }
            }
        }
    }

    fn finish_restoring_window(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let active = self.windows.get_mut(&window).and_then(|record| record.restore_active.take());
        // Creating documents activates each newly inserted tab. Restore the
        // saved choice only after all inserts and their dock callbacks finish.
        if let Some(tab) = active.filter(|id| self.tabs.get(id).is_some_and(|tab| tab.window == Some(window))) {
            self.activate_tab(tab, cx);
        }

    }
}
