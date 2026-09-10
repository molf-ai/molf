//! The application's model: sessions, windows, projects — one entity that
//! every window observes.
//!
//! A window never owns a session. It owns a dock (the widget library's), and
//! the dock holds terminal panels by tab id; the tab id names a session that
//! lives here. Moving a tab between windows is taking its panel out of one
//! dock and putting it into another; the session does not notice. Closing
//! a tab takes the panel out of its dock and puts it nowhere: the session
//! runs on, listed and one click from a window again. Only "Close session"
//! ends it (D23).
//!
//! Projects are bookmarks a person made (D22): they appear only through
//! "New project…" and go only through "Remove project". A session is filed
//! under one of them or under none; nothing about that is derived from a
//! folder.
//!
//! Two kinds of change leave this entity (D20). A **list** change — a session
//! came or went, a name, a home project, an agent's dot, the window a session
//! is shown in — is emitted as [`ListChanged`], and the projects list redraws
//! on nothing else. A **live** change — the folder, the branch, git's
//! counters, the terminal's title — only notifies, and only when the value
//! differs. The list is a map; the live signals are the weather.

use std::{
    cell::Cell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc::Sender},
    time::{Duration, Instant},
};

use futures::{
    StreamExt as _,
    channel::mpsc::{UnboundedSender, unbounded},
};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, Global, Hsla, WeakEntity,
    WindowAppearance, WindowBounds, WindowHandle, WindowOptions, point, px, size,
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
use molf_client::{Client, Event, Launch, RemoteSession};
use molf_proto::{SessionId, SessionInfo};

use crate::{
    agent::{self, AgentState},
    config::{self, Config, Paths},
    git, names,
    panels::{self, projects::ProjectsPanel, terminal::TerminalPanel},
    terminal_view::TerminalView,
    themes,
    window_view::WindowView,
};

/// Programs that mean "an agent is in this terminal", by the name the kernel
/// reports for the foreground process. Presence only; the state comes from
/// hooks (log.md, п. 5).
const AGENTS: &[&str] = &["claude", "codex", "aider", "gemini", "cursor-agent", "opencode", "amp"];

/// Programs whose `/proc` cwd is worth believing: a shell at its prompt. A
/// program in the middle of a run has a cwd of its own that says nothing
/// about where the next command will start.
const SHELLS: &[&str] = &["bash", "zsh", "fish", "sh", "dash", "nu", "elvish", "xonsh", "ksh", "tcsh", "csh", "pwsh"];

/// How long OSC 7 must hold still before it is believed. A shell that
/// reports the folder twice per command (before and after `cd` in a script)
/// would otherwise redraw the second line twice.
const CWD_SETTLE: Duration = Duration::from_millis(500);

pub enum Notice {
    Session(SessionId, Event),
    /// A screen the daemon patched. The heaviest notice by far, which is why
    /// it is its own arm and not an `Event`.
    Screen(molf_proto::ScreenDelta),
    /// The daemon's own view of a session: title, folder, whether the process
    /// is still there, what is in the foreground.
    Info(SessionInfo),
    Git(PathBuf, git::Status),
    Agent(u64, String, serde_json::Value),
}

/// The list's structure or labels changed. The projects list subscribes to
/// this and to nothing else.
pub struct ListChanged;

/// What background threads send notices through. They never own the
/// channel's sender: the last sender to drop closes the channel, and closing
/// wakes the pump — from a pty thread, if the pty thread held it. GPUI's test
/// scheduler calls a wake from a foreign thread non-determinism, and this
/// was the flaky test of log.md, п. 14. The workspace clears the tap in its
/// `Drop`, on the main thread, before its own sender goes.
pub struct NoticeTap(Mutex<Option<UnboundedSender<Notice>>>);

impl NoticeTap {
    fn send(&self, notice: Notice) {
        if let Ok(guard) = self.0.lock()
            && let Some(sender) = guard.as_ref()
        {
            let _ = sender.unbounded_send(notice);
        }
    }
}

pub struct Tab {
    pub session: Arc<RemoteSession>,
    pub view: Entity<TerminalView>,
    pub panel: Entity<TerminalPanel>,
    /// The window whose dock shows the session, or none: a closed tab is a
    /// running session that no window shows.
    pub window: Option<WindowId>,

    // ---- the list: changes here emit `ListChanged`
    /// The project the session is filed under, or none. Inherited from the
    /// session it was opened from, moved only by a person's action (or an
    /// agent start inside a registered project, which is one) — never by
    /// `cd`, and never created by anything but "New project…" (D22).
    pub home: Option<PathBuf>,
    /// The folder the session was opened in; the bottom rung of the name.
    pub default_name: String,
    /// What the first prompt of an agent run said.
    pub prompt_name: Option<String>,
    /// What the person typed. Nothing overwrites it.
    pub user_name: Option<String>,
    /// Which agent program is in the foreground, by name — presence.
    pub agent: Option<String>,
    /// What its hooks said — state. Independent of presence on purpose: an
    /// agent without hooks is still shown as present.
    pub agent_state: Option<AgentState>,
    /// A finished turn stays marked until the person looks at the session.
    pub seen: bool,
    /// The folder has been in another project long enough to say so.
    pub away: bool,

    // ---- live: changes here notify, and only when the value differs
    pub cwd: PathBuf,
    /// The repository root (or the folder itself) the cwd resolves to.
    pub live_root: PathBuf,
    /// The registered project the cwd lies in right now, if any. Only this
    /// can earn the "elsewhere" mark and the automatic move: an unregistered
    /// folder is not a thing the list knows about.
    pub live_project: Option<PathBuf>,
    pub worktree: PathBuf,
    pub branch: Option<String>,
    pub linked_worktree: bool,
    /// The title the program set. Shown in a tooltip at most (D21).
    pub title: String,
    /// For the switcher's ordering; it does not reorder the list.
    pub last_active: Option<Instant>,

    // ---- plumbing
    away_since: Option<Instant>,
    away_generation: u64,
    cwd_generation: u64,
    pending_cwd: Option<PathBuf>,
    /// The previous `/proc` reading; a folder is believed on the second
    /// reading that agrees.
    proc_cwd: Option<PathBuf>,
    /// The shell has reported its folder itself (OSC 7) at least once. From
    /// then on `/proc` is not consulted: it can only contradict the shell,
    /// as it does for a subshell without integration.
    integrated: bool,
    /// The first prompt of this agent run has been seen.
    prompt_named_run: bool,
    pub dirty_screen: bool,
    pub has_screen_file: bool,
    pub exited: Option<i32>,
}

impl Tab {
    /// The name, down the ladder: user, prompt, folder.
    pub fn label(&self) -> String {
        self.user_name.clone().or_else(|| self.prompt_name.clone()).unwrap_or_else(|| self.default_name.clone())
    }

    pub fn shown(&self) -> bool {
        self.window.is_some()
    }

    /// Closing this would interrupt an agent: something is in the
    /// foreground, or the hooks say a turn is under way.
    pub fn agent_alive(&self) -> bool {
        self.agent.is_some() || matches!(self.agent_state, Some(AgentState::Working) | Some(AgentState::Waiting(_)))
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
    /// This window's projects list, for the key that puts focus into it.
    /// Weak: the dock owns the panel.
    pub projects_panel: Option<WeakEntity<ProjectsPanel>>,
}

pub struct Project {
    pub root: PathBuf,
    /// The folder's name, unless the person typed another.
    pub name: String,
    pub renamed: bool,
    pub color: u8,
    pub git: bool,
}

/// What "New project…" would do with a typed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathCheck {
    NoSuchFolder,
    /// This very project exists.
    Exists(PathBuf),
    /// The path lies inside a registered project (a worktree, a subfolder):
    /// one repository is one project (D16 as a matching rule).
    Inside(PathBuf),
    /// A repository; `root` is its main worktree, which may differ from
    /// what was typed.
    Git { root: PathBuf, branch: Option<String>, typed: PathBuf },
    Folder(PathBuf),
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
    /// For the deferred save (see `save`).
    this: WeakEntity<Workspace>,
    save_pending: Cell<bool>,
    /// Held so the channel stays open for as long as the workspace lives;
    /// dropped last, on the main thread.
    notices: UnboundedSender<Notice>,
    tap: Arc<NoticeTap>,
    /// The daemon. Every session in `tabs` lives there, not here, which is the
    /// whole difference between this workspace and the one in
    /// `research/assembly` it was carried over from.
    pub client: Arc<Client>,
    /// Sessions the daemon already had when this window opened. Adopted rather
    /// than started: a session that outlived the last window is exactly what
    /// the daemon is for.
    adoptable: Vec<SessionInfo>,
    git_requests: Sender<git::Request>,
    quitting: bool,
}

