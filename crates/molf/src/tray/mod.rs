//! `molf --tray`: the icon that says sessions run: while there
//! are, there is a daemon, and what works in the background is seen.
//!
//! The daemon starts this process and it leaves the moment the daemon's socket
//! closes, so there is no "stopped" state to draw: no daemon, no icon. The
//! daemon tells it to leave while staying — `tray: false` — by closing its
//! standard input, the end a worker hears of its master. It
//! connects as a watcher and never starts a daemon. What the platform
//! draws is in `linux.rs`, `macos.rs` and `windows.rs`; everything a person
//! can do from the menu is here.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::{
    collections::HashMap,
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
};

use molf_client::{Client, Event};

use crate::t;
#[cfg(target_os = "linux")]
use gpui_kit::GraphicalEnvironment;
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, ClientHello, DESKTOP_VARS, Encoding, Role, SessionId, SessionInfo, Update};

/// What the icon and its menu show. Recomputed from the list on every change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub sessions: usize,
    pub waiting: usize,
    /// Something wants a look: the same marks that draw a strong dot
    /// in the list — waiting, a program asking, a turn nobody has seen end —
    /// in the colour the list gives the most pressing of them.
    pub dot: Option<Dot>,
}

/// The dot on the icon, by what is there: one colour for one meaning, as
/// in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dot {
    /// A turn ended and nobody has seen it: green.
    Done,
    /// A turn ended in an error nobody has seen: red.
    Failed,
    /// Someone waits for the person, or a program asks: amber.
    Waiting,
}

impl Dot {
    /// The colour, RGBA.
    pub fn rgba(self) -> [u8; 4] {
        match self {
            Dot::Waiting => [0xf5, 0x9e, 0x0b, 0xff],
            Dot::Failed => [0xef, 0x44, 0x44, 0xff],
            Dot::Done => [0x22, 0xc5, 0x5e, 0xff],
        }
    }

    /// Every dot, least pressing first: `index` is the place in it. The
    /// icons are drawn once per dot where the tray is a picture (macOS
    /// colours a layer instead).
    #[cfg(any(target_os = "linux", windows))]
    pub const ALL: [Dot; 3] = [Dot::Done, Dot::Failed, Dot::Waiting];

    /// Its place in `ALL`: which of the icons made once it takes.
    #[cfg(any(target_os = "linux", windows))]
    pub fn index(self) -> usize {
        self as usize
    }
}

impl Summary {
    fn of<'a>(sessions: impl IntoIterator<Item = &'a SessionInfo>) -> Self {
        let mut summary = Summary::default();
        for session in sessions {
            summary.sessions += 1;
            let Some(mark) = molf_core::attention::mark(session) else { continue };
            summary.waiting += usize::from(mark == molf_core::attention::Mark::Waiting);
            let dot = match mark {
                molf_core::attention::Mark::Waiting => Some(Dot::Waiting),
                molf_core::attention::Mark::Failed => Some(Dot::Failed),
                molf_core::attention::Mark::Done => Some(Dot::Done),
                _ => None,
            };
            summary.dot = summary.dot.max(dot);
        }
        summary
    }
}

/// What the menu does, shared with the platform's icon.
pub struct Actions {
    client: Arc<Client>,
    dirs: Dirs,
}

impl Actions {
    /// Starts `molf`: a window process that is already there gets the request
    /// and opens one more window; none — this one restores the layout.
    pub fn open_window(&self) {
        start_window(&self.client, self.dirs.clone(), &[]);
    }

    /// Shut down daemon: with nothing but shells at their
    /// prompts, at once — asked of the daemon's master, as every stop is;
    /// with a program running, the question is a window's — the
    /// tray has no dialog of its own — so `molf --stop-all` asks it in one.
    /// The icon goes when the socket closes, like after any other end.
    pub fn shut_down_daemon(&self) {
        let dirs = self.dirs.clone();
        let client = self.client.clone();
        self.client.request_with(Call::RunningPrograms, move |result| match result {
            CallResult::RunningPrograms { count: 0, .. } => {
                if let Err(error) = molf_platform::running::ask_stop(&dirs) {
                    tracing::warn!("tray: the daemon was not asked to stop: {error}");
                }
            }
            CallResult::RunningPrograms { .. } => start_window(&client, dirs, &["--stop-all"]),
            other => tracing::warn!(?other, "tray: RunningPrograms was not answered"),
        });
    }
}

/// The window, on the desktop the daemon's sessions start on, not
/// the tray's own: the tray has the environment the daemon was started
/// with, and a daemon started over ssh or from a TTY knows no display —
/// `molf` there would only say so. On Linux alone: macOS and Windows put a
/// window on the session the process is in, whatever its environment.
///
/// When even the daemon knows of no display, a window would only say so in
/// the daemon's log and the click would do nothing anyone sees: the tray
/// says it instead, as a notification — the notification server is on the
/// desktop the click came from.
fn start_window(client: &Client, dirs: Dirs, extra: &'static [&'static str]) {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = client;
        spawn_window(&dirs, extra, None);
    }
    #[cfg(target_os = "linux")]
    client.request_with(Call::Desktop, move |result| {
        let desktop = match result {
            CallResult::Desktop { desktop } => desktop,
            other => {
                tracing::warn!(?other, "tray: Desktop was not answered");
                None
            }
        };
        if !draws(desktop.as_deref(), GraphicalEnvironment::detect()) {
            tracing::warn!("tray: no display known to open a window on");
            let body =
                if extra.contains(&"--stop-all") { t!("tray-no-display-to-ask-on") } else { t!("tray-no-display") };
            tell(&t!("tray-no-window"), &body);
            return;
        }
        spawn_window(&dirs, extra, desktop);
    });
}

