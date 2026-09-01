//! The application's model: sessions, windows, projects — one entity that
//! every window observes.
//!
//! A window never owns a session. It owns a layout tree of tab ids, and the
//! tab id names a session that lives here. Moving a tab between windows is a
//! change to two trees; the session does not notice.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, mpsc::Sender},
    time::{Duration, Instant},
};

use futures::{
    StreamExt as _,
    channel::mpsc::{UnboundedSender, unbounded},
};
use gpui::{
    AppContext as _, Bounds, Context, Entity, Global, TitlebarOptions, WindowBounds, WindowHandle,
    WindowOptions, point, px, size,
};
use molf_model::{
    Dock, DockSide, Docks, PaneId, PanelKind, TabId, WindowId,
    layout::{Direction, Rect, Tree},
    project,
    state::{self, ProjectState, SessionState, Snapshot, WindowState, Writer},
};
use molf_session::{Event, Launch, Listener, Session, SessionId};

use crate::{
    agent::{self, AgentState},
    config::{self, Config, Paths},
    git,
    terminal_view::TerminalView,
    theme::Theme,
    window_view::WindowView,
};

/// Programs that mean "an agent is in this terminal", by the name the kernel
/// reports for the foreground process. Presence only; the state comes from
/// hooks (log.md, п. 5).
const AGENTS: &[&str] = &["claude", "codex", "aider", "gemini", "cursor-agent", "opencode", "amp"];

pub enum Notice {
    Session(SessionId, Event),
    Git(PathBuf, git::Status),
    Agent(u64, String, serde_json::Value),
}

pub struct Tab {
    pub session: Arc<Session>,
    pub view: Entity<TerminalView>,
    pub cwd: PathBuf,
    /// The title the program set; empty means "show the folder".
    pub title: String,
    pub project: PathBuf,
    pub worktree: PathBuf,
    pub branch: Option<String>,
    pub linked_worktree: bool,
    /// Which agent program is in the foreground, by name — presence.
    pub agent: Option<String>,
    /// What its hooks said — state. Independent of presence on purpose: an
    /// agent without hooks is still shown as present.
    pub agent_state: Option<AgentState>,
    pub dirty_screen: bool,
    pub has_screen_file: bool,
    pub exited: Option<i32>,
}

impl Tab {
    pub fn label(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        self.cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| crate::t!("tab-untitled"))
    }
}

pub struct WindowRecord {
    pub tree: Tree,
    pub active_pane: PaneId,
    pub docks: Docks,
    pub bounds: [f32; 4],
    pub handle: Option<WindowHandle<WindowView>>,
}

impl WindowRecord {
    pub fn active_tab(&self) -> Option<TabId> {
        self.tree.pane(self.active_pane).and_then(|p| p.active_tab())
    }
}

pub struct Project {
    pub root: PathBuf,
    pub name: String,
    pub pinned: bool,
    pub color: u8,
    pub git: bool,
}

pub struct Workspace {
    pub theme: Arc<Theme>,
    pub config: Config,
    pub paths: Paths,
    pub tabs: BTreeMap<TabId, Tab>,
    pub windows: BTreeMap<WindowId, WindowRecord>,
    pub projects: BTreeMap<PathBuf, Project>,
    /// By worktree root.
    pub git: BTreeMap<PathBuf, git::Status>,
    pub problems: Vec<String>,
    pub trace: bool,
    next_tab: u64,
    next_window: u64,
    writer: Writer,
    notices: UnboundedSender<Notice>,
    git_requests: Sender<git::Request>,
    agent_setup: Option<agent::Setup>,
    quitting: bool,
}

pub struct WorkspaceHandle(pub Entity<Workspace>);
impl Global for WorkspaceHandle {}

