//! `molf --tray`: the icon that says the daemon runs (TR1–TR5), and what
//! goes on in it (TR9–TR11): how many agents work and wait, and a menu of
//! them that opens each one in the window.
//!
//! The daemon starts this process and it leaves the moment the daemon's socket
//! closes, so there is no "stopped" state to draw: no daemon, no icon. It
//! connects as a watcher and never starts a daemon (TR3). What it knows is
//! that daemon's list and accounts, `tray` of its daemon.json, and what the
//! window process hands the daemon for it — the other hosts, the projects
//! (D411). What the platform draws is in `linux.rs`, `macos.rs` and
//! `windows.rs`, from `menu`; everything a person can do from the menu is
//! here.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
// The text beside the icon is macOS's alone, and Windows draws TR4's three
// lines from the counts (D410).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod menu;
#[cfg(windows)]
mod windows;

use std::{
    collections::HashMap,
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Duration, SystemTime},
};

use molf_client::{Client, Event};
use molf_platform::Dirs;
use molf_proto::{
    Accounts, Call, CallResult, ClientHello, DaemonSettingsState, DaemonState, Encoding, InWindow, RefusedReason, Role,
    SessionId, SessionInfo, SettingEdit, TrayFeed, Update,
};
use molf_settings::daemon::{Tray, TrayKey};
use parking_lot::Mutex;

pub use menu::View;

/// What the Windows icon and its menu show: the old three lines (TR4).
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub sessions: usize,
    pub waiting: usize,
    /// Something wants a look (TR5): the same states that draw a strong dot
    /// in the list — an agent waiting, or a finished turn nobody has seen.
    pub attention: bool,
}

#[cfg(any(windows, test))]
impl Summary {
    pub fn of(view: &View) -> Self {
        let counts = menu::Counts::of(view);
        Summary { sessions: view.sessions, waiting: counts.needs_you, attention: counts.attention() }
    }
}

/// What the menu does, shared with the platform's icon.
pub struct Actions {
    client: Arc<Client>,
    dirs: Dirs,
    /// What a click needs of what the tray last heard.
    known: Mutex<Known>,
}

#[derive(Debug, Clone, Default)]
struct Known {
    /// `tray` of daemon.json, and the keys the file sets: "Hide" writes
    /// into whichever spelling the file has (D413).
    tray: Option<(Tray, Vec<String>)>,
    /// The window process, from its feed.
    window: Option<u32>,
}

impl Actions {
    /// Starts `molf`: a window process that is already there gets the request
    /// and opens one more window (A4); none — this one restores the layout.
    pub fn open_window(&self) {
        let started = std::env::current_exe().and_then(|exe| {
            let mut molf = std::process::Command::new(exe);
            molf.args(self.dirs.as_args()).stdin(std::process::Stdio::null());
            // Not the tray's standard handles — the daemon's log — for a
            // window that may outlive the daemon.
            #[cfg(windows)]
            molf.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            molf.spawn()
        });
        match started {
            // Reaped on a thread of its own: the window may outlive the menu
            // click by hours, and must not stay a zombie after it leaves.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(error) => tracing::warn!("window not started: {error}"),
        }
    }

    /// DM4 without a question (TR4): the menu item is the intention. The
    /// icon goes when the socket closes, like after any other end.
    pub fn stop_daemon(&self) {
        self.client.send(Call::Shutdown);
    }

    /// A row of the menu, or the settings: the window shows it (D412). With
    /// no window process the daemon keeps the click and says so, and the
    /// window started here takes it once it has the seat.
    pub fn show(self: &Arc<Self>, what: InWindow) {
        let actions = self.clone();
        self.client.request_with(Call::ShowInWindow { what }, move |result| match result {
            CallResult::Ok => {}
            CallResult::Error(error) if error.reason() == Some(RefusedReason::NoGui) => actions.open_window(),
            other => tracing::warn!("tray: the window was not asked to show it: {other:?}"),
        });
    }

