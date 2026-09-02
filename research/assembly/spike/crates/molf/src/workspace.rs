//! The application's model: sessions, windows, projects — one entity that
//! every window observes.
//!
//! A window never owns a session. It owns a dock (the widget library's), and
//! the dock holds terminal panels by tab id; the tab id names a session that
//! lives here. Moving a tab between windows is taking its panel out of one
//! dock and putting it into another; the session does not notice.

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
    App, AppContext as _, Bounds, Context, Entity, Global, Hsla, WindowAppearance, WindowBounds,
    WindowHandle, WindowOptions, point, px, size,
};
use gpui_component::{
    ActiveTheme as _, Root, TitleBar,
    dock::{DockArea, DockAreaState, DockPlacement, InsertTarget, PanelId, panel_handle},
};
use molf_model::{
    PanelKind, TabId, WindowId,
    project,
    state::{self, ProjectState, SessionState, Snapshot, WindowState, Writer},
};
use molf_session::{Event, Launch, Listener, Session, SessionId};

use crate::{
    agent::{self, AgentState},
    config::{self, Config, Paths},
    git,
    panels::{self, terminal::TerminalPanel},
    terminal_view::TerminalView,
    themes,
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
    pub panel: Entity<TerminalPanel>,
    pub window: WindowId,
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

/// Where a new terminal goes: beside the tab it was split from, or into the
/// centre's first tab group.
#[derive(Clone, Copy, Debug)]
pub struct SplitFrom {
    pub tab: TabId,
    pub placement: gpui_component::Placement,
}

pub struct WindowRecord {
    pub bounds: [f32; 4],
    pub handle: Option<WindowHandle<Root>>,
    pub view: Option<Entity<WindowView>>,
    pub dock: Option<Entity<DockArea>>,
    /// The dock's layout from the last run, until the window opens and loads it.
    pub dock_state: Option<DockAreaState>,
    /// Tabs to put into the dock as soon as it exists.
    pub pending: Vec<(TabId, Option<SplitFrom>)>,
    pub active_tab: Option<TabId>,
    /// A window born from a tear-off starts with its docks closed: it is a
    /// full window (D15), it just does not open looking like a workspace.
    pub docks_closed: bool,
    /// Where a torn-off tab came from, so it can go back with one gesture.
    /// The dock refuses to drag the last panel out of a window — that is its
    /// rule for not leaving a dock empty — so the way back is a command.
    pub origin: Option<WindowId>,
}

pub struct Project {
    pub root: PathBuf,
    pub name: String,
    pub pinned: bool,
    pub color: u8,
    pub git: bool,
}

pub struct Workspace {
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
    pub fn new(config: Config, paths: Paths, problems: Vec<String>, cx: &mut Context<Self>) -> Self {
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
        for (period, job) in [(2000u64, 0u8), (5000, 1), (3000, 2)] {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(period)).await;
                    let alive = this.update(cx, |ws, cx| match job {
                        0 => ws.poll_foreground(cx),
                        1 => ws.save_screens(cx),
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
                self.new_terminal(window, cwd, None, None, cx);
                self.open_window(window, cx);
            }
        }
        self.save(cx);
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
        for w in &snapshot.windows {
            let dock_state = w.dock.clone().and_then(|value| serde_json::from_value::<DockAreaState>(value).ok());
            self.windows.insert(
                w.id,
                WindowRecord {
                    bounds: w.bounds,
                    handle: None,
                    view: None,
                    dock: None,
                    dock_state,
                    pending: Vec::new(),
                    active_tab: None,
                    docks_closed: false,
                    origin: None,
                },
            );
            self.next_window = self.next_window.max(w.id.0 + 1);
        }
        let first_window = self.windows.keys().next().copied();
        for session in &snapshot.sessions {
            let window = if self.windows.contains_key(&session.window) { session.window } else { first_window.unwrap_or(WindowId(1)) };
            let screen = session.screen.as_deref().and_then(|name| state::load_screen(&self.paths.state_dir, name));
            let cwd = if session.cwd.is_dir() { session.cwd.clone() } else { home() };
            if let Some(mut tab) = self.spawn_tab(session.tab, window, cwd, screen, cx) {
                tab.title = session.title.clone();
                tab.has_screen_file = session.screen.is_some();
                self.tabs.insert(session.tab, tab);
                self.next_tab = self.next_tab.max(session.tab.0 + 1);
                // The dock's saved layout will claim it by id; anything the
                // layout does not mention is added afterwards.
                if let Some(record) = self.windows.get_mut(&window)
                    && !dock_mentions(record.dock_state.as_ref(), session.tab)
                {
                    record.pending.push((session.tab, None));
                }
            }
        }
        // A window whose sessions all failed is not worth opening (W13).
        let empty: Vec<WindowId> = self
            .windows
            .keys()
            .filter(|id| !self.tabs.values().any(|t| t.window == **id))
            .copied()
            .collect();
        for id in empty {
            self.windows.remove(&id);
        }
        if self.windows.is_empty() {
            let window = self.new_window_record([120.0, 80.0, 1280.0, 800.0]);
            self.new_terminal(window, home(), None, None, cx);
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
        self.windows.insert(
            id,
            WindowRecord { bounds, handle: None, view: None, dock: None, dock_state: None, pending: Vec::new(), active_tab: None, docks_closed: false, origin: None },
        );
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
            // The library's title bar is drawn inside the window; the
            // platform still wants a title for the task list and the
            // compositor's window list.
            let mut titlebar = TitleBar::title_bar_options();
            titlebar.title = Some(crate::t!("window-title").into());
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
            let mut built: Option<Entity<WindowView>> = None;
            let opened = cx.open_window(options, {
                let workspace = workspace.clone();
                |window, cx| {
                    let view = cx.new(|cx| WindowView::new(id, workspace, window, cx));
                    built = Some(view.clone());
                    cx.new(|cx| Root::new(view, window, cx))
                }
            });
            match opened {
                Ok(handle) => workspace.update(cx, |ws, cx| {
                    if let Some(record) = ws.windows.get_mut(&id) {
                        record.handle = Some(handle);
                        record.view = built;
                    }
                    cx.notify();
                }),
                Err(error) => eprintln!("window {id:?} did not open: {error}"),
            }
        });
    }

    /// The window view built its dock: the model learns of it and hands over
    /// the tabs that were waiting for it.
    pub fn take_pending(&mut self, id: WindowId, dock: Entity<DockArea>) -> Vec<(TabId, Option<SplitFrom>)> {
        let Some(record) = self.windows.get_mut(&id) else { return Vec::new() };
        record.dock = Some(dock);
        record.dock_state = None;
        std::mem::take(&mut record.pending)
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
        self.windows.remove(&id);
        let tabs: Vec<TabId> = self.tabs.iter().filter(|(_, t)| t.window == id).map(|(id, _)| *id).collect();
        for tab in tabs {
            self.drop_tab(tab);
        }
        cx.notify();
        if self.windows.is_empty() {
            self.quit(cx);
        } else {
            self.save(cx);
        }
    }

    /// W13: a window without tabs goes. The record goes now; the platform
    /// window follows once the current update is over.
    fn close_window_if_empty(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let has_tabs = self.tabs.values().any(|t| t.window == id);
        if has_tabs {
            return;
        }
        let Some(record) = self.windows.remove(&id) else { return };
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
        self.save_screens(cx);
        self.writer.save(self.snapshot(cx));
        self.writer.flush();
        cx.quit();
    }

    pub fn window_bounds_changed(&mut self, id: WindowId, bounds: [f32; 4], cx: &App) {
        if let Some(record) = self.windows.get_mut(&id)
            && record.bounds != bounds
        {
            record.bounds = bounds;
            self.save(cx);
        }
    }

    // ------------------------------------------------------------------ tabs

    fn spawn_tab(&mut self, id: TabId, window: WindowId, cwd: PathBuf, restore: Option<Vec<u8>>, cx: &mut Context<Self>) -> Option<Tab> {
        let mut launch = Launch::shell(cwd.clone());
        if let Some(shell) = &self.config.terminal.shell {
            launch.program = shell.clone();
        }
        launch.scrollback = self.config.terminal.scrollback;
        launch.restore = restore;
        launch.colors = Some(self.terminal_colors(cx));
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
            let size = self.config.terminal.font_size;
            move |cx| TerminalView::new(session, size, cx)
        });
        let panel = cx.new({
            let (view, workspace) = (view.clone(), cx.entity());
            move |_| TerminalPanel::new(id, window, view, workspace)
        });
        let resolved = self.touch_project(&cwd);
        Some(Tab {
            session,
            view,
            panel,
            window,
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

    /// A new terminal in a window: into the dock now if the window is open,
    /// as soon as it is otherwise.
    pub fn new_terminal(
        &mut self,
        window: WindowId,
        cwd: PathBuf,
        restore: Option<Vec<u8>>,
        split: Option<SplitFrom>,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let id = TabId(self.next_tab);
        self.next_tab += 1;
        let tab = self.spawn_tab(id, window, cwd, restore, cx)?;
        self.tabs.insert(id, tab);
        self.windows.get_mut(&window)?.pending.push((id, split));
        self.flush_pending(window, cx);
        self.request_git();
        cx.notify();
        self.save(cx);
        Some(id)
    }

    /// Put waiting tabs into the window's dock. Deferred: the dock's own
    /// callbacks come back into the workspace, and it is leased right now.
    fn flush_pending(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get_mut(&window) else { return };
        let (Some(handle), Some(dock)) = (record.handle, record.dock.clone()) else { return };
        let pending = std::mem::take(&mut record.pending);
        if pending.is_empty() {
            return;
        }
        let items: Vec<(Entity<TerminalPanel>, Option<(PanelId, gpui_component::Placement)>)> = pending
            .into_iter()
            .filter_map(|(tab, split)| {
                let panel = self.tabs.get(&tab)?.panel.clone();
                let beside = split.and_then(|s| self.tabs.get(&s.tab).map(|t| (PanelId::from(t.panel.entity_id()), s.placement)));
                Some((panel, beside))
            })
            .collect();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, win, cx| {
                dock.update(cx, |dock, cx| {
                    for (panel, beside) in items {
                        // Only now: the removal from the previous dock was
                        // deferred before this, and `on_removed` must still
                        // see `moving` when it runs.
                        panel.update(cx, |p, _| {
                            p.window = window;
                            p.moving = false;
                        });
                        // Through the handle, not the bare entity: only the
                        // handle carries the title the skin draws on the tab.
                        dock.add_panel_view(panel_handle(panel.clone()), DockPlacement::Center, None, win, cx);
                        if let Some((anchor, placement)) = beside
                            && let Some(node) = dock.layout(DockPlacement::Center).and_then(|tree| tree.find_panel_node(anchor))
                        {
                            let id = PanelId::from(panel.entity_id());
                            dock.move_panel(id, InsertTarget::Split { node, placement, size: None }, win, cx);
                        }
                    }
                });
            });
        });
    }

    fn drop_tab(&mut self, tab: TabId) {
        if let Some(record) = self.tabs.remove(&tab) {
            record.session.kill();
            if record.has_screen_file {
                state::remove_screen(&self.paths.state_dir, &format!("{}.snap", tab.0));
            }
        }
    }

    /// Take a tab's panel out of its dock; the dock answers with `on_removed`,
    /// which is where the session is closed. A tab not in any dock yet is
    /// closed at once.
    pub fn remove_from_dock(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get(&tab) else { return };
        let window = record.window;
        let panel = record.panel.clone();
        let (Some(handle), Some(dock)) = self.windows.get(&window).map(|w| (w.handle, w.dock.clone())).unwrap_or((None, None)) else {
            self.close_tab(tab, cx);
            return;
        };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, win, cx| {
                dock.update(cx, |dock, cx| dock.remove_panel(panel, win, cx));
            });
        });
    }

    /// The tab is gone from its dock (or never was): the session ends.
    pub fn close_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(window) = self.tabs.get(&tab).map(|t| t.window) else { return };
        self.drop_tab(tab);
        if let Some(record) = self.windows.get_mut(&window)
            && record.active_tab == Some(tab)
        {
            record.active_tab = None;
        }
        self.close_window_if_empty(window, cx);
        self.prune_projects();
        cx.notify();
        self.save(cx);
    }

    /// The dock made a tab the visible one of its group.
    pub fn tab_activated(&mut self, window: WindowId, tab: TabId, cx: &mut Context<Self>) {
        if let Some(record) = self.windows.get_mut(&window) {
            record.active_tab = Some(tab);
        }
        self.focus_tab(tab, cx);
        cx.notify();
    }

    fn focus_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if let Some(record) = self.tabs.get(&tab) {
            record.view.update(cx, |view, cx| {
                view.wants_focus = true;
                cx.notify();
            });
        }
    }

    /// Bring a tab up wherever it is: its tab group selects it, its window
    /// comes forward. Selection goes through the dock so both stay in step.
    pub fn activate(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get(&tab) else { return };
        let window = record.window;
        let panel_id = PanelId::from(record.panel.entity_id());
        let Some(win) = self.windows.get(&window) else { return };
        let (Some(handle), Some(dock)) = (win.handle, win.dock.clone()) else { return };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, win, cx| {
                win.activate_window();
                dock.update(cx, |dock, cx| {
                    if let Some(node) = dock.layout(DockPlacement::Center).and_then(|tree| tree.find_panel_node(panel_id)) {
                        dock.move_panel(panel_id, InsertTarget::Tabs { node, ix: None, activate: true }, win, cx);
                    }
                });
            });
        });
    }

    pub fn split(&mut self, window: WindowId, placement: gpui_component::Placement, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get(&window) else { return };
        let Some(active) = record.active_tab else { return };
        let cwd = self.tabs.get(&active).map(|t| t.cwd.clone()).unwrap_or_else(home);
        self.new_terminal(window, cwd, None, Some(SplitFrom { tab: active, placement }), cx);
    }

    /// Take a tab into its own window (W10). Its panel leaves this dock and
    /// waits for the new window's dock; the session runs on throughout.
    pub fn detach(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.detach_at(tab, None, cx);
    }

    /// The same, at a point on the desktop when a drop said where.
    pub fn detach_at(&mut self, tab: TabId, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get(&tab) else { return };
        let source = record.window;
        if self.tabs.values().filter(|t| t.window == source).count() < 2 {
            return;
        }
        let [x, y, w, h] = self.windows.get(&source).map(|r| r.bounds).unwrap_or([120.0, 80.0, 1280.0, 800.0]);
        let bounds = match at {
            Some((px, py)) => [px - 60.0, py - 20.0, (w * 0.8).max(600.0), (h * 0.8).max(400.0)],
            None => [x + 60.0, y + 60.0, (w * 0.8).max(600.0), (h * 0.8).max(400.0)],
        };
        let target = self.new_window_record(bounds);
        if let Some(record) = self.windows.get_mut(&target) {
            record.docks_closed = true;
            record.origin = Some(source);
        }
        self.move_tab(tab, target, cx);
        self.open_window(target, cx);
    }

    /// The window a torn-off tab would go back to: where it came from if that
    /// window still exists, any other window otherwise.
    pub fn reattach_target(&self, window: WindowId) -> Option<WindowId> {
        let record = self.windows.get(&window)?;
        match record.origin {
            Some(origin) if self.windows.contains_key(&origin) => Some(origin),
            _ => self.windows.keys().find(|id| **id != window).copied(),
        }
    }

    /// A lone tab's window folds back into another window. The same gesture
    /// as tearing off, read the other way.
    pub fn reattach(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let Some(target) = self.reattach_target(window) else { return };
        let tabs: Vec<TabId> = self.tabs.iter().filter(|(_, t)| t.window == window).map(|(id, _)| *id).collect();
        for tab in tabs {
            self.move_tab(tab, target, cx);
        }
    }

    /// A tab dragged out of a window and released: over another of our
    /// windows it goes there, over nothing it becomes a window of its own.
    /// Geometry over recorded bounds, as in research/window-drag.
    pub fn drop_panel_outside(&mut self, from: WindowId, panel: PanelId, global: (f32, f32), cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|(_, t)| PanelId::from(t.panel.entity_id()) == panel).map(|(id, _)| *id) else {
            return;
        };
        let over = self
            .windows
            .iter()
            .rev()
            .find(|(id, r)| {
                let [x, y, w, h] = r.bounds;
                **id != from && global.0 >= x && global.1 >= y && global.0 <= x + w && global.1 <= y + h
            })
            .map(|(id, _)| *id);
        match over {
            Some(target) => self.move_tab(tab, target, cx),
            None => self.detach_at(tab, Some(global), cx),
        }
    }

    /// Move a tab to another window: out of one dock, into the next.
    pub fn move_tab(&mut self, tab: TabId, target: WindowId, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get_mut(&tab) else { return };
        let source = record.window;
        if source == target || !self.windows.contains_key(&target) {
            return;
        }
        record.window = target;
        let panel = record.panel.clone();
        panel.update(cx, |p, _| {
            p.moving = true;
            p.window = target;
        });
        if let Some(src) = self.windows.get(&source)
            && let (Some(handle), Some(dock)) = (src.handle, src.dock.clone())
        {
            let panel = panel.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, win, cx| dock.update(cx, |dock, cx| dock.remove_panel(panel, win, cx)));
            });
        }
        if let Some(src) = self.windows.get_mut(&source)
            && src.active_tab == Some(tab)
        {
            src.active_tab = None;
        }
        if let Some(dst) = self.windows.get_mut(&target) {
            dst.pending.push((tab, None));
        }
        self.flush_pending(target, cx);
        self.close_window_if_empty(source, cx);
        cx.notify();
        self.save(cx);
    }

    // ----------------------------------------------------------------- docks

    pub fn placement_of(&self, kind: PanelKind) -> DockPlacement {
        let side = match kind {
            PanelKind::Projects => self.config.docks.projects,
            PanelKind::Git => self.config.docks.git,
        };
        match side {
            molf_model::DockSide::Left => DockPlacement::Left,
            molf_model::DockSide::Right => DockPlacement::Right,
            molf_model::DockSide::Bottom => DockPlacement::Bottom,
        }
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
        self.save(cx);
    }

    /// A project's colour from the theme's chart palette, so it changes with
    /// the theme instead of clashing with it.
    pub fn palette(&self, color: u8, cx: &App) -> Hsla {
        let t = cx.theme();
        let palette = [t.chart_1, t.chart_2, t.chart_3, t.chart_4, t.chart_5, t.cyan, t.magenta, t.yellow];
        palette[color as usize % palette.len()]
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
        self.save(cx);
    }

    // ------------------------------------------------------------------ theme

    fn terminal_colors(&self, cx: &App) -> (molf_session::Rgb, molf_session::Rgb) {
        let t = cx.theme();
        (panels::engine_rgb(t.foreground), panels::engine_rgb(t.background))
    }

    /// Apply the configured themes for the desktop's current appearance and
    /// tell every terminal what its default colours are now.
    pub fn apply_appearance(&mut self, appearance: WindowAppearance, cx: &mut Context<Self>) {
        themes::apply(&self.config.appearance, appearance, cx);
        let (fg, bg) = self.terminal_colors(cx);
        for tab in self.tabs.values() {
            tab.session.set_colors(fg, bg);
            tab.view.update(cx, |view, cx| view.refresh(cx));
        }
        cx.refresh_windows();
        cx.notify();
    }

    /// Pick a theme by name for the mode it belongs to; the choice lands in
    /// the user's settings file.
    pub fn select_theme(&mut self, name: &str, appearance: WindowAppearance, cx: &mut Context<Self>) {
        let mode = gpui_component::ThemeRegistry::global(cx).themes().get(name).map(|t| t.mode);
        let Some(mode) = mode else { return };
        let key = if mode.is_dark() {
            self.config.appearance.dark = name.to_string();
            "appearance.dark"
        } else {
            self.config.appearance.light = name.to_string();
            "appearance.light"
        };
        // A pinned mode that does not match the theme's would hide the pick.
        let mode_choice = match (self.config.appearance.mode, mode.is_dark()) {
            (config::ThemeChoice::Light, true) => Some(config::ThemeChoice::Dark),
            (config::ThemeChoice::Dark, false) => Some(config::ThemeChoice::Light),
            _ => None,
        };
        if let Some(choice) = mode_choice {
            self.config.appearance.mode = choice;
            let _ = config::write_setting(&self.paths, "appearance.mode", serde_json::json!(themes::mode_name(choice)));
        }
        if let Err(error) = config::write_setting(&self.paths, key, serde_json::json!(name)) {
            self.problems.push(format!("settings not written: {error}"));
        }
        self.apply_appearance(appearance, cx);
    }

    pub fn select_mode(&mut self, mode: config::ThemeChoice, appearance: WindowAppearance, cx: &mut Context<Self>) {
        self.config.appearance.mode = mode;
        if let Err(error) = config::write_setting(&self.paths, "appearance.mode", serde_json::json!(themes::mode_name(mode))) {
            self.problems.push(format!("settings not written: {error}"));
        }
        self.apply_appearance(appearance, cx);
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
                            self.remove_from_dock(tab, cx);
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

    /// Screens to disk, for the tabs that changed since last time. The
    /// encoding happens on the writer thread.
    fn save_screens(&mut self, cx: &App) {
        let started = Instant::now();
        let mut written = 0usize;
        for (id, tab) in &mut self.tabs {
            if !tab.dirty_screen || tab.exited.is_some() {
                continue;
            }
            let session = tab.session.clone();
            self.writer.save_screen_with(&format!("{}.snap", id.0), move || session.snapshot());
            tab.dirty_screen = false;
            tab.has_screen_file = true;
            written += 1;
        }
        if written > 0 {
            if self.trace {
                eprintln!("screens: {written} snapshots queued, {:.3} ms on the foreground", started.elapsed().as_secs_f64() * 1000.0);
            }
            self.save(cx);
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

    pub fn commit(&mut self, root: PathBuf, message: String) {
        let _ = self.git_requests.send(git::Request::Commit(root, message));
    }

    // ------------------------------------------------------------------ state

    fn snapshot(&self, cx: &App) -> Snapshot {
        Snapshot {
            version: state::VERSION,
            windows: self
                .windows
                .iter()
                .map(|(id, r)| WindowState {
                    id: *id,
                    bounds: r.bounds,
                    dock: r
                        .dock
                        .as_ref()
                        .map(|dock| dock.read(cx).dump(cx))
                        .or_else(|| r.dock_state.clone())
                        .and_then(|state| serde_json::to_value(state).ok()),
                })
                .collect(),
            sessions: self
                .tabs
                .iter()
                .map(|(id, t)| SessionState {
                    tab: *id,
                    window: t.window,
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

    pub fn save(&self, cx: &App) {
        self.writer.save(self.snapshot(cx));
    }
}

/// Whether a saved dock layout names this tab, so restoring does not add it
/// twice.
fn dock_mentions(state: Option<&DockAreaState>, tab: TabId) -> bool {
    fn walk(node: &gpui_component::dock::PanelState, tab: TabId) -> bool {
        if node.panel_name == panels::terminal::NAME
            && let gpui_component::dock::PanelInfo::Panel(value) = &node.info
            && value.get("tab").and_then(|v| v.as_u64()) == Some(tab.0)
        {
            return true;
        }
        node.children.iter().any(|child| walk(child, tab))
    }
    let Some(state) = state else { return false };
    walk(&state.center, tab)
        || [&state.left_dock, &state.right_dock, &state.bottom_dock]
            .into_iter()
            .flatten()
            .any(|dock| walk(dock.panel(), tab))
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Without a window: GPUI fakes the platform, the ptys are real.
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
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::themes::init(cx);
        });
        let ws = cx.new(|cx| Workspace::new(config, paths, Vec::new(), cx));
        cx.update(|cx| crate::panels_registry::register(ws.clone(), cx));
        (ws, temp)
    }

    fn tabs_in(ws: &Entity<Workspace>, window: WindowId, cx: &mut TestAppContext) -> usize {
        ws.read_with(cx, |ws, _| ws.tabs.values().filter(|t| t.window == window).count())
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
            assert!(ws.projects.contains_key(&tab.project));
            let record = ws.windows.values().next().unwrap();
            assert!(record.handle.is_some(), "the window opened");
            assert!(record.dock.is_some(), "the dock exists");
            assert!(record.pending.is_empty(), "the tab went into the dock");
        });
    }

    #[gpui::test]
    fn a_split_opens_a_second_terminal_beside_the_first(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let window = ws.read_with(cx, |ws, _| *ws.windows.keys().next().unwrap());
        ws.update(cx, |ws, cx| ws.split(window, gpui_component::Placement::Right, cx));
        cx.run_until_parked();
        assert_eq!(tabs_in(&ws, window, cx), 2);
        let groups = ws.read_with(cx, |ws, cx| {
            let dock = ws.windows[&window].dock.clone().unwrap();
            let dock = dock.read(cx);
            dock.layout(DockPlacement::Center).map(|tree| tree.panels().count()).unwrap_or(0)
        });
        assert_eq!(groups, 2, "both panels are in the centre");
    }

    #[gpui::test]
    fn detach_and_move_back_carry_the_same_session(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let window = ws.read_with(cx, |ws, _| *ws.windows.keys().next().unwrap());
        let second = ws.update(cx, |ws, cx| ws.new_terminal(window, temp.path().to_path_buf(), None, None, cx)).unwrap();
        cx.run_until_parked();
        let session = ws.read_with(cx, |ws, _| ws.tabs[&second].session.clone());

        ws.update(cx, |ws, cx| ws.detach(second, cx));
        cx.run_until_parked();
        let other = ws.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 2, "a second window");
            ws.tabs[&second].window
        });
        assert_ne!(other, window);
        assert_eq!(tabs_in(&ws, other, cx), 1);

        ws.update(cx, |ws, cx| ws.move_tab(second, window, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 1, "the emptied window closed itself");
            assert_eq!(ws.tabs[&second].window, window);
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
        ws.update(cx, |ws, cx| ws.split(window, gpui_component::Placement::Bottom, cx));
        cx.run_until_parked();
        ws.update(cx, |ws, cx| {
            ws.save(cx);
            ws.writer.flush();
        });

        let again = {
            let paths = Paths { config_dir: temp.path().join("config"), state_dir: temp.path().join("state") };
            let mut config = config::load(&paths);
            config.terminal.shell = Some("cat".into());
            cx.new(|cx| Workspace::new(config, paths, Vec::new(), cx))
        };
        cx.update(|cx| crate::panels_registry::register(again.clone(), cx));
        again.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), false, cx));
        cx.run_until_parked();
        again.read_with(cx, |ws, cx| {
            assert_eq!(ws.windows.len(), 1);
            assert_eq!(ws.tabs.len(), 2, "both sessions came back");
            let record = ws.windows.values().next().unwrap();
            let dock = record.dock.clone().expect("the dock was built").read(cx);
            let panels = dock.layout(DockPlacement::Center).map(|t| t.panels().count()).unwrap_or(0);
            assert_eq!(panels, 2, "the dock layout named both terminals");
        });
    }
}