pub struct WorkspaceHandle(pub Entity<Workspace>);
impl Global for WorkspaceHandle {}

impl EventEmitter<ListChanged> for Workspace {}

impl Workspace {
    pub fn new(
        config: Config,
        paths: Paths,
        problems: Vec<String>,
        client: Arc<Client>,
        updates: std::sync::mpsc::Receiver<molf_proto::Update>,
        cx: &mut Context<Self>,
    ) -> Self {
        config::ensure_dir(&paths.state_dir);
        let writer = Writer::start(paths.state_dir.clone());
        let (notices, receiver) = unbounded::<Notice>();
        let tap = Arc::new(NoticeTap(Mutex::new(Some(notices.clone()))));
        let git_requests = git::start({
            let tap = tap.clone();
            move |root, status| tap.send(Notice::Git(root, status))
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

        // What the daemon already had. Asked once, here, because from now on
        // the list is kept by the updates below.
        let adoptable = match client.call(molf_proto::Call::ListSessions) {
            molf_proto::CallResult::Sessions { sessions } => sessions,
            _ => Vec::new(),
        };

        // The socket's unsolicited half, turned into the notices the workspace
        // already knew how to handle. This is the seam: in the assembly the
        // same notices came from a callback the engine invoked in-process.
        {
            let tap = tap.clone();
            std::thread::spawn(move || {
                while let Ok(update) = updates.recv() {
                    match update {
                        molf_proto::Update::Screen { delta } => {
                            tap.send(Notice::Screen(delta));
                        }
                        molf_proto::Update::SessionExited { session, code } => {
                            tap.send(Notice::Session(session, Event::Exited(code)));
                        }
                        molf_proto::Update::Meta(meta) => {
                            if let Some(title) = meta.title {
                                tap.send(Notice::Session(meta.session, Event::Title(title)));
                            }
                            if let Some(cwd) = meta.cwd {
                                tap.send(Notice::Session(
                                    meta.session,
                                    Event::Pwd(Some(std::path::PathBuf::from(cwd))),
                                ));
                            }
                            if meta.bell {
                                tap.send(Notice::Session(meta.session, Event::Bell));
                            }
                        }
                        molf_proto::Update::SessionAdded { session }
                        | molf_proto::Update::SessionChanged { session } => {
                            tap.send(Notice::Info(session));
                        }
                        molf_proto::Update::Agent { session, event, payload } => {
                            tap.send(Notice::Agent(session.0, event, payload));
                        }
                        molf_proto::Update::Unknown => {}
                    }
                }
            });
        }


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
            this: cx.weak_entity(),
            save_pending: Cell::new(false),
            notices,
            tap,
            client,
            adoptable,
            git_requests,
            quitting: false,
        }
    }

    /// A workspace for a test, on whatever daemon is running — starting one if
    /// there is none, exactly as a window does. The sessions these tests make
    /// are real ptys on that daemon and are killed when the workspace goes.
    #[cfg(test)]
    pub fn for_test(
        config: Config,
        paths: Paths,
        problems: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        // A daemon of this test's own, on a socket beside its state. The two
        // workspaces of a restart test share it, which is the point: the
        // second one has to find the first one's sessions still running.
        let socket = paths.state_dir.join("test.sock");
        let encoding = molf_proto::Encoding::MessagePack;
        let pair = molf_client::Client::open_at(&socket, encoding).or_else(|_| {
            std::fs::create_dir_all(&paths.state_dir).ok();
            let _ = std::fs::remove_file(&socket);
            let listener = std::os::unix::net::UnixListener::bind(&socket).expect("test socket");
            molf_daemon::run_in_process(listener);
            molf_client::Client::open_at(&socket, encoding)
        });
        let (client, updates) = pair.expect("a daemon for the test");
        Self::new(config, paths, problems, client, updates, cx)
    }

    /// The list's shape or labels changed: the list redraws, and so does the
    /// window chrome.
    fn list_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(ListChanged);
        cx.notify();
    }

    // ----------------------------------------------------------------- start

    pub fn bootstrap(&mut self, cwd: PathBuf, fresh: bool, cx: &mut Context<Self>) {
        let restored = if fresh { None } else { state::load(&self.paths.state_dir) };
        match restored {
            Some(snapshot) if !snapshot.windows.is_empty() => self.restore(snapshot, cx),
            _ => {
                let window = self.new_window_record([120.0, 80.0, 1280.0, 800.0]);
                self.new_terminal(window, cwd, None, None, None, cx);
                self.open_window(window, cx);
            }
        }
        self.save(cx);
    }