    /// "Hide from menu bar" (D413): `tray.visible` off in daemon.json,
    /// written by the daemon, which then ends this process — the icon goes
    /// with it. The settings window's switch brings it back.
    pub fn hide(&self) {
        let Some((tray, overridden)) = self.known.lock().tray.clone() else {
            tracing::warn!("tray: daemon.json not heard yet; not hidden");
            return;
        };
        let (path, value) = tray.edit(&overridden, TrayKey::Visible, false);
        let edits = vec![SettingEdit { path, value: Some(value) }];
        self.client.request_with(Call::EditDaemonSettings { edits }, |result| {
            if let CallResult::Error(error) = result {
                tracing::warn!("tray: not hidden: {error}");
            }
        });
    }

    /// The window process, as its last feed named it.
    pub fn window(&self) -> Option<u32> {
        self.known.lock().window
    }
}

/// The tray's own list: the answer to `Subscribe`, then every change.
/// Replies and updates come down one channel so that the answer is never
/// taken in over a newer update (D93).
#[allow(
    clippy::large_enum_variant,
    reason = "an `Update` passes through once, by value; boxing it costs an allocation"
)]
enum Message {
    Snapshot(DaemonState),
    Update(Update),
    Settings(DaemonSettingsState),
    Closed,
}

pub fn run(dirs: Dirs) -> i32 {
    let name = format!("molf-tray/{}", env!("CARGO_PKG_VERSION"));
    let (framed, hello) =
        match molf_client::connect(&dirs.socket(), Encoding::MessagePack, ClientHello::new(&name, Role::Watcher)) {
            Ok(connected) => connected,
            // Started by a daemon that has already left: nothing to show.
            Err(error) => {
                tracing::info!("tray: no daemon ({error})");
                return 0;
            }
        };
    let (sender, messages) = channel();
    let events = sender.clone();
    let client = match Client::start(
        framed,
        hello,
        Box::new(move |event| {
            let _ = events.send(match event {
                Event::Update(update) => Message::Update(*update),
                Event::Closed { .. } => Message::Closed,
            });
        }),
    ) {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!("tray: connection failed: {error}");
            return 0;
        }
    };
    // The list and the accounts; what the window adds (D411); `tray` of
    // daemon.json, for the counts and for "Hide" (D413).
    let snapshot = sender.clone();
    client.request_with(Call::Subscribe, move |result| {
        if let CallResult::State(state) = result {
            let _ = snapshot.send(Message::Snapshot(state));
        }
    });
    client.request_with(Call::WatchTrayFeed, |result| {
        if let CallResult::Error(error) = result {
            tracing::warn!("tray: no feed from the window: {error}");
        }
    });
    client.request_with(Call::SubscribeDaemonSettings, move |result| {
        if let CallResult::DaemonSettings(state) = result {
            let _ = sender.send(Message::Settings(state));
        }
    });

    let actions = Arc::new(Actions { client: client.clone(), dirs, known: Mutex::new(Known::default()) });
    run_platform(actions, messages)
}

/// What the tray knows, kept from the daemon's word.
#[derive(Debug, Default)]
struct Watched {
    order: Vec<SessionId>,
    sessions: HashMap<SessionId, SessionInfo>,
    /// Since when each session's agent has been in its state, for those
    /// whose change the tray saw (as the window's list keeps it, D289).
    since: HashMap<SessionId, SystemTime>,
    /// What this daemon's host is called (D218).
    name: String,
    accounts: Option<Accounts>,
    feed: TrayFeed,
    tray: Option<(Tray, Vec<String>)>,
}

impl Watched {
    fn take(&mut self, message: Message, now: SystemTime) {
        match message {
            Message::Snapshot(state) => {
                self.order = state.sessions.iter().map(|s| s.id).collect();
                self.sessions = state.sessions.into_iter().map(|s| (s.id, s)).collect();
                // Found so: nobody saw it begin.
                self.since.clear();
                self.name = state.name;
                self.accounts = state.accounts;
            }
            Message::Update(Update::SessionAdded { session } | Update::SessionChanged { session }) => {
                let before = self.sessions.get(&session.id).map(|s| s.agent.as_ref().map(|a| a.state));
                if before.is_none() {
                    self.order.push(session.id);
                }
                let state = session.agent.as_ref().map(|a| a.state);
                if before != Some(state) {
                    self.since.insert(session.id, now);
                }
                self.sessions.insert(session.id, session);
            }
            Message::Update(Update::SessionRemoved { session }) => {
                self.sessions.remove(&session);
                self.since.remove(&session);
                self.order.retain(|id| *id != session);
            }
            Message::Update(Update::StateChanged(change)) => {
                if let Some(name) = change.name {
                    self.name = name;
                }
                if let Some(accounts) = change.accounts {
                    self.accounts = Some(accounts);
                }
            }
            Message::Update(Update::TrayFeed(feed)) => self.feed = feed,
            Message::Update(Update::DaemonSettings(state)) | Message::Settings(state) => self.take_settings(state),
            Message::Update(_) | Message::Closed => {}
        }
    }