impl Workspace {
    pub fn new(
        config: Config,
        paths: Paths,
        theme: Arc<Theme>,
        problems: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        config::ensure_dir(&paths.state_dir);
        let writer = Writer::start(paths.state_dir.clone());
        let (notices, receiver) = unbounded::<Notice>();
        let git_requests = git::start({
            let notices = notices.clone();
            move |root, status| {
                let _ = notices.unbounded_send(Notice::Git(root, status));
            }
        });
        let trace = std::env::var("MOLF_TRACE").is_ok();
        let mut problems = problems;

        // The platform closing a window is a model event, so the model
        // subscribes — not `main`, where a test would never see it.
        let this = cx.weak_entity();
        cx.on_window_closed(move |cx, id| {
            let _ = this.update(cx, |ws, cx| ws.window_closed(id, cx));
        })
        .detach();
        let agent_setup = match agent::install(&paths.state_dir) {
            Ok(setup) => {
                let notices = notices.clone();
                match agent::listen(&setup.socket, move |session, event, payload| {
                    let _ = notices.unbounded_send(Notice::Agent(session, event, payload));
                }) {
                    Ok(()) => Some(setup),
                    Err(error) => {
                        problems.push(format!("agent socket: {error}"));
                        None
                    }
                }
            }
            Err(error) => {
                problems.push(format!("agent shim: {error}"));
                None
            }
        };

        // One pump for everything the background says, batched per frame.
        cx.spawn(async move |this, cx| {
            let mut receiver = receiver;
            while let Some(first) = receiver.next().await {
                let mut batch = vec![first];
                while let Ok(notice) = receiver.try_recv() {
                    batch.push(notice);
                }
                if this.update(cx, |ws, cx| ws.on_notices(batch, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(8)).await;
            }
        })
        .detach();

        // Slow clocks: cwd without shell integration, screens to disk, git.
        for (period, job) in [
            (2000u64, 0u8),
            (5000, 1),
            (3000, 2),
        ] {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(period)).await;
                    let alive = this.update(cx, |ws, cx| match job {
                        0 => ws.poll_foreground(cx),
                        1 => ws.save_screens(),
                        _ => ws.request_git(),
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }

        Self {
            theme,
            config,
            paths,
            tabs: BTreeMap::new(),
            windows: BTreeMap::new(),
            projects: BTreeMap::new(),
            git: BTreeMap::new(),
            problems,
            trace,
            next_tab: 1,
            next_window: 1,
            writer,
            notices,
            git_requests,
            agent_setup,
            quitting: false,
        }
    }

    // ----------------------------------------------------------------- start

    pub fn bootstrap(&mut self, cwd: PathBuf, fresh: bool, cx: &mut Context<Self>) {
        let restored = if fresh { None } else { state::load(&self.paths.state_dir) };
        match restored {
            Some(snapshot) if !snapshot.windows.is_empty() => self.restore(snapshot, cx),
            _ => {
                let window = self.new_window_record([120.0, 80.0, 1280.0, 800.0]);
                let pane = self.windows[&window].tree.first_pane();
                self.new_terminal(window, pane, cwd, None, cx);
                self.open_window(window, cx);
            }
        }
        self.save();
    }

    fn restore(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let started = Instant::now();
        self.next_tab = snapshot.next_tab.max(1);
        self.next_window = snapshot.next_window.max(1);
        for p in &snapshot.projects {
            self.projects.insert(
                p.root.clone(),
                Project {
                    root: p.root.clone(),
                    name: p.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    pinned: p.pinned,
                    color: p.color,
                    git: false,
                },
            );
        }
        let sessions: BTreeMap<TabId, &SessionState> =
            snapshot.sessions.iter().map(|s| (s.tab, s)).collect();

        for w in &snapshot.windows {
            let mut tree = w.tree.clone();
            let mut restored_any = false;
            for tab in tree.tabs() {
                let Some(session) = sessions.get(&tab) else {
                    tree.remove_tab(tab);
                    continue;
                };
                let screen = session.screen.as_deref().and_then(|name| state::load_screen(&self.paths.state_dir, name));
                let cwd = if session.cwd.is_dir() { session.cwd.clone() } else { home() };
                match self.spawn_tab(tab, cwd, screen, cx) {
                    Some(record) => {
                        let mut record = record;
                        record.title = session.title.clone();
                        record.has_screen_file = session.screen.is_some();
                        self.tabs.insert(tab, record);
                        restored_any = true;
                    }
                    None => {
                        tree.remove_tab(tab);
                    }
                }
            }
            if !restored_any {
                continue;
            }
            let active_pane = if tree.pane(w.active_pane).is_some() { w.active_pane } else { tree.first_pane() };
            self.windows.insert(
                w.id,
                WindowRecord { tree, active_pane, docks: w.docks.clone(), bounds: w.bounds, handle: None },
            );
            self.next_window = self.next_window.max(w.id.0 + 1);
        }
        if self.windows.is_empty() {
            let window = self.new_window_record([120.0, 80.0, 1280.0, 800.0]);
            let pane = self.windows[&window].tree.first_pane();
            self.new_terminal(window, pane, home(), None, cx);
        }
        for id in self.windows.keys().copied().collect::<Vec<_>>() {
            self.open_window(id, cx);
        }
        if self.trace {
            eprintln!(
                "restore: {} windows, {} tabs in {:.1} ms",
                self.windows.len(),
                self.tabs.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    // --------------------------------------------------------------- windows

    fn new_window_record(&mut self, bounds: [f32; 4]) -> WindowId {
        let id = WindowId(self.next_window);
        self.next_window += 1;
        let mut docks = Docks::default();
        docks.get_mut(self.config.docks.projects).panels.push(PanelKind::Projects);
        docks.get_mut(self.config.docks.git).panels.push(PanelKind::Git);
        docks.left.size = 300.0;
        docks.right.size = 320.0;
        docks.bottom.size = 220.0;
        let tree = Tree::new();
        let active_pane = tree.first_pane();
        self.windows.insert(id, WindowRecord { tree, active_pane, docks, bounds, handle: None });
        id
    }

    /// Deferred out of the current update: the root view must not read the
    /// workspace while it is leased, and opening a window builds the view.
    fn open_window(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get(&id) else { return };
        let [x, y, w, h] = record.bounds;
        let workspace = cx.entity();
        cx.defer(move |cx| {
            let bounds = Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(crate::t!("window-title").into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                {
                    let workspace = workspace.clone();
                    move |window, cx| cx.new(|cx| WindowView::new(id, workspace, window, cx))
                },
            );
            match opened {
                Ok(handle) => workspace.update(cx, |ws, cx| {
                    if let Some(record) = ws.windows.get_mut(&id) {
                        record.handle = Some(handle);
                    }
                    if let Some(tab) = ws.windows.get(&id).and_then(|r| r.active_tab()) {
                        ws.focus_tab(tab, cx);
                    }
                    cx.notify();
                }),
                Err(error) => eprintln!("window {id:?} did not open: {error}"),
            }
        });
    }

    /// The platform closed a window (or we asked it to). Its tabs go with it.
    pub fn window_closed(&mut self, closed: gpui::WindowId, cx: &mut Context<Self>) {
        let Some(id) = self
            .windows
            .iter()
            .find(|(_, r)| r.handle.as_ref().is_some_and(|h| h.window_id() == closed))
            .map(|(id, _)| *id)
        else {
            return;
        };
        let record = self.windows.remove(&id).expect("found above");
        for tab in record.tree.tabs() {
            self.drop_tab(tab);
        }
        cx.notify();
        if self.windows.is_empty() {
            self.quit(cx);
        } else {
            self.save();
        }
    }

    /// W13: a window without tabs goes. The record goes now; the platform
    /// window follows once the current update is over.
    fn close_window_if_empty(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get(&id) else { return };
        if !record.tree.tabs().is_empty() {
            return;
        }
        let record = self.windows.remove(&id).expect("checked above");
        if let Some(handle) = record.handle {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    pub fn quit(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.save_screens();
        self.writer.save(self.snapshot());
        self.writer.flush();
        cx.quit();
    }

    /// The desktop switched between light and dark (or the first frame
    /// learned which it is). Every terminal gets the new defaults too.
    pub fn set_appearance(&mut self, appearance: gpui::WindowAppearance, cx: &mut Context<Self>) {
        let kind = match self.config.appearance.theme {
            config::ThemeChoice::System => crate::theme::Kind::of(appearance),
            config::ThemeChoice::Dark => crate::theme::Kind::Dark,
            config::ThemeChoice::Light => crate::theme::Kind::Light,
        };
        if self.theme.kind == kind {
            return;
        }
        self.theme = Arc::new(Theme::for_kind(kind));
        for tab in self.tabs.values() {
            tab.session.set_colors(self.theme.terminal_fg, self.theme.terminal_bg);
            tab.view.update(cx, |view, cx| view.refresh(cx));
        }
        cx.notify();
    }

    pub fn window_bounds_changed(&mut self, id: WindowId, bounds: [f32; 4]) {
        if let Some(record) = self.windows.get_mut(&id)
            && record.bounds != bounds
        {
            record.bounds = bounds;
            self.save();
        }
    }

    // ------------------------------------------------------------------ tabs

    fn spawn_tab(&mut self, id: TabId, cwd: PathBuf, restore: Option<Vec<u8>>, cx: &mut Context<Self>) -> Option<Tab> {
        let mut launch = Launch::shell(cwd.clone());
        if let Some(shell) = &self.config.terminal.shell {
            launch.program = shell.clone();
        }
        launch.scrollback = self.config.terminal.scrollback;
        launch.restore = restore;
        launch.colors = Some((self.theme.terminal_fg, self.theme.terminal_bg));
        if let Some(setup) = &self.agent_setup {
            let path = std::env::var("PATH").unwrap_or_default();
            launch.env.push(("PATH".into(), format!("{}:{path}", setup.shim_dir.display())));
            launch.env.push(("MOLF_SOCKET".into(), setup.socket.to_string_lossy().into_owned()));
            launch.env.push(("MOLF_HOOKS".into(), setup.hooks_file.to_string_lossy().into_owned()));
        }
        let notices = self.notices.clone();
        let listener: Listener = Arc::new(move |id, event| {
            let _ = notices.unbounded_send(Notice::Session(id, event));
        });
        let session = match Session::spawn(SessionId(id.0), launch, listener) {
            Ok(session) => Arc::new(session),
            Err(error) => {
                self.problems.push(format!("terminal did not start: {error}"));
                return None;
            }
        };
        let view = cx.new({
            let session = session.clone();
            let theme = self.theme.clone();
            let family = self.config.terminal.font_family.clone();
            let size = self.config.terminal.font_size;
            move |cx| TerminalView::new(session, theme, family.into(), size, cx)
        });
        let resolved = self.touch_project(&cwd);
        Some(Tab {
            session,
            view,
            cwd,
            title: String::new(),
            project: resolved.root.clone(),
            worktree: resolved.git.as_ref().map(|g| g.worktree_root.clone()).unwrap_or(resolved.root.clone()),
            branch: resolved.git.as_ref().and_then(|g| g.branch.clone()),
            linked_worktree: resolved.git.as_ref().is_some_and(|g| g.linked_worktree),
            agent: None,
            agent_state: None,
            dirty_screen: false,
            has_screen_file: false,
            exited: None,
        })
    }

    pub fn new_terminal(
        &mut self,
        window: WindowId,
        pane: PaneId,
        cwd: PathBuf,
        restore: Option<Vec<u8>>,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let id = TabId(self.next_tab);
        self.next_tab += 1;
        let tab = self.spawn_tab(id, cwd, restore, cx)?;
        self.tabs.insert(id, tab);
        let record = self.windows.get_mut(&window)?;
        record.tree.insert_tab(pane, id, None);
        record.active_pane = pane;
        self.focus_tab(id, cx);
        self.request_git();
        cx.notify();
        self.save();
        Some(id)
    }

    fn drop_tab(&mut self, tab: TabId) {
        if let Some(record) = self.tabs.remove(&tab) {
            record.session.kill();
            if record.has_screen_file {
                state::remove_screen(&self.paths.state_dir, &format!("{}.snap", tab.0));
            }
        }
    }

    pub fn close_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let window = self.window_of(tab);
        if let Some(window) = window
            && let Some(record) = self.windows.get_mut(&window)
        {
            record.tree.remove_tab(tab);
            if record.tree.pane(record.active_pane).is_none() {
                record.active_pane = record.tree.first_pane();
            }
        }
        self.drop_tab(tab);
        if let Some(window) = window {
            if let Some(active) = self.windows.get(&window).and_then(|r| r.active_tab()) {
                self.focus_tab(active, cx);
            }
            self.close_window_if_empty(window, cx);
        }
        self.prune_projects();
        cx.notify();
        self.save();
    }

    pub fn window_of(&self, tab: TabId) -> Option<WindowId> {
        self.windows.iter().find(|(_, r)| r.tree.pane_of(tab).is_some()).map(|(id, _)| *id)
    }

    fn focus_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if let Some(record) = self.tabs.get(&tab) {
            record.view.update(cx, |view, cx| {
                view.wants_focus = true;
                cx.notify();
            });
        }
    }

    /// Make a tab the active one of its pane, its pane the active one of its
    /// window, and — if asked from elsewhere — bring that window up.
    pub fn activate(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(window) = self.window_of(tab) else { return };
        let record = self.windows.get_mut(&window).expect("window of tab");
        let Some(pane) = record.tree.pane_of(tab) else { return };
        record.tree.set_active(pane, tab);
        record.active_pane = pane;
        if let Some(handle) = record.handle {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            });
        }
        self.focus_tab(tab, cx);
        cx.notify();
        self.save();
    }

    pub fn activate_pane(&mut self, window: WindowId, pane: PaneId, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get_mut(&window) else { return };
        if record.tree.pane(pane).is_none() {
            return;
        }
        record.active_pane = pane;
        if let Some(tab) = record.active_tab() {
            self.focus_tab(tab, cx);
        }
        cx.notify();
        self.save();
    }

    pub fn cycle_tab(&mut self, window: WindowId, forward: bool, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get_mut(&window) else { return };
        let pane = record.active_pane;
        if let Some(tab) = record.tree.cycle_tab(pane, forward) {
            self.focus_tab(tab, cx);
        }
        cx.notify();
        self.save();
    }

    pub fn move_tab_in_strip(&mut self, window: WindowId, delta: isize, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get_mut(&window) else { return };
        let Some(pane) = record.tree.pane_mut(record.active_pane) else { return };
        let n = pane.tabs.len() as isize;
        let from = pane.active as isize;
        let to = from + delta;
        if n < 2 || to < 0 || to >= n {
            return;
        }
        pane.tabs.swap(from as usize, to as usize);
        pane.active = to as usize;
        cx.notify();
        self.save();
    }

    pub fn split(&mut self, window: WindowId, direction: Direction, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get_mut(&window) else { return };
        let cwd = record.active_tab().and_then(|t| self.tabs.get(&t)).map(|t| t.cwd.clone()).unwrap_or_else(home);
        let Some(pane) = record.tree.split(record.active_pane, direction) else { return };
        self.new_terminal(window, pane, cwd, None, cx);
    }

    pub fn focus_direction(&mut self, window: WindowId, direction: Direction, area: Rect, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get(&window) else { return };
        if let Some(pane) = record.tree.neighbor(record.active_pane, direction, area) {
            self.activate_pane(window, pane, cx);
        }
    }

    /// Take a tab out into its own window (W10), at a point on the desktop if
    /// a drop said where, beside the current window otherwise.
    pub fn detach(&mut self, window: WindowId, tab: TabId, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get_mut(&window) else { return };
        if record.tree.tabs().len() < 2 {
            return;
        }
        record.tree.remove_tab(tab);
        if record.tree.pane(record.active_pane).is_none() {
            record.active_pane = record.tree.first_pane();
        }
        let [x, y, w, h] = record.bounds;
        let bounds = match at {
            Some((px, py)) => [px - 60.0, py - 20.0, 900.0, 600.0],
            None => [x + 60.0, y + 60.0, (w * 0.8).max(600.0), (h * 0.8).max(400.0)],
        };
        let new_window = self.new_window_record(bounds);
        let target = self.windows.get_mut(&new_window).expect("just created");
        let pane = target.tree.first_pane();
        target.tree.insert_tab(pane, tab, None);
        self.open_window(new_window, cx);
        if let Some(active) = self.windows.get(&window).and_then(|r| r.active_tab()) {
            self.focus_tab(active, cx);
        }
        cx.notify();
        self.save();
    }

    /// Move a tab into a pane of some window — the same window or another.
    pub fn attach(&mut self, tab: TabId, window: WindowId, pane: PaneId, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(source) = self.window_of(tab) else { return };
        if !self.windows.get(&window).is_some_and(|r| r.tree.pane(pane).is_some()) {
            return;
        }
        if let Some(record) = self.windows.get_mut(&source) {
            record.tree.remove_tab(tab);
            if record.tree.pane(record.active_pane).is_none() {
                record.active_pane = record.tree.first_pane();
            }
        }
        let target = self.windows.get_mut(&window).expect("checked");
        target.tree.insert_tab(pane, tab, index);
        target.active_pane = pane;
        if source != window {
            self.close_window_if_empty(source, cx);
        }
        self.activate(tab, cx);
    }

    // -------------------------------------------------------------- hit test

    /// Which of our windows is under a point on the desktop, and where in it.
    /// Pure geometry over the recorded bounds; it cannot know that somebody
    /// else's window lies on top. The newest window wins an overlap.
    pub fn window_at(&self, global: (f32, f32)) -> Option<(WindowId, (f32, f32))> {
        self.windows
            .iter()
            .rev()
            .find(|(_, r)| {
                let [x, y, w, h] = r.bounds;
                global.0 >= x && global.1 >= y && global.0 <= x + w && global.1 <= y + h
            })
            .map(|(id, r)| (*id, (global.0 - r.bounds[0], global.1 - r.bounds[1])))
    }

    /// The pane under a window-local point, using the window's recorded size.
    pub fn pane_at_bounds(&self, window: WindowId, local: (f32, f32)) -> Option<PaneId> {
        let record = self.windows.get(&window)?;
        self.pane_at(window, (record.bounds[2], record.bounds[3]), local)
    }

    pub fn pane_at(&self, window: WindowId, size: (f32, f32), local: (f32, f32)) -> Option<PaneId> {
        self.pane_zone(window, size, local).map(|(pane, _)| pane)
    }

    /// The pane under a window-local point and, if the point is near one of
    /// its edges, the side a drop would split it on (W7). The outer quarter
    /// of each side is the edge; the tab strip and the middle are "into the
    /// strip".
    pub fn pane_zone(&self, window: WindowId, size: (f32, f32), local: (f32, f32)) -> Option<(PaneId, Option<Direction>)> {
        let record = self.windows.get(&window)?;
        let center = crate::window_view::center_rect(size.0, size.1, &record.docks);
        let (rects, _) = record.tree.layout(Rect { x: 0.0, y: 0.0, w: center.w, h: center.h }, crate::window_view::GAP);
        let point = (local.0 - center.x, local.1 - center.y);
        let (pane, rect) = rects.into_iter().find(|(_, rect)| rect.contains(point.0, point.1))?;
        let (fx, fy) = ((point.0 - rect.x) / rect.w.max(1.0), (point.1 - rect.y) / rect.h.max(1.0));
        if point.1 - rect.y < crate::window_view::TAB_H {
            return Some((pane, None));
        }
        let edge = if fx < 0.25 {
            Some(Direction::Left)
        } else if fx > 0.75 {
            Some(Direction::Right)
        } else if fy < 0.25 {
            Some(Direction::Up)
        } else if fy > 0.75 {
            Some(Direction::Down)
        } else {
            None
        };
        Some((pane, edge))
    }

    /// Drop a tab on a pane's edge: the pane splits and the new pane holds
    /// the tab. A tab dropped on the edge of the pane it alone occupies stays
    /// where it is — there is nothing to split.
    pub fn attach_split(&mut self, tab: TabId, window: WindowId, pane: PaneId, direction: Direction, cx: &mut Context<Self>) {
        let Some(source) = self.window_of(tab) else { return };
        let Some(target) = self.windows.get(&window) else { return };
        let Some(target_pane) = target.tree.pane(pane) else { return };
        if target_pane.tabs.len() == 1 && target_pane.tabs[0] == tab {
            return;
        }
        if let Some(record) = self.windows.get_mut(&source) {
            record.tree.remove_tab(tab);
            if record.tree.pane(record.active_pane).is_none() {
                record.active_pane = record.tree.first_pane();
            }
        }
        let target = self.windows.get_mut(&window).expect("checked");
        if target.tree.pane(pane).is_none() {
            // Removing the tab collapsed the very pane we meant to split.
            let first = target.tree.first_pane();
            target.tree.insert_tab(first, tab, None);
            target.active_pane = first;
        } else if let Some(new_pane) = target.tree.split(pane, direction) {
            target.tree.insert_tab(new_pane, tab, None);
            target.active_pane = new_pane;
        }
        if source != window {
            self.close_window_if_empty(source, cx);
        }
        self.activate(tab, cx);
    }

    // ----------------------------------------------------------------- docks

    pub fn toggle_panel(&mut self, window: WindowId, panel: PanelKind, cx: &mut Context<Self>) {
        let default = match panel {
            PanelKind::Projects => self.config.docks.projects,
            PanelKind::Git => self.config.docks.git,
        };
        if let Some(record) = self.windows.get_mut(&window) {
            record.docks.toggle_panel(panel, default);
        }
        cx.notify();
        self.save();
    }

    pub fn toggle_dock(&mut self, window: WindowId, side: DockSide, cx: &mut Context<Self>) {
        if let Some(record) = self.windows.get_mut(&window) {
            record.docks.toggle_dock(side);
        }
        cx.notify();
        self.save();
    }

    /// Where a panel lives is a preference, so it changes in every window and
    /// lands in the user's settings file.
    pub fn move_panel(&mut self, panel: PanelKind, side: DockSide, cx: &mut Context<Self>) {
        for record in self.windows.values_mut() {
            record.docks.move_panel(panel, side);
        }
        match panel {
            PanelKind::Projects => self.config.docks.projects = side,
            PanelKind::Git => self.config.docks.git = side,
        }
        let name = match panel {
            PanelKind::Projects => "projects",
            PanelKind::Git => "git",
        };
        if let Err(error) = config::write_dock(&self.paths, name, side) {
            self.problems.push(format!("settings not written: {error}"));
        }
        cx.notify();
        self.save();
    }

    pub fn resize_dock(&mut self, window: WindowId, side: DockSide, delta: f32, cx: &mut Context<Self>) {
        if let Some(record) = self.windows.get_mut(&window) {
            let dock: &mut Dock = record.docks.get_mut(side);
            dock.size = (dock.size + delta).clamp(120.0, 900.0);
        }
        cx.notify();
        self.save();
    }

    pub fn resize_divider(&mut self, window: WindowId, path: &[usize], index: usize, delta: f32, cx: &mut Context<Self>) {
        if let Some(record) = self.windows.get_mut(&window) {
            record.tree.resize(path, index, delta);
        }
        cx.notify();
        self.save();
    }

    // -------------------------------------------------------------- projects

    fn touch_project(&mut self, cwd: &std::path::Path) -> project::Resolved {
        let resolved = project::resolve(cwd);
        let next_color = self.projects.len() as u8;
        let entry = self.projects.entry(resolved.root.clone()).or_insert_with(|| Project {
            root: resolved.root.clone(),
            name: resolved.name(),
            pinned: false,
            color: next_color,
            git: false,
        });
        entry.git = resolved.git.is_some();
        resolved
    }

    /// Unpinned projects live only while a session is in them.
    fn prune_projects(&mut self) {
        let in_use: Vec<PathBuf> = self.tabs.values().map(|t| t.project.clone()).collect();
        self.projects.retain(|root, p| p.pinned || in_use.contains(root));
    }

    pub fn toggle_pin(&mut self, root: &PathBuf, cx: &mut Context<Self>) {
        if let Some(project) = self.projects.get_mut(root) {
            project.pinned = !project.pinned;
        }
        self.prune_projects();
        cx.notify();
        self.save();
    }

    fn update_cwd(&mut self, tab: TabId, cwd: PathBuf, cx: &mut Context<Self>) {
        let same = self.tabs.get(&tab).is_some_and(|t| t.cwd == cwd);
        if same {
            return;
        }
        let resolved = self.touch_project(&cwd);
        if let Some(record) = self.tabs.get_mut(&tab) {
            if self.trace && record.project != resolved.root {
                eprintln!("tab {} left project {} for {}", tab.0, record.project.display(), resolved.root.display());
            }
            record.cwd = cwd;
            record.project = resolved.root.clone();
            record.worktree = resolved.git.as_ref().map(|g| g.worktree_root.clone()).unwrap_or(resolved.root);
            record.branch = resolved.git.as_ref().and_then(|g| g.branch.clone());
            record.linked_worktree = resolved.git.as_ref().is_some_and(|g| g.linked_worktree);
        }
        self.prune_projects();
        self.request_git();
        cx.notify();
        self.save();
    }

    // ----------------------------------------------------------------- clocks

    fn on_notices(&mut self, batch: Vec<Notice>, cx: &mut Context<Self>) {
        let mut output: Vec<TabId> = Vec::new();
        for notice in batch {
            match notice {
                Notice::Session(id, event) => {
                    let tab = TabId(id.0);
                    match event {
                        Event::Output => {
                            if !output.contains(&tab) {
                                output.push(tab);
                            }
                            if let Some(record) = self.tabs.get_mut(&tab) {
                                record.dirty_screen = true;
                            }
                        }
                        Event::Title(title) => {
                            if let Some(record) = self.tabs.get_mut(&tab) {
                                record.title = title;
                                cx.notify();
                            }
                        }
                        Event::Pwd(Some(cwd)) => self.update_cwd(tab, cwd, cx),
                        Event::Pwd(None) => {}
                        Event::Bell | Event::Notification { .. } => {
                            if self.trace {
                                eprintln!("tab {}: {event:?}", tab.0);
                            }
                        }
                        Event::Exited(code) => {
                            if let Some(record) = self.tabs.get_mut(&tab) {
                                record.exited = Some(code);
                            }
                            self.close_tab(tab, cx);
                        }
                    }
                }
                Notice::Agent(session, event, payload) => {
                    let tab = TabId(session);
                    if let Some(record) = self.tabs.get_mut(&tab) {
                        let next = agent::reduce(record.agent_state.take(), &event, &payload);
                        if self.trace {
                            eprintln!("tab {}: hook {event} → {next:?}", tab.0);
                        }
                        record.agent_state = next;
                        cx.notify();
                    }
                }
                Notice::Git(root, status) => {
                    if self.trace {
                        eprintln!("git {}: {} entries in {:.1} ms", root.display(), status.entries.len(), status.took_ms);
                    }
                    self.git.insert(root, status);
                    cx.notify();
                }
            }
        }
        for tab in output {
            if let Some(record) = self.tabs.get(&tab) {
                record.view.update(cx, |view, cx| view.refresh(cx));
            }
        }
    }

    /// For sessions whose shell has no integration: the kernel knows the cwd
    /// and the name of the foreground program.
    fn poll_foreground(&mut self, cx: &mut Context<Self>) {
        let mut cwd_updates = Vec::new();
        let mut changed = false;
        for (id, tab) in &mut self.tabs {
            let Some(foreground) = tab.session.foreground() else { continue };
            let agent = AGENTS.iter().find(|a| foreground.comm == **a).map(|a| a.to_string());
            if tab.agent != agent {
                tab.agent = agent;
                changed = true;
            }
            if tab.session.meta().pwd.is_none()
                && let Some(cwd) = foreground.cwd
                && cwd != tab.cwd
            {
                cwd_updates.push((*id, cwd));
            }
        }
        for (id, cwd) in cwd_updates {
            self.update_cwd(id, cwd, cx);
        }
        if changed {
            cx.notify();
        }
    }

    /// Screens to disk, for the tabs that changed since last time.
    fn save_screens(&mut self) {
        let started = Instant::now();
        let mut written = 0usize;
        let mut bytes = 0usize;
        for (id, tab) in &mut self.tabs {
            if !tab.dirty_screen || tab.exited.is_some() {
                continue;
            }
            let session = tab.session.clone();
            self.writer.save_screen_with(&format!("{}.snap", id.0), move || session.snapshot());
            bytes += 1;
            tab.dirty_screen = false;
            tab.has_screen_file = true;
            written += 1;
        }
        if written > 0 {
            if self.trace {
                let _ = bytes;
                eprintln!(
                    "screens: {written} snapshots queued, {:.3} ms on the foreground",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            self.save();
        }
    }

    fn request_git(&mut self) {
        let mut roots: Vec<PathBuf> = self.tabs.values().filter(|t| t.branch.is_some()).map(|t| t.worktree.clone()).collect();
        roots.sort();
        roots.dedup();
        for root in roots {
            let _ = self.git_requests.send(git::Request::Status(root));
        }
    }

    pub fn stage(&mut self, root: PathBuf, path: String, staged: bool) {
        let request = if staged { git::Request::Unstage(root, path) } else { git::Request::Stage(root, path) };
        let _ = self.git_requests.send(request);
    }

    // ------------------------------------------------------------------ state

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            version: state::VERSION,
            windows: self
                .windows
                .iter()
                .map(|(id, r)| WindowState {
                    id: *id,
                    bounds: r.bounds,
                    tree: r.tree.clone(),
                    active_pane: r.active_pane,
                    docks: r.docks.clone(),
                })
                .collect(),
            sessions: self
                .tabs
                .iter()
                .map(|(id, t)| SessionState {
                    tab: *id,
                    cwd: t.cwd.clone(),
                    title: t.title.clone(),
                    screen: t.has_screen_file.then(|| format!("{}.snap", id.0)),
                })
                .collect(),
            projects: self
                .projects
                .values()
                .map(|p| ProjectState { root: p.root.clone(), pinned: p.pinned, color: p.color, last_agent: None })
                .collect(),
            next_tab: self.next_tab,
            next_window: self.next_window,
        }
    }

    pub fn save(&self) {
        self.writer.save(self.snapshot());
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Without a window: GPUI fakes the platform, the ptys are real. This is the
/// fast layer of research/ui-automation, applied to the model that matters.
#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, tempfile::TempDir) {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: temp.path().join("config"), state_dir: temp.path().join("state") };
        let mut config = config::load(&paths);
        // A program that prints nothing: output arrives on the pty thread and
        // wakes the foreground executor from there, which GPUI's test
        // scheduler rightly calls non-deterministic. `cat` on a tty waits.
        config.terminal.shell = Some("cat".into());
        let theme = Arc::new(Theme::dark());
        let ws = cx.new(|cx| Workspace::new(config, paths, theme, Vec::new(), cx));
        (ws, temp)
    }

    #[gpui::test]
    fn a_terminal_makes_a_tab_a_session_and_a_project(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.tabs.len(), 1);
            assert_eq!(ws.windows.len(), 1);
            let tab = ws.tabs.values().next().unwrap();
            assert!(tab.session.is_alive());
            assert_eq!(ws.projects.len(), 1);
            assert!(ws.projects.contains_key(&tab.project));
            assert!(ws.windows.values().next().unwrap().handle.is_some(), "the window opened");
        });
    }

