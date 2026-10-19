//! What the window tells the tray and what the tray asks of it
//! (spec/tray.md TR9, TR11; D411, D412). The tray watches this machine's
//! daemon alone; the window is what is linked to the other hosts and what
//! files sessions under the person's projects. So the window hands this
//! machine's daemon its feed — the projects of this daemon's agents, the
//! other hosts' agents and accounts — whenever it is different, and the
//! daemon passes it on. The other way, a click in the tray's menu comes
//! here: a session brought forward, the settings opened.

use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime},
};

use gpui_kit::Context;
use molf_proto::{Call, CallResult, FarAgent, FarHost, Filed, InWindow, Provider, TrayFeed};

use crate::gui::{
    shell::Shell,
    table::{HostId, Key, LOCAL, key},
};

/// How long a click waits for what it names — the restored layout, its
/// host's list — before it is dropped: as long as the daemon keeps one
/// for a window process that is not there yet.
const WAIT: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(in crate::gui) struct TrayLink {
    /// What this machine's daemon was last given, on this connection.
    sent: Option<TrayFeed>,
    /// A click that came before what it names.
    waiting: Option<(InWindow, Instant)>,
    /// The clocks of the list (`Instant`) as the time of the world, read
    /// once: an age sent twice is the same number, and the feed is not
    /// different just because a second turned between two looks.
    epoch: (Instant, SystemTime),
}

impl Default for TrayLink {
    fn default() -> Self {
        TrayLink { sent: None, waiting: None, epoch: (Instant::now(), SystemTime::now()) }
    }
}

impl TrayLink {
    fn seconds(&self, at: Instant) -> Option<u64> {
        let (instant, system) = self.epoch;
        let when = match at.checked_duration_since(instant) {
            Some(after) => system + after,
            None => system - instant.duration_since(at),
        };
        when.duration_since(SystemTime::UNIX_EPOCH).ok().map(|since| since.as_secs())
    }
}

impl Shell {
    /// What the tray is given (D411): this daemon's agents with the project
    /// the list files each under, and every other host with its agents and
    /// the account its new runs start on. An agent of a host that is away
    /// is left out: its state is the one from before the link went down.
    pub(in crate::gui) fn tray_feed(&self) -> TrayFeed {
        let mut project: HashMap<Key, String> = HashMap::new();
        for folder in self.list_folders() {
            for row in folder.rows {
                project.insert(row.key, folder.name.clone());
            }
        }
        let mut here = Vec::new();
        let mut far: HashMap<HostId, Vec<FarAgent>> = HashMap::new();
        for (id, info) in self.sessions() {
            let Some(agent) = &info.agent else { continue };
            let filed = project.get(&id).cloned().unwrap_or_default();
            if id.host == LOCAL {
                if !filed.is_empty() {
                    here.push(Filed { session: info.id, project: filed });
                }
                continue;
            }
            if !self.connected_to(id.host) {
                continue;
            }
            far.entry(id.host).or_default().push(FarAgent {
                session: info.id,
                name: info.name.clone(),
                project: filed,
                agent: agent.clone(),
                since: self.since(id).and_then(|at| self.tray.seconds(at)),
            });
        }
        let hosts = self
            .hosts()
            .into_iter()
            .filter(|host| *host != LOCAL)
            .map(|host| FarHost {
                key: self.host_key(host),
                name: self.host_name(host),
                agents: far.remove(&host).unwrap_or_default(),
                account: self
                    .accounts_of(host, Provider::Claude)
                    .filter(|_| self.connected_to(host))
                    .and_then(|accounts| accounts.list.iter().find(|a| a.dir == accounts.active).cloned()),
            })
            .collect();
        TrayFeed { here, hosts, window: Some(std::process::id()) }
    }

    /// The feed to this machine's daemon, when it is different from what
    /// that daemon has. Asked after every change of the list or of a
    /// host's accounts: computing it is the list's own grouping, which a
    /// frame does anyway.
    pub(in crate::gui) fn share_with_tray(&mut self, _: &mut Context<Self>) {
        if !self.connected_to(LOCAL) || self.quitting {
            return;
        }
        let feed = self.tray_feed();
        if self.tray.sent.as_ref() == Some(&feed) {
            return;
        }
        self.tray.sent = Some(feed.clone());
        self.request(LOCAL, Call::FeedTray(feed), |shell, result, _| {
            if let CallResult::Error(error) = result {
                // Not the seat's holder: a second window process handing
                // its start over, about to leave.
                tracing::debug!("tray feed not taken: {error}");
                shell.tray.sent = None;
            }
        });
    }

    /// This machine's daemon is new, or newly reached: it has no feed.
    pub(in crate::gui) fn tray_forget_sent(&mut self) {
        self.tray.sent = None;
    }

    /// A click in the tray's menu (D412).
    pub(in crate::gui) fn show_from_tray(&mut self, what: InWindow, cx: &mut Context<Self>) {
        // The tray handed the front to this process at the click; asked
        // here as well, for a system that did not take it from there.
        cx.activate(true);
        self.tray.waiting = Some((what, Instant::now()));
        self.show_waiting(cx);
    }

    /// The click that waits, carried out once what it names is here: the
    /// layout restored and the session's host listing it. Asked again
    /// after every change of the list.
    pub(in crate::gui) fn show_waiting(&mut self, cx: &mut Context<Self>) {
        let Some((what, at)) = self.tray.waiting.clone() else { return };
        if at.elapsed() > WAIT {
            self.tray.waiting = None;
            return;
        }
        match what {
            InWindow::Settings => {
                self.tray.waiting = None;
                crate::gui::settings::open(None, cx);
            }
            InWindow::Session { host, session } => {
                if !self.layout.core.restored() {
                    return;
                }
                let host = match &host {
                    None => Some(LOCAL),
                    Some(name) => self.host_named(name),
                };
                let Some(id) = host.map(|host| key(host, session)).filter(|id| self.session(*id).is_some()) else {
                    return;
                };
                self.tray.waiting = None;
                let window = self.window_of_session(id).unwrap_or(self.layout.model().active_window());
                self.reveal(id, window, cx);
            }
        }
    }
}