    /// `tray` of daemon.json, typed as the settings crate reads it.
    fn take_settings(&mut self, state: DaemonSettingsState) {
        match serde_json::from_value::<Tray>(state.values["tray"].clone()) {
            Ok(tray) => self.tray = Some((tray, state.overridden)),
            // One build with the daemon (D99): a shape this side cannot read
            // is a defect, said in the log.
            Err(error) => tracing::error!("tray: daemon.json's tray unreadable: {error}"),
        }
    }

    fn known(&self) -> Known {
        Known { tray: self.tray.clone(), window: self.feed.window }
    }

    /// The view of everything: this daemon's agents, each under the project
    /// the window files it in or else its repository's folder; the other
    /// hosts' as the window saw them; every host's limits.
    fn view(&self) -> View {
        let filed: HashMap<SessionId, &str> =
            self.feed.here.iter().map(|filed| (filed.session, filed.project.as_str())).collect();
        let mut agents = Vec::new();
        for (id, info) in self.order.iter().filter_map(|id| Some((*id, self.sessions.get(id)?))) {
            let Some(agent) = &info.agent else { continue };
            let project = filed.get(&id).map(|project| project.to_string()).unwrap_or_else(|| repository(info));
            agents.push(menu::Agent {
                target: InWindow::Session { host: None, session: id },
                host: None,
                project,
                name: info.name.clone(),
                state: agent.state,
                background: agent.background,
                seen: agent.seen,
                since: self.since.get(&id).copied(),
            });
        }
        for host in &self.feed.hosts {
            for far in &host.agents {
                agents.push(menu::Agent {
                    target: InWindow::Session { host: Some(host.key.clone()), session: far.session },
                    host: Some(host.name.clone()),
                    project: far.project.clone(),
                    name: far.name.clone(),
                    state: far.agent.state,
                    background: far.agent.background,
                    seen: far.agent.seen,
                    since: far.since.map(|seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
                });
            }
        }
        let active =
            self.accounts.as_ref().and_then(|accounts| accounts.list.iter().find(|a| a.dir == accounts.active));
        let limits = active
            .map(|account| (self.name.clone(), account))
            .into_iter()
            .chain(self.feed.hosts.iter().filter_map(|host| Some((host.name.clone(), host.account.as_ref()?))))
            .filter_map(|(host, account)| Some(menu::Limits { host, report: account.usage.report.clone()? }))
            .collect();
        View {
            sessions: self.order.len(),
            agents,
            limits,
            counts: self.tray.as_ref().is_none_or(|(tray, _)| tray.counts()),
        }
    }
}

/// The folder of the repository a session is in, which is what the
/// window's list files it under when no project of the person's holds it
/// (S12); empty — "Other" — outside any.
fn repository(info: &SessionInfo) -> String {
    info.repo
        .as_ref()
        .and_then(|repo| repo.root.as_path().file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// The list as the tray sees it, followed until the socket closes; `icon`
/// is shown every change of the view and closed at the end.
fn follow(messages: Receiver<Message>, icon: Box<dyn Icon>, actions: &Actions) {
    let mut watched = Watched::default();
    let mut shown: Option<View> = None;
    for message in messages {
        if let Message::Closed = message {
            break;
        }
        watched.take(message, SystemTime::now());
        *actions.known.lock() = watched.known();
        let view = watched.view();
        if shown.as_ref() != Some(&view) {
            icon.show(Arc::new(view.clone()));
            shown = Some(view);
        }
    }
    icon.close();
}

/// The platform's icon, as `follow` sees it. `show` may be called from a
/// thread that is not the platform's; the icon gets it where it needs it.
pub trait Icon: Send {
    fn show(&self, view: Arc<View>);
    fn close(self: Box<Self>);
}

/// Linux: the D-Bus item lives on its own thread, so the list is followed
/// right here.
#[cfg(target_os = "linux")]
fn run_platform(actions: Arc<Actions>, messages: Receiver<Message>) -> i32 {
    let Some(icon) = linux::show(actions.clone()) else { return 0 };
    follow(messages, icon, &actions);
    0
}

/// macOS: AppKit takes the main thread, the list is followed on another.
#[cfg(target_os = "macos")]
fn run_platform(actions: Arc<Actions>, messages: Receiver<Message>) -> i32 {
    macos::run(actions, messages)
}

/// Windows: the icon's window takes this thread's message loop, the list is
/// followed on another.
#[cfg(windows)]
fn run_platform(actions: Arc<Actions>, messages: Receiver<Message>) -> i32 {
    windows::run(actions, messages)
}

/// The attention dot (TR5) at pixel centre `x`, `y` of a square icon of
/// `size`: amber, ringed in white so it reads on a dark bar and a light one
/// alike; `None` outside it.
#[cfg(any(target_os = "linux", windows))]
fn dot(size: f32, x: f32, y: f32) -> Option<[u8; 4]> {
    let radius = size * 0.2;
    let (cx, cy) = (size - radius - 1.0, size - radius - 1.0);
    let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    if distance <= radius - size * 0.06 {
        Some([0xf5, 0x9e, 0x0b, 0xff])
    } else if distance <= radius {
        Some([0xff, 0xff, 0xff, 0xff])
    } else {
        None
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn run_platform(_: Arc<Actions>, _: Receiver<Message>) -> i32 {
    tracing::warn!("no tray on this platform");
    0
}

#[cfg(test)]
mod tests {
    use molf_proto::{
        Account, AgentInfo, AgentState, FarAgent, FarHost, Filed, Limit, Repo, StateChange, Usage, UsageReport,
        WirePath,
    };

    use super::*;

    fn session(id: u64, agent: Option<(AgentState, bool)>) -> SessionInfo {
        SessionInfo {
            id: SessionId(id),
            incarnation: 1,
            name: format!("session {id}"),
            user_name: None,
            cwd: WirePath::new("/tmp"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Default::default(),
            agent: agent.map(|(state, seen)| AgentInfo {
                background: 0,
                name: "claude".into(),
                state,
                what: None,
                seen,
            }),
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
        }
    }

    fn state(sessions: Vec<SessionInfo>) -> DaemonState {
        DaemonState { sessions, name: "macbook".into(), ..DaemonState::default() }
    }

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn attention_follows_the_strong_dots_of_the_list() {
        let summary = |sessions| {
            let mut watched = Watched::default();
            watched.take(Message::Snapshot(state(sessions)), at(0));
            Summary::of(&watched.view())
        };
        let quiet = vec![
            session(1, None),
            session(2, Some((AgentState::Working, false))),
            session(3, Some((AgentState::Done, true))),
        ];
        assert_eq!(summary(quiet), Summary { sessions: 3, waiting: 0, attention: false });
        let unseen = vec![session(1, Some((AgentState::Done, false)))];
        assert_eq!(summary(unseen), Summary { sessions: 1, waiting: 0, attention: true });
        // Waiting wants a look even after it was seen: it waits for the person.
        let waiting =
            vec![session(1, Some((AgentState::Waiting, true))), session(2, Some((AgentState::Waiting, false)))];
        assert_eq!(summary(waiting), Summary { sessions: 2, waiting: 2, attention: true });
    }

    /// The clock of a row starts when the tray sees its state change, as
    /// the list's does (D289): not at the snapshot, not on a rename.
    #[test]
    fn a_rows_age_starts_when_its_state_changes() {
        let mut watched = Watched::default();
        watched.take(Message::Snapshot(state(vec![session(1, Some((AgentState::Working, false)))])), at(10));
        assert_eq!(watched.view().agents[0].since, None, "found so");
        let mut renamed = session(1, Some((AgentState::Working, false)));
        renamed.name = "fix the tests".into();
        watched.take(Message::Update(Update::SessionChanged { session: renamed }), at(20));
        assert_eq!(watched.view().agents[0].since, None, "a new name is no new state");
        watched.take(
            Message::Update(Update::SessionChanged { session: session(1, Some((AgentState::Waiting, false))) }),
            at(30),
        );
        assert_eq!(watched.view().agents[0].since, Some(at(30)));
        watched.take(Message::Update(Update::SessionAdded { session: session(2, None) }), at(40));
        watched.take(
            Message::Update(Update::SessionChanged { session: session(2, Some((AgentState::Working, false))) }),
            at(50),
        );
        assert_eq!(watched.view().agents[1].since, Some(at(50)), "an agent that came is a change");
        watched.take(Message::Update(Update::SessionRemoved { session: SessionId(1) }), at(60));
        assert_eq!(watched.view().agents.len(), 1);
        assert_eq!(watched.view().sessions, 1);
    }

    /// D411: this daemon's agents go under the window's project for them,
    /// else their repository's folder; the other hosts' come from the
    /// window's feed; each host with an answer about its account has
    /// limits, and the counts follow `tray.counts`.
    #[test]
    fn the_view_joins_the_daemon_and_the_window() {
        let mut watched = Watched::default();
        let mut in_repo = session(2, Some((AgentState::Working, false)));
        in_repo.repo = Some(Box::new(Repo {
            root: WirePath::new("/home/me/api"),
            worktree: WirePath::new("/home/me/api"),
            branch: None,
        }));
        let sessions =
            vec![session(1, Some((AgentState::Waiting, false))), in_repo, session(3, Some((AgentState::Done, false)))];
        watched.take(Message::Snapshot(state(sessions)), at(0));
        let limit = |percent| Some(Limit { percent, resets_at: None });
        let account = |dir: &str| Account {
            dir: WirePath::new(dir),
            email: None,
            plan: None,
            default: true,
            usage: Usage {
                report: Some(UsageReport { at: 5, five_hour: limit(12.0), seven_day: limit(31.0), scoped: Vec::new() }),
                problem: None,
            },
        };
        let accounts = Accounts {
            list: vec![account("/a"), account("/b")],
            active: WirePath::new("/b"),
            moves: Vec::new(),
            automatic: None,
            auto_switch_blocked: None,
            folders: Default::default(),
        };
        watched.take(
            Message::Update(Update::StateChanged(StateChange { accounts: Some(accounts), ..StateChange::default() })),
            at(1),
        );
        let feed = TrayFeed {
            here: vec![Filed { session: SessionId(1), project: "flof".into() }],
            hosts: vec![FarHost {
                key: "opolelink.local".into(),
                name: "opolelink".into(),
                agents: vec![FarAgent {
                    session: SessionId(7),
                    name: "migrate".into(),
                    project: "db".into(),
                    agent: AgentInfo {
                        background: 0,
                        name: "claude".into(),
                        state: AgentState::Waiting,
                        what: None,
                        seen: true,
                    },
                    since: Some(100),
                }],
                account: None,
            }],
            window: Some(4242),
        };
        watched.take(Message::Update(Update::TrayFeed(feed)), at(2));
        let view = watched.view();
        let projects: Vec<(&str, Option<&str>)> =
            view.agents.iter().map(|a| (a.project.as_str(), a.host.as_deref())).collect();
        assert_eq!(projects, [("flof", None), ("api", None), ("", None), ("db", Some("opolelink"))]);
        assert_eq!(view.agents[3].since, Some(at(100)));
        assert_eq!(
            view.agents[3].target,
            InWindow::Session { host: Some("opolelink.local".into()), session: SessionId(7) }
        );
        assert_eq!(view.limits.len(), 1, "a host with no account has no limits");
        assert_eq!(view.limits[0].host, "macbook");
        assert!(view.counts, "on until daemon.json says");
        assert_eq!(watched.known().window, Some(4242));

        let settings = DaemonSettingsState {
            values: serde_json::json!({ "tray": { "visible": true, "counts": false } }),
            overridden: vec!["tray.counts".into()],
        };
        watched.take(Message::Settings(settings), at(3));
        assert!(!watched.view().counts);
        let settings =
            DaemonSettingsState { values: serde_json::json!({ "tray": true }), overridden: vec!["tray".into()] };
        watched.take(Message::Update(Update::DaemonSettings(settings)), at(4));
        assert!(watched.view().counts, "the old switch has the counts on");
        let (tray, overridden) = watched.known().tray.unwrap();
        assert_eq!(tray.edit(&overridden, TrayKey::Visible, false).0, ["tray"], "hide replaces the switch");
    }
}
