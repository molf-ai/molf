//! `molf --tray`: the icon that says the daemon runs (TR1–TR5).
//!
//! The daemon starts this process and it leaves the moment the daemon's socket
//! closes, so there is no "stopped" state to draw: no daemon, no icon. It
//! connects as a watcher and never starts a daemon (TR3). What the platform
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
use molf_platform::Dirs;
use molf_proto::{AgentState, Call, CallResult, ClientHello, Encoding, Role, SessionId, SessionInfo, Update};

/// What the icon and its menu show. Recomputed from the list on every change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub sessions: usize,
    pub waiting: usize,
    /// Something wants a look (TR5): the same states that draw a strong dot
    /// in the list — an agent waiting, or a finished turn nobody has seen.
    pub attention: bool,
}

impl Summary {
    fn of<'a>(sessions: impl IntoIterator<Item = &'a SessionInfo>) -> Self {
        let mut summary = Summary::default();
        for session in sessions {
            summary.sessions += 1;
            // A program's notice is something to look at too (D300).
            summary.attention |= session.notice.is_some();
            let Some(agent) = &session.agent else { continue };
            match (agent.state, agent.seen) {
                (AgentState::Waiting, _) => {
                    summary.waiting += 1;
                    summary.attention = true;
                }
                (AgentState::Done | AgentState::Failed, false) => summary.attention = true,
                _ => {}
            }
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
}

/// The tray's own list: the answer to `Subscribe`, then every change.
/// Replies and updates come down one channel so that the answer is never
/// taken in over a newer update (D93).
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
    use molf_proto::{AgentInfo, WirePath};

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
                progress: None,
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
        assert_eq!(Summary::of(&quiet), Summary { sessions: 3, waiting: 0, attention: false });

        let unseen = [session(1, Some((AgentState::Done, false)))];
        assert_eq!(Summary::of(&unseen), Summary { sessions: 1, waiting: 0, attention: true });

        // Waiting wants a look even after it was seen: it waits for the person.
        let waiting = [session(1, Some((AgentState::Waiting, true))), session(2, Some((AgentState::Waiting, false)))];
        assert_eq!(Summary::of(&waiting), Summary { sessions: 2, waiting: 2, attention: true });
    }
}