    fn restore(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let started = Instant::now();
        self.next_tab = snapshot.next_tab.max(1);
        self.next_window = snapshot.next_window.max(1);
        // A version-3 file registered every folder a session happened to
        // open in; only the ones the person pinned were theirs. Taking the
        // rest along would replay the old behaviour once (D22).
        for p in snapshot.projects.iter().filter(|p| snapshot.version >= 4 || p.pinned) {
            let git = project::resolve(&p.root).git.is_some();
            self.projects.insert(
                p.root.clone(),
                Project {
                    root: p.root.clone(),
                    name: p.name.clone().unwrap_or_else(|| folder_name(&p.root)),
                    renamed: p.name.is_some(),
                    color: p.color,
                    git,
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
                    projects_panel: None,
                },
            );
            self.next_window = self.next_window.max(w.id.0 + 1);
        }
        let first_window = self.windows.keys().next().copied();
        for session in &snapshot.sessions {
            let window = if self.windows.contains_key(&session.window) { session.window } else { first_window.unwrap_or(WindowId(1)) };
            let cwd = if session.cwd.is_dir() { session.cwd.clone() } else { home_dir() };
            let home = session.home.clone().filter(|h| self.projects.contains_key(h));
            let shown = session.shown.then_some(window);
            // Still running on the daemon? Then this is the same session, and
            // its screen is not restored from a file — it never went away. If
            // the daemon has forgotten it, a fresh one takes its place and
            // keeps the name and the project the person gave it.
            let live = self
                .adoptable
                .iter()
                .position(|info| info.id.0 == session.tab.0)
                .map(|index| self.adoptable.remove(index));
            let adopted = live.is_some();
            if let Some((id, mut tab)) = self.spawn_tab(live, shown, cwd, home, cx) {
                tab.title = session.title.clone();
                if let Some(name) = &session.default_name {
                    tab.default_name = name.clone();
                }
                tab.prompt_name = session.prompt_name.clone();
                tab.user_name = session.user_name.clone();
                self.tabs.insert(id, tab);
                // The dock's saved layout claims a tab by id; a session that
                // had to be started again has a new id and nothing claims it.
                if session.shown
                    && let Some(record) = self.windows.get_mut(&window)
                    && (!adopted || !dock_mentions(record.dock_state.as_ref(), id))
                {
                    record.pending.push((id, None));
                }
            }
        }
        // Sessions the daemon has that this window's state file never knew
        // about: started by another window, or by the command line. They are
        // real work and they belong in the list.
        let orphans: Vec<SessionInfo> = std::mem::take(&mut self.adoptable);
        let window = first_window.unwrap_or(WindowId(1));
        for info in orphans {
            let cwd = std::path::PathBuf::from(&info.cwd);
            let cwd = if cwd.is_dir() { cwd } else { home_dir() };
            if let Some((id, tab)) = self.spawn_tab(Some(info), None, cwd, None, cx) {
                self.tabs.insert(id, tab);
                let _ = window;
            }
        }
        // A window that shows nothing is not worth opening (W13) — except
        // the last one: closed tabs are sessions waiting in its list (D23).
        let empty: Vec<WindowId> = self
            .windows
            .keys()
            .filter(|id| !self.tabs.values().any(|t| t.window == Some(**id)))
            .copied()
            .collect();
        for id in empty {
            if self.windows.len() > 1 {
                self.windows.remove(&id);
            }
        }
        if self.windows.is_empty() {
            self.new_window_record([120.0, 80.0, 1280.0, 800.0]);
        }
        if self.tabs.is_empty() {
            let window = *self.windows.keys().next().expect("made above");
            self.new_terminal(window, home_dir(), None, None, None, cx);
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
            WindowRecord {
                bounds,
                handle: None,
                view: None,
                dock: None,
                dock_state: None,
                pending: Vec::new(),
                active_tab: None,
                docks_closed: false,
                origin: None,
                projects_panel: None,
            },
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
            // compositor's window list — and that title carries the window's
            // number, which is how the list's "window 2" is found on screen.
            let mut titlebar = TitleBar::title_bar_options();
            titlebar.title = Some(window_title(id).into());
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
        if self.windows.is_empty() {
            // The last window: without a daemon the sessions go with the
            // process (D15), so this is the exit.
            self.quit(cx);
            return;
        }
        // Another window remains: the sessions shown here are closed tabs
        // now, not dead sessions (D23).
        for tab in self.tabs.values_mut().filter(|t| t.window == Some(id)) {
            tab.window = None;
        }
        self.list_changed(cx);
        self.save(cx);
    }

    /// W13: a window without tabs goes — unless it is the last one: closed
    /// tabs are sessions waiting in its list, and the list needs a window.
    /// The record goes now; the platform window follows once the current
    /// update is over.
    fn close_window_if_empty(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let has_tabs = self.tabs.values().any(|t| t.window == Some(id));
        if has_tabs || self.windows.len() <= 1 {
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

    pub fn window_bounds_changed(&mut self, id: WindowId, bounds: [f32; 4], cx: &mut App) {
        if let Some(record) = self.windows.get_mut(&id)
            && record.bounds != bounds
        {
            record.bounds = bounds;
            self.save(cx);
        }
    }

    /// Every window but this one, for "move to window" menus.
    pub fn other_windows(&self, here: WindowId) -> Vec<WindowId> {
        self.windows.keys().filter(|id| **id != here).copied().collect()
    }

    pub fn reveal_plugin_session(&mut self, info: SessionInfo, window: WindowId, cx: &mut Context<Self>) {
        let id = TabId(info.id.0);
        if !self.tabs.contains_key(&id) {
            let cwd = info.cwd.clone().into();
            if let Some((id, tab)) = self.spawn_tab(Some(info), None, cwd, None, cx) {
                self.tabs.insert(id, tab);
                self.list_changed(cx);
            }
        }
        self.bring(id, window, cx);
    }

    pub fn open_lab_window(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let id = self.new_window_record([500., 80., 1180., 820.]);
        self.new_terminal(id, root, None, None, None, cx);
        self.open_window(id, cx);
    }

    // ------------------------------------------------------------------ tabs

    /// `adopt` is a session the daemon already has; `None` starts one. The
    /// tab's id is the daemon's session id, because with a daemon it is the
    /// daemon that names sessions.
    fn spawn_tab(
        &mut self,
        adopt: Option<SessionInfo>,
        window: Option<WindowId>,
        cwd: PathBuf,
        home: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Option<(TabId, Tab)> {
        // A session the daemon already had is taken over, not started: that
        // is what a daemon is for, and it is the only reason a window can be
        // closed and reopened without losing an hour of an agent's work.
        let session = match adopt {
            Some(info) => Arc::new(RemoteSession::adopt(self.client.clone(), info)),
            None => {
                let mut launch = Launch::shell(cwd.clone());
                launch.program = self.config.terminal.shell.clone();
                launch.scrollback = self.config.terminal.scrollback;
                launch.colors = Some(self.terminal_colors(cx));
                // The shim, the hook socket and the environment are the
                // daemon's: they are properties of the machine running the
                // shell, and a window cannot reach into a PATH on a server.
                match RemoteSession::spawn(self.client.clone(), launch, None) {
                    Ok(session) => Arc::new(session),
                    Err(error) => {
                        self.problems.push(format!("terminal did not start: {error}"));
                        return None;
                    }
                }
            }
        };
        let id = TabId(session.id.0);
        session.attach(session.size().0, session.size().1, None);
        let view = cx.new({
            let session = session.clone();
            let size = self.config.terminal.font_size;
            let workspace = cx.weak_entity();
            move |cx| {
                let mut view = TerminalView::new(session, size, cx);
                // Typing into a terminal is looking at it: a finished turn
                // is acknowledged by the first key.
                view.on_input = Some(Arc::new(move |cx| {
                    let _ = workspace.update(cx, |ws, cx| ws.mark_seen(id, cx));
                }));
                view
            }
        });
        let panel = cx.new({
            let (view, workspace) = (view.clone(), cx.entity());
            let placed = window.unwrap_or(WindowId(1));
            move |_| TerminalPanel::new(id, placed, view, workspace)
        });
        let live = project::resolve(&cwd);
        // A home is inherited or chosen, never derived: an unregistered
        // folder gives a free session (D22).
        let home = home.filter(|root| self.projects.contains_key(root));
        let live_project = self.project_of(&cwd, &live.root);
        let default_name = if cwd == home_dir() { "~".to_string() } else { folder_name(&cwd) };
        let mut tab = Tab {
            session,
            view,
            panel,
            window,
            home,
            default_name,
            prompt_name: None,
            user_name: None,
            agent: None,
            agent_state: None,
            seen: true,
            away: false,
            cwd,
            live_root: live.root.clone(),
            live_project,
            worktree: live.git.as_ref().map(|g| g.worktree_root.clone()).unwrap_or(live.root.clone()),
            branch: live.git.as_ref().and_then(|g| g.branch.clone()),
            linked_worktree: live.git.as_ref().is_some_and(|g| g.linked_worktree),
            title: String::new(),
            last_active: None,
            away_since: None,
            away_generation: 0,
            cwd_generation: 0,
            pending_cwd: None,
            proc_cwd: None,
            integrated: false,
            prompt_named_run: false,
            dirty_screen: false,
            has_screen_file: false,
            exited: None,
        };
        // A restored session whose folder is in another registered project:
        // the mark comes after the usual delay, as it would have live.
        if tab.live_project.is_some() && tab.live_project != tab.home {
            tab.away_since = Some(Instant::now());
            tab.away_generation = 1;
            let delay = self.elsewhere_delay();
            Self::spawn_away_check(id, 1, delay, cx);
        }
        Some((id, tab))
    }

    /// A new terminal in a window: into the dock now if the window is open,
    /// as soon as it is otherwise.
    pub fn new_terminal(
        &mut self,
        window: WindowId,
        cwd: PathBuf,
        restore: Option<Vec<u8>>,
        split: Option<SplitFrom>,
        home: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let _ = restore;
        let (id, tab) = self.spawn_tab(None, Some(window), cwd, home, cx)?;
        self.tabs.insert(id, tab);
        self.windows.get_mut(&window)?.pending.push((id, split));
        self.flush_pending(window, cx);
        self.request_git();
        self.list_changed(cx);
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
    /// and the panel's `closing` flag says what that means: the session ends
    /// (`kill`), or it runs on as a closed tab. A tab in no dock is dealt
    /// with at once.
    pub fn remove_from_dock(&mut self, tab: TabId, kill: bool, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get(&tab) else { return };
        let panel = record.panel.clone();
        let dock = record.window.and_then(|w| self.windows.get(&w)).and_then(|w| Some((w.handle?, w.dock.clone()?)));
        let Some((handle, dock)) = dock else {
            if kill {
                self.close_tab(tab, cx);
            }
            return;
        };
        panel.update(cx, |p, _| p.closing = kill);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, win, cx| {
                dock.update(cx, |dock, cx| dock.remove_panel(panel, win, cx));
            });
        });
    }

    /// "Close session": the tab leaves its dock and the session ends.
    pub fn close_session(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.remove_from_dock(tab, true, cx);
    }

    /// "Close tab": the tab leaves its dock; the session runs on, listed.
    pub fn hide_session(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.remove_from_dock(tab, false, cx);
    }

    /// The tab is gone from its dock (or never was) and the session ends.
    pub fn close_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(window) = self.tabs.get(&tab).map(|t| t.window) else { return };
        self.drop_tab(tab);
        if let Some(record) = window.and_then(|w| self.windows.get_mut(&w))
            && record.active_tab == Some(tab)
        {
            record.active_tab = None;
        }
        if let Some(window) = window {
            self.close_window_if_empty(window, cx);
            self.refocus_if_empty(window, cx);
        }
        self.list_changed(cx);
        self.save(cx);
    }

    /// A window that shows no tab has nothing focused, and GPUI then
    /// delivers keys to the root node alone — below which every handler of
    /// ours sits. Found when `ctrl-shift-b` went dead after the last
    /// "Close tab". The window view knows where focus should go.
    fn refocus_if_empty(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get(&window) else { return };
        if self.tabs.values().any(|t| t.window == Some(window)) {
            return;
        }
        let (Some(handle), Some(view)) = (record.handle, record.view.clone()) else { return };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, win, cx| view.update(cx, |view, cx| view.focus_after_close(win, cx)));
        });
    }

    /// The tab is gone from its dock and the session stays: a closed tab.
    pub fn tab_hidden(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(window) = self.tabs.get_mut(&tab).and_then(|t| t.window.take()) else { return };
        if self.trace {
            eprintln!("tab {} closed; the session runs on", tab.0);
        }
        if let Some(record) = self.windows.get_mut(&window)
            && record.active_tab == Some(tab)
        {
            record.active_tab = None;
        }
        self.close_window_if_empty(window, cx);
        self.refocus_if_empty(window, cx);
        self.list_changed(cx);
        self.save(cx);
    }

    /// A closed tab back on screen, in this window.
    pub fn show_session(&mut self, tab: TabId, window: WindowId, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get_mut(&tab) else { return };
        if record.window.is_some() || !self.windows.contains_key(&window) {
            return;
        }
        record.window = Some(window);
        let panel = record.panel.clone();
        panel.update(cx, |p, _| {
            p.window = window;
            p.closing = false;
        });
        if self.trace {
            eprintln!("tab {} opens in window {}", tab.0, window.0);
        }
        if let Some(dst) = self.windows.get_mut(&window) {
            dst.pending.push((tab, None));
        }
        self.flush_pending(window, cx);
        self.list_changed(cx);
        self.save(cx);
    }

    /// Every session filed under a project, ended.
    pub fn close_project_sessions(&mut self, root: &Path, cx: &mut Context<Self>) {
        let tabs: Vec<TabId> = self.tabs.iter().filter(|(_, t)| t.home.as_deref() == Some(root)).map(|(id, _)| *id).collect();
        for tab in tabs {
            self.close_session(tab, cx);
        }
    }

    /// The dock made a tab the visible one of its group.
    pub fn tab_activated(&mut self, window: WindowId, tab: TabId, cx: &mut Context<Self>) {
        if let Some(record) = self.windows.get_mut(&window) {
            record.active_tab = Some(tab);
        }
        if let Some(record) = self.tabs.get_mut(&tab) {
            record.last_active = Some(Instant::now());
            record.seen = true;
        }
        self.focus_tab(tab, cx);
        self.list_changed(cx);
    }

    /// The person looked at the session: a finished turn is no longer news.
    pub fn mark_seen(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if let Some(record) = self.tabs.get_mut(&tab)
            && !record.seen
        {
            record.seen = true;
            self.list_changed(cx);
        }
    }

    pub fn focus_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if let Some(record) = self.tabs.get(&tab) {
            record.view.update(cx, |view, cx| {
                view.wants_focus = true;
                cx.notify();
            });
        }
    }

    /// Bring a tab up wherever it is: its tab group selects it, its window
    /// comes forward. A closed tab opens in `here` first. Selection goes
    /// through the dock so both stay in step.
    pub fn activate(&mut self, tab: TabId, here: WindowId, cx: &mut Context<Self>) {
        if self.tabs.get(&tab).is_some_and(|t| t.window.is_none()) {
            self.show_session(tab, here, cx);
        }
        let Some(record) = self.tabs.get(&tab) else { return };
        let Some(window) = record.window else { return };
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

    /// "Bring here": the tab comes to this window and is shown.
    pub fn bring(&mut self, tab: TabId, here: WindowId, cx: &mut Context<Self>) {
        self.move_tab(tab, here, cx);
        self.activate(tab, here, cx);
    }

    pub fn split(&mut self, window: WindowId, placement: gpui_component::Placement, cx: &mut Context<Self>) {
        let Some(record) = self.windows.get(&window) else { return };
        let Some(active) = record.active_tab else { return };
        let (cwd, home) = self.tabs.get(&active).map(|t| (t.cwd.clone(), t.home.clone())).unwrap_or_else(|| (home_dir(), None));
        self.new_terminal(window, cwd, None, Some(SplitFrom { tab: active, placement }), home, cx);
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
        // A shown tab leaves a window: not the last tab of the last window,
        // which would only swap one window for another.
        if let Some(source) = source
            && self.windows.len() == 1
            && self.tabs.values().filter(|t| t.window == Some(source)).count() < 2
        {
            return;
        }
        let [x, y, w, h] = source.and_then(|s| self.windows.get(&s)).map(|r| r.bounds).unwrap_or([120.0, 80.0, 1280.0, 800.0]);
        let bounds = match at {
            Some((px, py)) => [px - 60.0, py - 20.0, (w * 0.8).max(600.0), (h * 0.8).max(400.0)],
            None => [x + 60.0, y + 60.0, (w * 0.8).max(600.0), (h * 0.8).max(400.0)],
        };
        let target = self.new_window_record(bounds);
        if let Some(record) = self.windows.get_mut(&target) {
            record.docks_closed = true;
            record.origin = source;
        }
        match source {
            Some(_) => self.move_tab(tab, target, cx),
            None => self.show_session(tab, target, cx),
        }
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
        let tabs: Vec<TabId> = self.tabs.iter().filter(|(_, t)| t.window == Some(window)).map(|(id, _)| *id).collect();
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

    /// A list row dragged out of a window and released: over another of our
    /// windows the session goes there, over nothing it gets a window of its
    /// own. The same rule as for a tab, from the other place a session is
    /// drawn.
    pub fn drop_session_outside(&mut self, from: WindowId, tab: TabId, global: (f32, f32), cx: &mut Context<Self>) {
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
            Some(target) => self.bring(tab, target, cx),
            None => self.detach_at(tab, Some(global), cx),
        }
    }

    /// Move a tab to another window: out of one dock, into the next.
    pub fn move_tab(&mut self, tab: TabId, target: WindowId, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get_mut(&tab) else { return };
        if record.window.is_none() {
            self.show_session(tab, target, cx);
            return;
        }
        let source = record.window.expect("checked above");
        if source == target || !self.windows.contains_key(&target) {
            return;
        }
        record.window = Some(target);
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
        self.list_changed(cx);
        self.save(cx);
    }

    // ----------------------------------------------------------------- names

    /// A name the person typed; an empty one hands the session back to the
    /// ladder below (prompt, then folder).
    pub fn rename(&mut self, tab: TabId, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        let Some(record) = self.tabs.get_mut(&tab) else { return };
        let next = (!name.is_empty()).then(|| name.to_string());
        if record.user_name == next {
            return;
        }
        record.user_name = next;
        self.list_changed(cx);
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

    /// The registered project a folder lies in: the repository it resolves
    /// to if that is registered, else the longest registered folder above
    /// it. Nothing is ever registered here.
    fn project_of(&self, cwd: &Path, live_root: &Path) -> Option<PathBuf> {
        if self.projects.contains_key(live_root) {
            return Some(live_root.to_path_buf());
        }
        self.projects
            .keys()
            .filter(|root| cwd.starts_with(root))
            .max_by_key(|root| root.as_os_str().len())
            .cloned()
    }

    /// What "New project…" would make of a typed path (П14).
    pub fn check_project_path(&self, typed: &str) -> PathCheck {
        let typed = typed.trim();
        if typed.is_empty() {
            return PathCheck::NoSuchFolder;
        }
        let expanded = match typed.strip_prefix('~') {
            Some(rest) => home_dir().join(rest.trim_start_matches('/')),
            None => PathBuf::from(typed),
        };
        let Ok(path) = std::fs::canonicalize(&expanded) else { return PathCheck::NoSuchFolder };
        if !path.is_dir() {
            return PathCheck::NoSuchFolder;
        }
        let resolved = project::resolve(&path);
        let root = if resolved.git.is_some() { resolved.root.clone() } else { path.clone() };
        if self.projects.contains_key(&root) {
            // The repository is registered: typed at its root it is that
            // project, typed anywhere below it is inside that project.
            return if root == path { PathCheck::Exists(root) } else { PathCheck::Inside(root) };
        }
        if let Some(inside) = self.project_of(&path, &root) {
            return PathCheck::Inside(inside);
        }
        match resolved.git {
            Some(git) => PathCheck::Git { root, branch: git.branch, typed: path },
            None => PathCheck::Folder(path),
        }
    }

    /// "New project…": a bookmark the person made. Returns the root it got,
    /// or `None` when the check refused it.
    pub fn create_project(&mut self, typed: &str, cx: &mut Context<Self>) -> Option<PathBuf> {
        let (root, git) = match self.check_project_path(typed) {
            PathCheck::Git { root, .. } => (root, true),
            PathCheck::Folder(root) => (root, false),
            _ => return None,
        };
        // The first colour nobody uses, so removing and adding projects
        // does not shift every other project's colour.
        let used: Vec<u8> = self.projects.values().map(|p| p.color).collect();
        let color = (0..PALETTE_SIZE).find(|c| !used.contains(c)).unwrap_or(self.projects.len() as u8 % PALETTE_SIZE);
        self.projects.insert(root.clone(), Project { root: root.clone(), name: folder_name(&root), renamed: false, color, git });
        self.refresh_live_projects(cx);
        self.list_changed(cx);
        self.save(cx);
        Some(root)
    }

    /// "Remove project": the bookmark goes, its sessions stay open and
    /// become free (П6).
    pub fn remove_project(&mut self, root: &Path, cx: &mut Context<Self>) {
        if self.projects.remove(root).is_none() {
            return;
        }
        for tab in self.tabs.values_mut() {
            if tab.home.as_deref() == Some(root) {
                tab.home = None;
            }
        }
        self.refresh_live_projects(cx);
        self.list_changed(cx);
        self.save(cx);
    }

    /// A typed name; an empty one goes back to the folder's.
    pub fn rename_project(&mut self, root: &Path, name: &str, cx: &mut Context<Self>) {
        let Some(project) = self.projects.get_mut(root) else { return };
        let name = name.trim();
        if name.is_empty() {
            project.name = folder_name(root);
            project.renamed = false;
        } else {
            project.name = name.to_string();
            project.renamed = true;
        }
        self.list_changed(cx);
        self.save(cx);
    }

    /// Projects came or went: which registered project each session's folder
    /// lies in may have changed, and with it the mark.
    fn refresh_live_projects(&mut self, cx: &mut Context<Self>) {
        let delay = self.elsewhere_delay();
        let ids: Vec<TabId> = self.tabs.keys().copied().collect();
        for id in ids {
            let (cwd, live_root) = {
                let tab = &self.tabs[&id];
                (tab.cwd.clone(), tab.live_root.clone())
            };
            let next = self.project_of(&cwd, &live_root);
            let tab = self.tabs.get_mut(&id).expect("listed above");
            if tab.live_project == next {
                continue;
            }
            tab.live_project = next;
            tab.away = false;
            tab.away_since = None;
            tab.away_generation += 1;
            if tab.live_project.is_some() && tab.live_project != tab.home {
                tab.away_since = Some(Instant::now());
                Self::spawn_away_check(id, tab.away_generation, delay, cx);
            }
        }
    }

    /// A project's colour from the theme's chart palette, so it changes with
    /// the theme instead of clashing with it.
    pub fn palette(&self, color: u8, cx: &App) -> Hsla {
        let t = cx.theme();
        let palette = [t.chart_1, t.chart_2, t.chart_3, t.chart_4, t.chart_5, t.cyan, t.magenta, t.yellow];
        palette[color as usize % palette.len()]
    }

    /// File the session under a project, or under none. The ways in — the
    /// menu, a drop on a group, the picker, an agent starting inside a
    /// registered project — all land here; `cd` never does, and nothing
    /// here registers a project.
    pub fn move_home(&mut self, tab: TabId, root: Option<PathBuf>, cx: &mut Context<Self>) {
        let root = root.filter(|r| self.projects.contains_key(r));
        let Some(record) = self.tabs.get(&tab) else { return };
        if record.home == root {
            return;
        }
        let delay = self.elsewhere_delay();
        let record = self.tabs.get_mut(&tab).expect("checked above");
        record.home = root;
        record.away = false;
        record.away_since = None;
        record.away_generation += 1;
        if record.live_project.is_some() && record.live_project != record.home {
            record.away_since = Some(Instant::now());
            Self::spawn_away_check(tab, record.away_generation, delay, cx);
        }
        if self.trace {
            eprintln!("tab {} is now filed under {:?}", tab.0, self.tabs[&tab].home);
        }
        self.list_changed(cx);
        self.save(cx);
    }

    /// The mark's click: "Move to ‹the registered project the folder is in›".
    pub fn move_home_to_cwd(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(target) = self.tabs.get(&tab).and_then(|t| t.live_project.clone()) else { return };
        self.move_home(tab, Some(target), cx);
    }

    /// An agent started in this session. If the folder is inside a
    /// registered project other than the session's home, that is where the
    /// person will look for it. Never into an unregistered folder.
    fn agent_started(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if !self.config.projects.move_on_agent_start {
            return;
        }
        let Some(record) = self.tabs.get(&tab) else { return };
        if let Some(target) = record.live_project.clone()
            && record.home.as_ref() != Some(&target)
        {
            self.move_home(tab, Some(target), cx);
        }
    }

    fn elsewhere_delay(&self) -> Duration {
        Duration::from_secs_f64(self.config.projects.elsewhere_after_seconds.max(0.0))
    }

    fn spawn_away_check(tab: TabId, generation: u64, delay: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |ws, cx| ws.mark_away(tab, generation, cx));
        })
        .detach();
    }

    /// The delay ran out and the folder is still in another project.
    fn mark_away(&mut self, tab: TabId, generation: u64, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get_mut(&tab) else { return };
        let elsewhere = record.live_project.is_some() && record.live_project != record.home;
        if record.away_generation != generation || record.away || record.away_since.is_none() || !elsewhere {
            return;
        }
        record.away = true;
        self.list_changed(cx);
    }

    // ------------------------------------------------------------------- cwd

    /// The shell said where it is (OSC 7). Believed once it has held still.
    fn cwd_reported(&mut self, tab: TabId, cwd: PathBuf, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get_mut(&tab) else { return };
        record.integrated = true;
        if record.cwd == cwd && record.pending_cwd.is_none() {
            return;
        }
        record.cwd_generation += 1;
        let generation = record.cwd_generation;
        record.pending_cwd = Some(cwd);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CWD_SETTLE).await;
            let _ = this.update(cx, |ws, cx| ws.settle_cwd(tab, generation, cx));
        })
        .detach();
    }

    fn settle_cwd(&mut self, tab: TabId, generation: u64, cx: &mut Context<Self>) {
        let Some(record) = self.tabs.get_mut(&tab) else { return };
        if record.cwd_generation != generation {
            return;
        }
        if let Some(cwd) = record.pending_cwd.take() {
            self.apply_cwd(tab, cwd, cx);
        }
    }

    /// The folder changed for real. The project it resolves to is only
    /// remembered; the home stays (D20).
    fn apply_cwd(&mut self, tab: TabId, cwd: PathBuf, cx: &mut Context<Self>) {
        let delay = self.elsewhere_delay();
        let trace = self.trace;
        if self.tabs.get(&tab).is_none_or(|t| t.cwd == cwd) {
            return;
        }
        let resolved = project::resolve(&cwd);
        let live_project = self.project_of(&cwd, &resolved.root);
        let record = self.tabs.get_mut(&tab).expect("checked above");
        // The second line is the folder for a free session: any change of
        // it is a change of text (П8).
        let line_before = (record.worktree.clone(), record.branch.clone(), record.linked_worktree, record.home.is_none().then(|| record.cwd.clone()));
        record.cwd = cwd;
        record.live_root = resolved.root.clone();
        record.worktree = resolved.git.as_ref().map(|g| g.worktree_root.clone()).unwrap_or(resolved.root);
        record.branch = resolved.git.as_ref().and_then(|g| g.branch.clone());
        record.linked_worktree = resolved.git.as_ref().is_some_and(|g| g.linked_worktree);
        let line_after = (record.worktree.clone(), record.branch.clone(), record.linked_worktree, record.home.is_none().then(|| record.cwd.clone()));
        let mut list = line_after != line_before;
        let target_before = record.live_project.take();
        record.live_project = live_project;
        let elsewhere = record.live_project.is_some() && record.live_project != record.home;
        if !elsewhere {
            record.away_since = None;
            if record.away {
                record.away = false;
                list = true;
            }
        } else if record.away_since.is_none() || record.live_project != target_before {
            record.away_since = Some(Instant::now());
            record.away_generation += 1;
            if record.away {
                record.away = false;
                list = true;
            }
            Self::spawn_away_check(tab, record.away_generation, delay, cx);
        }
        if trace && elsewhere {
            eprintln!("tab {}: folder in {:?} while filed under {:?}", tab.0, record.live_project, record.home);
        }
        self.request_git();
        if list {
            self.list_changed(cx);
        } else {
            cx.notify();
        }
        self.save(cx);
    }

    // ------------------------------------------------------------------ theme

    fn terminal_colors(&self, cx: &App) -> (u32, u32) {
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
        let mut started: Vec<TabId> = Vec::new();
        let mut list = false;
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
                        // The title is not the name (D21): written down for
                        // the tooltip, and nothing redraws for it.
                        Event::Title(title) => {
                            if let Some(record) = self.tabs.get_mut(&tab) {
                                record.title = title;
                            }
                        }
                        Event::Pwd(Some(cwd)) => self.cwd_reported(tab, cwd, cx),
                        Event::Pwd(None) => {}
                        Event::Bell => {
                            if self.trace {
                                eprintln!("tab {}: {event:?}", tab.0);
                            }
                        }
                        Event::Exited(code) => {
                            if let Some(record) = self.tabs.get_mut(&tab) {
                                record.exited = Some(code);
                            }
                            self.close_session(tab, cx);
                        }
                    }
                }
                // The screen the daemon patched. Applied to the copy the view
                // draws; a copy that fell out of step is repaired by attaching
                // again, never by guessing.
                Notice::Screen(delta) => {
                    let tab = TabId(delta.session.0);
                    if let Some(record) = self.tabs.get_mut(&tab) {
                        if !record.session.apply_screen(&delta) {
                            let (cols, rows) = record.session.size();
                            record.session.attach(cols, rows, None);
                        }
                        record.dirty_screen = true;
                        if !output.contains(&tab) {
                            output.push(tab);
                        }
                    }
                }
                // The daemon's own view of a session. Only the parts the
                // workspace does not already track are taken: the folder and
                // the title come as events, and taking them twice would
                // undo `cd` handling.
                Notice::Info(info) => {
                    let tab = TabId(info.id.0);
                    if let Some(record) = self.tabs.get(&tab) {
                        let mut kept = record.session.info();
                        kept.foreground = info.foreground.clone();
                        kept.alive = info.alive;
                        kept.bytes = info.bytes;
                        kept.scrollback = info.scrollback;
                        record.session.apply_info(kept);
                    } else {
                        // A session started by another window of this daemon.
                        list = true;
                    }
                }
                Notice::Agent(session, event, payload) => {
                    let tab = TabId(session);
                    let names_from_prompt = self.config.projects.names_from_prompt;
                    if let Some(record) = self.tabs.get_mut(&tab) {
                        match event.as_str() {
                            "SessionStart" => {
                                record.prompt_named_run = false;
                                started.push(tab);
                            }
                            // The first prompt of a run names the session;
                            // the second does not rename it (D21).
                            "UserPromptSubmit" if !record.prompt_named_run => {
                                record.prompt_named_run = true;
                                let name = payload.get("prompt").and_then(serde_json::Value::as_str).and_then(names::from_prompt);
                                if names_from_prompt
                                    && let Some(name) = name
                                    && record.prompt_name.as_deref() != Some(name.as_str())
                                {
                                    record.prompt_name = Some(name);
                                    list = true;
                                }
                            }
                            _ => {}
                        }
                        let previous = record.agent_state.take();
                        let next = agent::reduce(previous.clone(), &event, &payload);
                        if self.trace {
                            eprintln!("tab {}: hook {event} → {next:?}", tab.0);
                        }
                        if next == Some(AgentState::Done) && previous != Some(AgentState::Done) {
                            record.seen = false;
                        }
                        if next != previous {
                            list = true;
                        }
                        record.agent_state = next;
                    }
                }
                Notice::Git(root, status) => {
                    if self.trace {
                        eprintln!("git {}: {} entries in {:.1} ms", root.display(), status.entries.len(), status.took_ms);
                    }
                    // Every third second the same answer comes back; only a
                    // different one is worth a redraw.
                    let changed = self.git.get(&root).is_none_or(|old| old.branch != status.branch || old.entries != status.entries);
                    self.git.insert(root, status);
                    if changed {
                        cx.notify();
                    }
                }
            }
        }
        for tab in output {
            if let Some(record) = self.tabs.get(&tab) {
                record.view.update(cx, |view, cx| view.refresh(cx));
            }
        }
        for tab in started {
            self.agent_started(tab, cx);
        }
        if list {
            self.list_changed(cx);
        }
    }

    /// For sessions whose shell has no integration: the kernel knows the cwd
    /// and the name of the foreground program.
    fn poll_foreground(&mut self, cx: &mut Context<Self>) {
        let configured_shell = self
            .config
            .terminal
            .shell
            .as_deref()
            .and_then(|s| Path::new(s).file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let mut cwd_updates = Vec::new();
        let mut started = Vec::new();
        let mut list = false;
        for (id, tab) in &mut self.tabs {
            let Some(foreground) = tab.session.foreground() else { continue };
            let agent = AGENTS.iter().find(|a| foreground.comm == **a).map(|a| a.to_string());
            if tab.agent != agent {
                if agent.is_some() && tab.agent.is_none() {
                    started.push(*id);
                }
                tab.agent = agent;
                list = true;
            }
            // Two readings that agree, from a shell at its prompt: one
            // reading can catch a script half-way through its `cd`s.
            let is_shell = SHELLS.contains(&foreground.comm.as_str()) || configured_shell.as_deref() == Some(foreground.comm.as_str());
            if !tab.integrated
                && tab.session.meta().pwd.is_none()
                && is_shell
                && let Some(cwd) = tab.session.foreground_cwd()
            {
                if tab.proc_cwd.as_ref() == Some(&cwd) {
                    if cwd != tab.cwd {
                        cwd_updates.push((*id, cwd));
                    }
                } else {
                    tab.proc_cwd = Some(cwd);
                }
            }
        }
        for (id, cwd) in cwd_updates {
            self.apply_cwd(id, cwd, cx);
        }
        for id in started {
            self.agent_started(id, cx);
        }
        if list {
            self.list_changed(cx);
        }
    }

    /// Screens to disk — not any more.
    ///
    /// In `research/assembly` the window encoded every changed screen into a
    /// `GHOSTSNP` file so a `kill -9` could bring them back. With a daemon the
    /// screens are not the window's: closing it loses nothing, and writing a
    /// copy from here would be a second, staler answer to a question the
    /// daemon already holds. Making the daemon write them, so its own restart
    /// is survivable, is not done and is listed as open in `README.md`.
    fn save_screens(&mut self, cx: &mut App) {
        let started = Instant::now();
        let written = 0usize;
        for tab in self.tabs.values_mut() {
            tab.dirty_screen = false;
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
                    window: t.window.unwrap_or_else(|| self.windows.keys().next().copied().unwrap_or(WindowId(1))),
                    shown: t.window.is_some(),
                    cwd: t.cwd.clone(),
                    home: t.home.clone(),
                    title: t.title.clone(),
                    default_name: Some(t.default_name.clone()),
                    prompt_name: t.prompt_name.clone(),
                    user_name: t.user_name.clone(),
                    screen: t.has_screen_file.then(|| format!("{}.snap", id.0)),
                })
                .collect(),
            projects: self
                .projects
                .values()
                .map(|p| ProjectState { root: p.root.clone(), name: p.renamed.then(|| p.name.clone()), pinned: false, color: p.color, last_agent: None })
                .collect(),
            next_tab: self.next_tab,
            next_window: self.next_window,
        }
    }

    /// Queue a snapshot. Deferred out of whatever update is running, and
    /// coalesced: the snapshot dumps every window's dock, a dock reads every
    /// panel, and the panel whose handler asked for the save is leased
    /// right then — a synchronous save panics there. Found twice by panics
    /// (rename, then a terminal from the list); fixed once, here.
    pub fn save(&self, cx: &mut App) {
        if self.save_pending.replace(true) {
            return;
        }
        let this = self.this.clone();
        cx.defer(move |cx| {
            let _ = this.update(cx, |ws, cx| {
                ws.save_pending.set(false);
                ws.writer.save(ws.snapshot(cx));
            });
        });
    }
}