/// Whether a window started with `desktop` applied would have a display:
/// GPUI's own test on the environment it would get — the desktop's
/// when there is one, else the tray's (`own`).
#[cfg(target_os = "linux")]
fn draws(desktop: Option<&[(String, String)]>, own: GraphicalEnvironment) -> bool {
    let environment = desktop.map_or(own, |desktop| {
        let value = |name| desktop.iter().find(|(named, _)| named == name).map(|(_, value)| value.into());
        GraphicalEnvironment {
            wayland_display: value("WAYLAND_DISPLAY"),
            x11_display: value("DISPLAY"),
            ..Default::default()
        }
    });
    environment.guess_compositor() != "headless"
}

/// A notification from the tray: what the person must know of a click that
/// otherwise did nothing visible. Linux only; elsewhere the log has it.
fn tell(summary: &str, body: &str) {
    #[cfg(target_os = "linux")]
    linux::tell(summary, body);
    #[cfg(not(target_os = "linux"))]
    let _ = (summary, body);
}

/// `desktop` applied: the variables it names set, the others of the list
/// taken out, so that none of the tray's stale ones mixes in; `None` leaves
/// the tray's own. The agent is the exception: a desktop from the service
/// manager says nothing of it, and taking the tray's out would leave
/// the window — its own `ssh` to other hosts, and the desk's agent it tells
/// the daemon of — with none.
fn spawn_window(dirs: &Dirs, extra: &[&str], desktop: Option<Vec<(String, String)>>) {
    let started = std::env::current_exe().and_then(|exe| {
        let mut molf = std::process::Command::new(window_exe(exe));
        molf.args(extra).args(dirs.as_args()).stdin(std::process::Stdio::null());
        if let Some(desktop) = &desktop {
            for name in DESKTOP_VARS {
                match desktop.iter().find(|(named, _)| named == name) {
                    Some((_, value)) => {
                        molf.env(name, value);
                    }
                    None if name.starts_with("SSH_") => {}
                    None => {
                        molf.env_remove(name);
                    }
                }
            }
        }
        // Not the tray's standard handles — the daemon's log — for a
        // window that may outlive the daemon.
        #[cfg(windows)]
        molf.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        molf.spawn()
    });
    match started {
        // Reaped on a thread of its own: the window may outlive the menu
        // click by hours, and must not stay a zombie after it leaves. One
        // that fails — a display gone since a window last said it, which
        // GPUI cannot reach and panics on — leaves its words in the
        // daemon's log, where the tray's stderr goes; the person is told
        // where. A window ended by a signal, as at a logout, is not a
        // failure to tell of.
        Ok(mut child) => {
            let log = dirs.daemon_log();
            std::thread::spawn(move || {
                if let Ok(status) = child.wait()
                    && status.code().is_some_and(|code| code != 0)
                {
                    tracing::warn!(%status, "tray: the window did not start");
                    tell(
                        &t!("tray-window-failed"),
                        &t!("tray-window-failed-see-log", path = log.display().to_string()),
                    );
                }
            });
        }
        Err(error) => tracing::warn!("window not started: {error}"),
    }
}

/// The `molf` a window runs as. On macOS the tray is a copy in a bundle of
/// its own; a window started from it would be that bundle — no Dock
/// icon and no menu bar (`LSUIElement`), not the app the Dock knows, and
/// not the identifier notifications are allowed for — so it is the app's
/// `molf`. Anywhere else, the tray's own executable.
fn window_exe(exe: std::path::PathBuf) -> std::path::PathBuf {
    let window = if cfg!(target_os = "macos") { molf_platform::bundle::window_of_tray(&exe) } else { None };
    window.unwrap_or(exe)
}

/// The tray's own list: the answer to `Subscribe`, then every change.
/// Replies and updates come down one channel so that the answer is never
/// taken in over a newer update.
enum Message {
    Snapshot(Vec<SessionInfo>),
    Update(Update),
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
    // Its input closing is the daemon saying "leave", the same end
    // as the socket's: one way out on every system.
    let told = sender.clone();
    molf_platform::process::on_input_closed(move || {
        let _ = told.send(Message::Closed);
    });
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
    // Of the daemon's state the tray shows only the list.
    client.request_with(Call::Subscribe, move |result| {
        if let CallResult::State(state) = result {
            let _ = sender.send(Message::Snapshot(state.sessions));
        }
    });

    let actions = Arc::new(Actions { client: client.clone(), dirs });
    run_platform(actions, messages)
}