    #[gpui::test]
    fn a_split_opens_a_second_terminal_in_a_new_pane(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let window = ws.read_with(cx, |ws, _| *ws.windows.keys().next().unwrap());
        ws.update(cx, |ws, cx| ws.split(window, Direction::Right, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            let record = &ws.windows[&window];
            assert_eq!(record.tree.panes_in_order().len(), 2);
            assert_eq!(ws.tabs.len(), 2);
            assert_eq!(record.tree.pane(record.active_pane).unwrap().tabs.len(), 1);
        });
    }

    #[gpui::test]
    fn detach_and_attach_move_the_same_session_between_windows(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let window = ws.read_with(cx, |ws, _| *ws.windows.keys().next().unwrap());
        let pane = ws.read_with(cx, |ws, _| ws.windows[&window].active_pane);
        let second = ws.update(cx, |ws, cx| ws.new_terminal(window, pane, temp.path().to_path_buf(), None, cx)).unwrap();
        cx.run_until_parked();
        let session = ws.read_with(cx, |ws, _| ws.tabs[&second].session.clone());

        ws.update(cx, |ws, cx| ws.detach(window, second, None, cx));
        cx.run_until_parked();
        let other = ws.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 2, "a second window");
            assert!(ws.windows[&window].tree.pane_of(second).is_none());
            ws.window_of(second).unwrap()
        });
        assert_ne!(other, window);

        ws.update(cx, |ws, cx| ws.attach(second, window, pane, None, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 1, "the emptied window closed itself");
            assert_eq!(ws.window_of(second), Some(window));
            assert!(Arc::ptr_eq(&ws.tabs[&second].session, &session), "the session is the same object");
            assert!(session.is_alive());
        });
    }

    #[gpui::test]
    fn the_state_round_trips_through_a_restart(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let window = ws.read_with(cx, |ws, _| *ws.windows.keys().next().unwrap());
        ws.update(cx, |ws, cx| ws.split(window, Direction::Down, cx));
        ws.update(cx, |ws, cx| ws.toggle_panel(window, PanelKind::Git, cx));
        cx.run_until_parked();
        ws.update(cx, |ws, _| ws.writer.flush());

        let again = {
            let paths = Paths { config_dir: temp.path().join("config"), state_dir: temp.path().join("state") };
            let mut config = config::load(&paths);
            config.terminal.shell = Some("cat".into());
            let theme = Arc::new(Theme::dark());
            cx.new(|cx| Workspace::new(config, paths, theme, Vec::new(), cx))
        };
        again.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), false, cx));
        cx.run_until_parked();
        again.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 1);
            let record = ws.windows.values().next().unwrap();
            assert_eq!(record.tree.panes_in_order().len(), 2, "both panes came back");
            assert_eq!(ws.tabs.len(), 2, "both sessions came back");
            assert!(record.docks.right.open, "the git dock stayed open");
        });
    }
}