impl Drop for Workspace {
    /// The background threads lose their way into the channel here, on this
    /// thread; the sender field below is then the last one and closes the
    /// channel when it drops. See `NoticeTap`.
    fn drop(&mut self) {
        if let Ok(mut guard) = self.tap.0.lock() {
            guard.take();
        }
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

/// How many colours the theme palette offers a project (see `palette`).
const PALETTE_SIZE: u8 = 8;

/// The last component of a path, or the whole path when it has none.
pub fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// A path the way a shell prompt shows it: `~` for the home folder.
pub fn short_path(path: &Path) -> String {
    let home = home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.to_string_lossy()),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// The platform window's title: the application, and the window's number
/// once there can be more than one.
pub fn window_title(id: WindowId) -> String {
    if id.0 > 1 { crate::t!("window-title-numbered", n = id.0) } else { crate::t!("window-title") }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Hand a folder to the desktop's file manager.
pub fn open_folder(root: &Path) {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(opener)
        .arg(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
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
        let ws = cx.new(|cx| Workspace::for_test(config, paths, Vec::new(), cx));
        cx.update(|cx| crate::panels_registry::register(ws.clone(), cx));
        (ws, temp)
    }

    fn tabs_in(ws: &Entity<Workspace>, window: WindowId, cx: &mut TestAppContext) -> usize {
        ws.read_with(cx, |ws, _| ws.tabs.values().filter(|t| t.window == Some(window)).count())
    }

    /// Counts `ListChanged` emissions, the way the projects list would see them.
    fn list_counter(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> Arc<std::sync::atomic::AtomicUsize> {
        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = counter.clone();
        cx.update(|cx| {
            cx.subscribe(ws, move |_, _: &ListChanged, _| {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })
            .detach();
        });
        counter
    }

    fn first_tab(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> TabId {
        ws.read_with(cx, |ws, _| *ws.tabs.keys().next().unwrap())
    }

    /// A folder the test can point at; canonical, because the check
    /// canonicalises what it is given and `/tmp` may be a link.
    fn folder(temp: &tempfile::TempDir, name: &str) -> PathBuf {
        let path = temp.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::canonicalize(path).unwrap()
    }

    fn report_pwd(ws: &Entity<Workspace>, tab: TabId, cwd: &Path, cx: &mut TestAppContext) {
        ws.update(cx, |ws, cx| {
            ws.on_notices(vec![Notice::Session(SessionId(tab.0), Event::Pwd(Some(cwd.to_path_buf())))], cx);
        });
        cx.executor().advance_clock(CWD_SETTLE + Duration::from_millis(10));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_terminal_makes_a_tab_and_a_session_but_no_project(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.tabs.len(), 1);
            assert_eq!(ws.windows.len(), 1);
            let tab = ws.tabs.values().next().unwrap();
            assert!(tab.session.is_alive());
            assert!(tab.home.is_none(), "a session opened from nowhere is free");
            assert!(ws.projects.is_empty(), "nothing registered a project");
            assert_eq!(tab.label(), temp.path().file_name().unwrap().to_string_lossy());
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
        let second = ws.update(cx, |ws, cx| ws.new_terminal(window, temp.path().to_path_buf(), None, None, None, cx)).unwrap();
        cx.run_until_parked();
        let session = ws.read_with(cx, |ws, _| ws.tabs[&second].session.clone());

        ws.update(cx, |ws, cx| ws.detach(second, cx));
        cx.run_until_parked();
        let other = ws.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 2, "a second window");
            ws.tabs[&second].window.expect("shown")
        });
        assert_ne!(other, window);
        assert_eq!(tabs_in(&ws, other, cx), 1);

        ws.update(cx, |ws, cx| ws.move_tab(second, window, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 1, "the emptied window closed itself");
            assert_eq!(ws.tabs[&second].window, Some(window));
            assert!(Arc::ptr_eq(&ws.tabs[&second].session, &session), "the session is the same object");
            assert!(session.is_alive());
        });
    }

    #[gpui::test]
    fn a_closed_tab_keeps_its_session_and_comes_back(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let window = ws.read_with(cx, |ws, _| *ws.windows.keys().next().unwrap());
        let second = ws.update(cx, |ws, cx| ws.new_terminal(window, temp.path().to_path_buf(), None, None, None, cx)).unwrap();
        cx.run_until_parked();
        let session = ws.read_with(cx, |ws, _| ws.tabs[&second].session.clone());

        // "Close tab": out of the dock, still alive, still listed.
        ws.update(cx, |ws, cx| ws.hide_session(second, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            let tab = &ws.tabs[&second];
            assert!(tab.window.is_none(), "shown nowhere");
            assert!(session.is_alive(), "and running");
            assert_eq!(ws.windows.len(), 1);
        });
        assert_eq!(tabs_in(&ws, window, cx), 1);

        // Closing the last tab of the last window leaves the window, not
        // the sessions.
        let first = first_tab(&ws, cx);
        ws.update(cx, |ws, cx| ws.hide_session(first, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.windows.len(), 1, "the last window stays for the list");
            assert!(ws.tabs.values().all(|t| t.window.is_none()));
            assert!(ws.tabs.values().all(|t| t.session.is_alive()));
        });

        // A click in the list brings a closed tab back into that window.
        ws.update(cx, |ws, cx| ws.activate(second, window, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| assert_eq!(ws.tabs[&second].window, Some(window)));
        assert_eq!(tabs_in(&ws, window, cx), 1);

        // Only "Close session" ends it.
        ws.update(cx, |ws, cx| ws.close_session(second, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert!(!ws.tabs.contains_key(&second));
            assert!(!session.is_alive());
            assert_eq!(ws.windows.len(), 1, "the window stays even empty");
        });

        // A closed tab survives a restart as a closed tab.
        cx.run_until_parked();
        ws.update(cx, |ws, _| ws.writer.flush());
        let again = {
            let paths = Paths { config_dir: temp.path().join("config"), state_dir: temp.path().join("state") };
            let mut config = config::load(&paths);
            config.terminal.shell = Some("cat".into());
            cx.new(|cx| Workspace::for_test(config, paths, Vec::new(), cx))
        };
        cx.update(|cx| crate::panels_registry::register(again.clone(), cx));
        again.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), false, cx));
        cx.run_until_parked();
        again.read_with(cx, |ws, _| {
            assert_eq!(ws.tabs.len(), 1);
            assert!(ws.tabs[&first].window.is_none(), "still a closed tab");
            assert!(ws.tabs[&first].session.is_alive());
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
        let first = first_tab(&ws, cx);
        let elsewhere = folder(&temp, "elsewhere");
        ws.update(cx, |ws, cx| {
            let root = ws.create_project(elsewhere.to_str().unwrap(), cx).expect("a folder makes a project");
            ws.rename_project(&root, "Typed Project", cx);
            ws.move_home(first, Some(root), cx);
            ws.rename(first, "typed by hand", cx);
        });
        // The save is deferred to the end of the update; flush after it ran.
        cx.run_until_parked();
        ws.update(cx, |ws, _| ws.writer.flush());

        let again = {
            let paths = Paths { config_dir: temp.path().join("config"), state_dir: temp.path().join("state") };
            let mut config = config::load(&paths);
            config.terminal.shell = Some("cat".into());
            cx.new(|cx| Workspace::for_test(config, paths, Vec::new(), cx))
        };
        cx.update(|cx| crate::panels_registry::register(again.clone(), cx));
        again.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), false, cx));
        cx.run_until_parked();
        again.read_with(cx, |ws, cx| {
            assert_eq!(ws.windows.len(), 1);
            assert_eq!(ws.tabs.len(), 2, "both sessions came back");
            let tab = &ws.tabs[&first];
            assert_eq!(tab.label(), "typed by hand", "the typed name survived");
            assert_eq!(tab.home.as_ref(), Some(&elsewhere), "the home project survived");
            let project = ws.projects.get(&elsewhere).expect("the project survived");
            assert_eq!(project.name, "Typed Project");
            assert!(project.renamed);
            assert!(ws.tabs.values().any(|t| t.home.is_none()), "the other session is still free");
            let record = ws.windows.values().next().unwrap();
            let dock = record.dock.clone().expect("the dock was built").read(cx);
            let panels = dock.layout(DockPlacement::Center).map(|t| t.panels().count()).unwrap_or(0);
            assert_eq!(panels, 2, "the dock layout named both terminals");
        });
    }

    #[gpui::test]
    fn a_version_3_file_keeps_only_the_pinned_projects(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        let (kept, dropped) = (folder(&temp, "kept"), folder(&temp, "dropped"));
        let state_dir = temp.path().join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        let old = serde_json::json!({
            "version": 3,
            "windows": [{ "id": 1, "bounds": [0.0, 0.0, 800.0, 600.0] }],
            "sessions": [
                { "tab": 1, "window": 1, "cwd": kept, "home": kept, "default_name": "kept" },
                { "tab": 2, "window": 1, "cwd": dropped, "home": dropped, "default_name": "dropped" }
            ],
            "projects": [
                { "root": kept, "pinned": true, "color": 3 },
                { "root": dropped, "pinned": false, "color": 1 }
            ],
            "next_tab": 3,
            "next_window": 2
        });
        std::fs::write(state_dir.join("state.json"), serde_json::to_vec(&old).unwrap()).unwrap();

        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), false, cx));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.projects.len(), 1, "only the pinned project is a project");
            assert_eq!(ws.projects[&kept].color, 3);
            assert_eq!(ws.tabs[&TabId(1)].home.as_ref(), Some(&kept));
            assert!(ws.tabs[&TabId(2)].home.is_none(), "the session of an automatic project is free now");
        });
    }

    #[gpui::test]
    fn a_title_is_kept_for_the_tooltip_and_redraws_nothing(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let tab = first_tab(&ws, cx);
        let list = list_counter(&ws, cx);
        let before = list.load(std::sync::atomic::Ordering::SeqCst);
        ws.update(cx, |ws, cx| {
            ws.on_notices(vec![Notice::Session(SessionId(tab.0), Event::Title("zsh: make -j".into()))], cx);
        });
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.tabs[&tab].title, "zsh: make -j");
            assert_ne!(ws.tabs[&tab].label(), "zsh: make -j", "the title is not the name");
        });
        assert_eq!(list.load(std::sync::atomic::Ordering::SeqCst), before, "the list did not hear about it");
    }

    #[gpui::test]
    fn a_cd_never_makes_a_project_and_the_mark_needs_a_registered_one(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let tab = first_tab(&ws, cx);
        let elsewhere = folder(&temp, "elsewhere");

        // Two reports in quick succession: only the one that holds still lands.
        let bounce = folder(&temp, "bounce");
        ws.update(cx, |ws, cx| {
            ws.on_notices(vec![Notice::Session(SessionId(tab.0), Event::Pwd(Some(bounce.clone())))], cx);
        });
        cx.executor().advance_clock(Duration::from_millis(100));
        ws.update(cx, |ws, cx| {
            ws.on_notices(vec![Notice::Session(SessionId(tab.0), Event::Pwd(Some(elsewhere.clone())))], cx);
        });
        cx.executor().advance_clock(Duration::from_millis(450));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| assert_ne!(ws.tabs[&tab].cwd, elsewhere, "nothing applied before the settle time"));
        cx.executor().advance_clock(CWD_SETTLE);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(6));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            let t = &ws.tabs[&tab];
            assert_eq!(t.cwd, elsewhere, "the settled report applied");
            assert!(t.home.is_none(), "the session is still free");
            assert!(t.live_project.is_none() && !t.away, "an unregistered folder is not a place");
            assert!(ws.projects.is_empty(), "no project came from a cd");
        });

        // Registering the folder is a person's act; the mark follows after
        // the delay, and its click files the session.
        ws.update(cx, |ws, cx| {
            ws.create_project(elsewhere.to_str().unwrap(), cx).unwrap();
        });
        ws.read_with(cx, |ws, _| assert!(!ws.tabs[&tab].away, "the mark waits for its delay"));
        cx.executor().advance_clock(Duration::from_secs(6));
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            let t = &ws.tabs[&tab];
            assert_eq!(t.live_project.as_ref(), Some(&elsewhere));
            assert!(t.away, "after the delay the session is marked as elsewhere");
        });
        ws.update(cx, |ws, cx| ws.move_home_to_cwd(tab, cx));
        ws.read_with(cx, |ws, _| {
            let t = &ws.tabs[&tab];
            assert_eq!(t.home.as_ref(), Some(&elsewhere));
            assert!(!t.away);
        });

        // Removing the project frees the session and closes nothing.
        ws.update(cx, |ws, cx| ws.remove_project(&elsewhere, cx));
        ws.read_with(cx, |ws, _| {
            assert!(ws.projects.is_empty());
            let t = &ws.tabs[&tab];
            assert!(t.home.is_none());
            assert!(t.session.is_alive());
        });
    }

    #[gpui::test]
    fn an_agent_moves_a_session_only_into_a_registered_project(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let tab = first_tab(&ws, cx);
        let start = |ws: &mut Workspace, cx: &mut Context<Workspace>| {
            ws.on_notices(vec![Notice::Agent(tab.0, "SessionStart".into(), serde_json::json!({}))], cx);
        };
        ws.update(cx, |ws, cx| start(ws, cx));
        ws.read_with(cx, |ws, _| {
            assert!(ws.tabs[&tab].home.is_none(), "an agent in an unregistered folder changes nothing");
            assert!(ws.projects.is_empty());
        });

        let repo = folder(&temp, "repo");
        ws.update(cx, |ws, cx| {
            ws.create_project(repo.to_str().unwrap(), cx).unwrap();
        });
        report_pwd(&ws, tab, &repo.join("src"), cx);
        ws.update(cx, |ws, cx| start(ws, cx));
        ws.read_with(cx, |ws, _| assert_eq!(ws.tabs[&tab].home.as_ref(), Some(&repo), "an agent inside a registered project files the session there"));
    }

    #[gpui::test]
    fn the_first_prompt_names_a_session_and_a_typed_name_wins(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let tab = first_tab(&ws, cx);
        let hook = |event: &str, prompt: &str| Notice::Agent(tab.0, event.to_string(), serde_json::json!({ "prompt": prompt }));
        ws.update(cx, |ws, cx| {
            ws.on_notices(vec![hook("SessionStart", ""), hook("UserPromptSubmit", "fix the flaky test\nplease")], cx);
        });
        ws.read_with(cx, |ws, _| assert_eq!(ws.tabs[&tab].label(), "fix the flaky test please"));
        ws.update(cx, |ws, cx| ws.on_notices(vec![hook("UserPromptSubmit", "now the second thing")], cx));
        ws.read_with(cx, |ws, _| assert_eq!(ws.tabs[&tab].label(), "fix the flaky test please", "the second prompt does not rename"));
        ws.update(cx, |ws, cx| {
            ws.on_notices(vec![hook("SessionStart", ""), hook("UserPromptSubmit", "a new run")], cx);
        });
        ws.read_with(cx, |ws, _| assert_eq!(ws.tabs[&tab].label(), "a new run", "a new run may"));
        ws.update(cx, |ws, cx| ws.rename(tab, "  mine  ", cx));
        ws.update(cx, |ws, cx| {
            ws.on_notices(vec![hook("SessionStart", ""), hook("UserPromptSubmit", "ignored")], cx);
        });
        ws.read_with(cx, |ws, _| assert_eq!(ws.tabs[&tab].label(), "mine", "nothing overwrites a typed name"));
        ws.update(cx, |ws, cx| ws.rename(tab, "", cx));
        ws.read_with(cx, |ws, _| assert_eq!(ws.tabs[&tab].label(), "ignored", "an empty name goes back down the ladder"));
    }

    #[gpui::test]
    fn a_finished_turn_stays_marked_until_it_is_seen(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        ws.update(cx, |ws, cx| ws.bootstrap(temp.path().to_path_buf(), true, cx));
        cx.run_until_parked();
        let tab = first_tab(&ws, cx);
        let hook = |event: &str| Notice::Agent(tab.0, event.to_string(), serde_json::json!({}));
        ws.update(cx, |ws, cx| ws.on_notices(vec![hook("UserPromptSubmit"), hook("Stop")], cx));
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.tabs[&tab].agent_state, Some(AgentState::Done));
            assert!(!ws.tabs[&tab].seen);
        });
        ws.update(cx, |ws, cx| ws.mark_seen(tab, cx));
        ws.read_with(cx, |ws, _| assert!(ws.tabs[&tab].seen));
    }

    #[gpui::test]
    fn the_path_check_knows_repositories_duplicates_and_subfolders(cx: &mut TestAppContext) {
        let (ws, temp) = workspace(cx);
        let repo = folder(&temp, "repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "x"]);
        let plain = folder(&temp, "plain");
        std::fs::create_dir_all(plain.join("deep")).unwrap();

        ws.update(cx, |ws, cx| {
            // A subfolder of a repository names the repository.
            let src = repo.join("src");
            assert!(matches!(ws.check_project_path(src.to_str().unwrap()), PathCheck::Git { ref root, ref typed, .. } if *root == repo && *typed == src));
            assert_eq!(ws.check_project_path("/definitely/not/here"), PathCheck::NoSuchFolder);
            assert_eq!(ws.check_project_path(""), PathCheck::NoSuchFolder);
            assert_eq!(ws.check_project_path(plain.to_str().unwrap()), PathCheck::Folder(plain.clone()));

            assert_eq!(ws.create_project(src.to_str().unwrap(), cx), Some(repo.clone()), "the project is the repository, not the subfolder");
            assert_eq!(ws.check_project_path(repo.to_str().unwrap()), PathCheck::Exists(repo.clone()));
            assert_eq!(ws.check_project_path(src.to_str().unwrap()), PathCheck::Inside(repo.clone()));
            assert_eq!(ws.create_project(src.to_str().unwrap(), cx), None, "no second project for one repository");

            assert_eq!(ws.create_project(plain.to_str().unwrap(), cx), Some(plain.clone()));
            assert_eq!(ws.check_project_path(plain.join("deep").to_str().unwrap()), PathCheck::Inside(plain.clone()));
            assert_eq!(ws.projects.len(), 2);
            let colors: Vec<u8> = ws.projects.values().map(|p| p.color).collect();
            assert_ne!(colors[0], colors[1], "two projects, two colours");
        });
    }
}