/// The list as the tray sees it, followed until the socket closes; `icon`
/// is shown every change of the summary and closed at the end.
fn follow(messages: Receiver<Message>, icon: Box<dyn Icon>) {
    let mut order: Vec<SessionId> = Vec::new();
    let mut sessions: HashMap<SessionId, SessionInfo> = HashMap::new();
    let mut shown = None;
    for message in messages {
        match message {
            Message::Snapshot(list) => {
                order = list.iter().map(|s| s.id).collect();
                sessions = list.into_iter().map(|s| (s.id, s)).collect();
            }
            Message::Update(Update::SessionAdded { session } | Update::SessionChanged { session }) => {
                if !sessions.contains_key(&session.id) {
                    order.push(session.id);
                }
                sessions.insert(session.id, session);
            }
            Message::Update(Update::SessionRemoved { session }) => {
                sessions.remove(&session);
                order.retain(|id| *id != session);
            }
            Message::Update(_) => continue,
            Message::Closed => break,
        }
        let summary = Summary::of(order.iter().filter_map(|id| sessions.get(id)));
        if shown != Some(summary) {
            icon.show(summary);
            shown = Some(summary);
        }
    }
    icon.close();
}

/// The platform's icon, as `follow` sees it. `show` may be called from a
/// thread that is not the platform's; the icon gets it where it needs it.
pub trait Icon: Send {
    fn show(&self, summary: Summary);
    fn close(self: Box<Self>);
}

/// Linux: the D-Bus item lives on its own thread, so the list is followed
/// right here.
#[cfg(target_os = "linux")]
fn run_platform(actions: Arc<Actions>, messages: Receiver<Message>) -> i32 {
    let Some(icon) = linux::show(actions) else { return 0 };
    follow(messages, icon);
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

/// The attention dot at pixel centre `x`, `y` of a square icon of
/// `size`: in its colour, ringed in white so it reads on a dark bar and a
/// light one alike; `None` outside it.
#[cfg(any(target_os = "linux", windows))]
fn dot(color: Dot, size: f32, x: f32, y: f32) -> Option<[u8; 4]> {
    let radius = size * 0.2;
    let (cx, cy) = (size - radius - 1.0, size - radius - 1.0);
    let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    if distance <= radius - size * 0.06 {
        Some(color.rgba())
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
    use molf_proto::{AgentInfo, AgentState, WirePath};

    use super::*;

    fn session(id: u64, agent: Option<(AgentState, bool)>) -> SessionInfo {
        SessionInfo {
            id: SessionId(id),
            incarnation: 1,
            name: String::new(),
            user_name: None,
            cwd: WirePath::new("/tmp"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Default::default(),
            agent: agent.map(|(state, seen)| AgentInfo {
                name: "claude-code".into(),
                state,
                need: None,
                message: None,
                seen,
            }),
            notice: None,
        }
    }

    #[test]
    fn attention_follows_the_strong_dots_of_the_list() {
        let quiet = [
            session(1, None),
            session(2, Some((AgentState::Working, false))),
            session(3, Some((AgentState::Done, true))),
        ];
        assert_eq!(Summary::of(&quiet), Summary { sessions: 3, waiting: 0, dot: None });

        // A turn nobody has seen end is green — only that.
        let unseen = [session(1, Some((AgentState::Done, false)))];
        assert_eq!(Summary::of(&unseen), Summary { sessions: 1, waiting: 0, dot: Some(Dot::Done) });

        // Waiting wants a look even after it was seen: it waits for the
        // person, and it outranks a turn unseen.
        let waiting = [
            session(1, Some((AgentState::Waiting, true))),
            session(2, Some((AgentState::Waiting, false))),
            session(3, Some((AgentState::Done, false))),
        ];
        assert_eq!(Summary::of(&waiting), Summary { sessions: 3, waiting: 2, dot: Some(Dot::Waiting) });
    }

    /// The icons drawn once per dot are found again by the dot's place.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn every_dot_finds_its_icon() {
        for (at, dot) in Dot::ALL.into_iter().enumerate() {
            assert_eq!(dot.index(), at);
        }
    }

    /// The window is started only where it would have a display —
    /// the daemon's desktop when it names one, else the tray's own.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_window_is_started_only_where_it_would_have_a_display() {
        let pairs =
            |list: &[(&str, &str)]| list.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect::<Vec<_>>();
        let none = GraphicalEnvironment::default;
        let tty = GraphicalEnvironment { xdg_runtime_dir: Some("/run/user/1000".into()), ..none() };
        let desk = || GraphicalEnvironment { wayland_display: Some("wayland-1".into()), ..none() };

        assert!(draws(Some(&pairs(&[("WAYLAND_DISPLAY", "wayland-1")])), none()));
        assert!(draws(Some(&pairs(&[("DISPLAY", ":0")])), none()), "X11 counts, as for GPUI");
        assert!(!draws(Some(&pairs(&[("XDG_RUNTIME_DIR", "/run/user/1000")])), desk()), "the daemon's word wins");
        assert!(!draws(Some(&pairs(&[("WAYLAND_DISPLAY", "")])), none()));
        assert!(draws(None, desk()), "no word from the daemon: the tray's own");
        assert!(!draws(None, tty));
    }
}
