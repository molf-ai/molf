//! A session's ports in the browser (D331). Its daemon says which ports
//! its processes listen on (D330); a click opens one at
//! `http://localhost:<port>` — this machine's at once, another host's at
//! its forward over the master connection the window's `ssh` already keeps
//! to it (`ssh -O forward`), to the same port here when that is free, else
//! the next free one.
//!
//! Another host's port is forwarded as soon as a session there lists it
//! (D447, `ports.auto`), so `localhost:<port>` typed into a browser here
//! works as it does there; off, the first click forwards it. Not twice:
//! one shell holds every window's forwards. Not one the person stopped
//! forwarding by hand, nor one that could not be forwarded, while its host
//! still lists it; and no more than [`AUTO_CAP`] of one host's.
//!
//! A forward lasts until the person stops it, until no session of its host
//! has listed its port for a minute — a dev server restarted is back long
//! before — or until its host or the window process goes. Those two cancel
//! it on the master: the master outlives both (`ControlPersist`, and for
//! good while a browser here keeps a connection through the forward open),
//! and its listener here would send the next run's forward of the port to
//! the next number. A run killed or crashed cancels nothing, so a port
//! found taken here is first cancelled as its own forward, in case that is
//! what holds it. A link that comes back asks for every forward of its host
//! again: a new master has none, and the old one, still there, answers an
//! identical forward with success.
//!
//! The × on a port's chip asks the session's host to stop what listens
//! there (D432), and lets the forward go with it.

use std::{
    collections::{HashMap, HashSet},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    time::{Duration, Instant},
};

use gpui_kit::Context;
use molf_proto::{Call, CallResult, PortFailure};

use crate::{
    errors::describe_port,
    gui::{
        host::{
            driver::{Failure, PortJob},
            status::Describe as _,
        },
        shell::Shell,
        table::{HostId, Key, LOCAL, wire},
    },
    t,
};

/// How long a forward outlives the last session that listed its port.
const UNLISTED_FOR: Duration = Duration::from_secs(60);

/// How long the window process, ending, waits for its forwards to be let
/// go of. Each is a word to a master on this machine, done in milliseconds;
/// a master that does not answer must not keep the window from closing.
const QUIT_WAIT: Duration = Duration::from_secs(2);

/// How far past the port asked for a free one is looked for here.
const LOOK_AHEAD: u16 = 100;

/// The most ports of one host forwarded without a click (D447). Every one
/// holds a port here; a host whose sessions list more than a few dev
/// servers is running something else, and a click still forwards the rest.
pub(in crate::gui) const AUTO_CAP: usize = 20;

/// The forwards of every host, by the host and its port.
#[derive(Default)]
pub(in crate::gui) struct Forwards {
    by: HashMap<(HostId, u16), Forward>,
    /// Ports not forwarded on their own while their host lists them
    /// (D447): stopped by hand, or not forwarded when asked — asking again
    /// at every change of the host's sessions would undo the one and toast
    /// the other each time.
    held: HashSet<(HostId, u16)>,
    /// Hosts at [`AUTO_CAP`], said once in the log until they are under it.
    capped: HashSet<HostId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forwarding {
    /// Asked of `ssh`, not answered yet.
    Opening,
    /// Here at this port.
    Open(u16),
}

struct Forward {
    local: u16,
    open: bool,
    /// The browser goes to it once it is made.
    browse: bool,
    /// Since when no session of the host lists the port.
    unlisted: Option<Instant>,
    /// Made without a click and not clicked since (D447): it counts
    /// against the cap, and goes when `ports.auto` is turned off.
    auto: bool,
    /// The port, taken here, is being cancelled on the master as its own
    /// forward an earlier run left there (D447); `local` is the port then,
    /// and nothing is asked of `ssh` until that is done.
    clearing: bool,
}

/// Where the browser goes for `port` here.
pub fn url(port: u16) -> String {
    format!("http://localhost:{port}")
}

/// What a port's chip says — its tooltip and its accessible name: a port
/// of this machine (`here`) opens at once; another host's is forwarded
/// first, being forwarded, or forwarded — to another port here when its
/// own is taken, which the chip says, the address bar showing a number
/// the server never printed.
pub fn chip_label(here: bool, port: u16, forwarding: Option<Forwarding>) -> String {
    let number = port.to_string();
    match (here, forwarding) {
        (true, _) => t!("port-open", port = number.as_str()),
        (false, None) => t!("port-forward-open", port = number.as_str()),
        (false, Some(Forwarding::Opening)) => t!("port-forwarding", port = number.as_str()),
        (false, Some(Forwarding::Open(local))) if local == port => {
            t!("port-forwarded", local = local.to_string())
        }
        (false, Some(Forwarding::Open(local))) => {
            t!("port-forwarded-elsewhere", port = number.as_str(), local = local.to_string())
        }
    }
}

/// The first port from `wanted` on that nothing here listens on and no
/// forward of ours holds: the same number when it is free.
pub fn free_port(wanted: u16, ours: &HashSet<u16>, free: impl Fn(u16) -> bool) -> Option<u16> {
    (wanted..=wanted.saturating_add(LOOK_AHEAD)).find(|port| *port != 0 && !ours.contains(port) && free(*port))
}

/// Whether nothing on this machine takes `port` on loopback: nothing
/// answers there, either family, and it can be bound. Answering is asked
/// too: a server on every address leaves the loopback one bindable on
/// macOS, and a forward there would hide it.
pub fn free_here(port: u16) -> bool {
    let answers = |address: SocketAddr| TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok();
    let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, port));
    !answers(v4) && !answers(v6) && TcpListener::bind(v4).is_ok()
}

impl Shell {
    /// How the port `port` of `host` is forwarded here, if it is.
    pub fn forwarding(&self, host: HostId, port: u16) -> Option<Forwarding> {
        self.forwards
            .by
            .get(&(host, port))
            .map(|f| if f.open { Forwarding::Open(f.local) } else { Forwarding::Opening })
    }

    /// A click on a port (D331): the browser at it — another host's at the
    /// forward it has, or forwarded first.
    pub fn open_port(&mut self, host: HostId, port: u16, cx: &mut Context<Self>) {
        // The click reaches here a moment after it was made: its host may
        // have been taken out meanwhile.
        let Some(link) = self.links.get(&host) else { return };
        if link.reach.is_local() {
            cx.open_url(&url(port));
            return;
        }
        match self.forwards.by.get_mut(&(host, port)) {
            Some(forward) => {
                // In use now: turning `ports.auto` off leaves it be.
                forward.auto = false;
                if forward.open {
                    cx.open_url(&url(forward.local));
                } else {
                    forward.browse = true;
                }
            }
            None => self.start_forward(host, port, true, cx),
        }
    }

    /// The port of another host forwarded here, at the same number when it
    /// is free; with `browse` a click asked for it, and the browser goes
    /// after it, without one the port's appearing did (D447).
    fn start_forward(&mut self, host: HostId, port: u16, browse: bool, cx: &mut Context<Self>) {
        let mut forward = Forward { local: port, open: false, browse, unlisted: None, auto: !browse, clearing: false };
        if let Some(job) = self.stale_forward(host, port) {
            forward.clearing = true;
            self.forwards.by.insert((host, port), forward);
            cx.spawn(async move |this, cx| {
                let cleared = cx.background_executor().spawn(async move { job() }).await;
                let _ = this.update(cx, |shell, cx| shell.stale_cleared(host, port, cleared, cx));
            })
            .detach();
            cx.notify();
            return;
        }
        let Some(local) = self.local_for(host, port, cx) else { return };
        forward.local = local;
        self.forwards.by.insert((host, port), forward);
        self.ask_forward(host, port, local, cx);
        cx.notify();
    }

    /// The port here a forward of `port` takes: the same number when it is
    /// free, else the next. None near it: said, and the port held.
    fn local_for(&mut self, host: HostId, port: u16, cx: &mut Context<Self>) -> Option<u16> {
        // Its own forward, being cleared, holds nothing yet.
        let ours: HashSet<u16> = self
            .forwards
            .by
            .iter()
            .filter(|(key, _)| **key != (host, port))
            .map(|(_, forward)| forward.local)
            .collect();
        let free = self.ports_free.clone();
        let local = free_port(port, &ours, |port| free(port));
        if local.is_none() {
            self.forwards.held.insert((host, port));
            self.notice(t!("port-no-free", port = port.to_string()), cx);
        }
        local
    }

    /// D447: `port` is taken here, and that may be its own forward a run
    /// of this window left on the master — killed or crashed, it cancelled
    /// nothing, and the master outlived it. The cancel of exactly
    /// `port:localhost:port` on that master, to come first: nothing else
    /// here is that forward, so a server of this machine on the port stays
    /// as it is. Not while another window process holds the seat (A4): the
    /// master is that process's too, and the forward could be its own.
    fn stale_forward(&self, host: HostId, port: u16) -> Option<PortJob> {
        let ours = self.forwards.by.values().any(|forward| forward.local == port);
        if ours || !self.connected_to(LOCAL) || (self.ports_free)(port) {
            return None;
        }
        self.links.get(&host)?.driver.forward(port, port, true)
    }

    /// The cancel of [`stale_forward`](Self::stale_forward) is answered:
    /// the port here is looked at again, and the forward asked.
    fn stale_cleared(&mut self, host: HostId, port: u16, cleared: Result<(), Failure>, cx: &mut Context<Self>) {
        // Stopped meanwhile, or its host gone.
        if !self.forwards.by.get(&(host, port)).is_some_and(|forward| forward.clearing) {
            return;
        }
        match cleared {
            Ok(()) => tracing::info!(host, port, "an earlier run's forward on the master cancelled"),
            Err(failure) => tracing::debug!(host, port, "no earlier forward on the master: {}", failure.describe()),
        }
        let Some(local) = self.local_for(host, port, cx) else {
            self.forwards.by.remove(&(host, port));
            cx.notify();
            return;
        };
        if let Some(forward) = self.forwards.by.get_mut(&(host, port)) {
            forward.local = local;
            forward.clearing = false;
        }
        self.ask_forward(host, port, local, cx);
        cx.notify();
    }

    /// `ssh` asked for the forward, on a thread: it is waited for.
    fn ask_forward(&mut self, host: HostId, port: u16, local: u16, cx: &mut Context<Self>) {
        let Some(job) = self.links.get(&host).and_then(|link| link.driver.forward(local, port, false)) else {
            // A link with no forwards (Windows, D201) is not asked again
            // at every change of the host's sessions.
            self.forwards.by.remove(&(host, port));
            self.forwards.held.insert((host, port));
            return;
        };
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |shell, cx| shell.forward_made(host, port, local, done, cx));
        })
        .detach();
    }

    fn forward_made(&mut self, host: HostId, port: u16, local: u16, done: Result<(), Failure>, cx: &mut Context<Self>) {
        // Stopped, or another one made, meanwhile. Its cancel went to the
        // master beside this ask and may have reached it first: a forward
        // made after it would hold the port here with nothing to let it go
        // — likelier now that ports are forwarded and let go on their own.
        let found = self.forwards.by.get_mut(&(host, port));
        let Some(forward) = found.filter(|forward| forward.local == local && !forward.clearing) else {
            if done.is_ok() {
                self.cancel(host, port, local, cx);
            }
            return;
        };
        match done {
            Ok(()) => {
                forward.open = true;
                if std::mem::take(&mut forward.browse) {
                    cx.open_url(&url(local));
                }
            }
            Err(failure) => {
                self.forwards.by.remove(&(host, port));
                // Said once: a click asks again, the host's next change
                // does not.
                self.forwards.held.insert((host, port));
                let reason = failure.describe();
                tracing::warn!(host, port, local, "not forwarded: {reason}");
                self.notice(t!("port-forward-failed", port = port.to_string(), reason = reason.as_str()), cx);
            }
        }
        cx.notify();
    }

    /// "Stop forwarding": the port here is let go of, and not forwarded
    /// on its own again while its host still lists it (D447) — the next
    /// change of the host's sessions would undo the person's stop. Held
    /// only while listed: one gone already has nothing to forget it by.
    pub fn stop_forward(&mut self, host: HostId, port: u16, cx: &mut Context<Self>) {
        if self.forwards.by.contains_key(&(host, port)) && self.listed_ports(host).contains(&port) {
            self.forwards.held.insert((host, port));
        }
        self.end_forward(host, port, cx);
    }

    /// The forward of `port` let go of here.
    fn end_forward(&mut self, host: HostId, port: u16, cx: &mut Context<Self>) {
        let Some(forward) = self.forwards.by.remove(&(host, port)) else { return };
        cx.notify();
        self.cancel(host, port, forward.local, cx);
    }

    /// `ssh -O cancel` of the forward of `port` to `local`, on a thread.
    fn cancel(&self, host: HostId, port: u16, local: u16, cx: &mut Context<Self>) {
        let Some(job) = self.links.get(&host).and_then(|link| link.driver.forward(local, port, true)) else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                // A master already gone took the forward with it.
                if let Err(failure) = job() {
                    tracing::debug!(host, port, "forward not cancelled: {}", failure.describe());
                }
            })
            .detach();
    }

    /// The × on a port's chip (D432): the session's host stops what
    /// listens there, and a forward of the port here goes with it. What
    /// stopped nothing is said with the port, and with the host when the
    /// window has several (D435); that nothing listens any more is news,
    /// not a problem — the port is free, as asked.
    pub fn stop_port(&mut self, session: Key, port: u16, _: &mut Context<Self>) {
        let host = session.host;
        if !self.connected_to(host) {
            return;
        }
        let call = Call::StopPort { session: wire(session), port };
        self.request(host, call, move |shell, result, cx| match result {
            CallResult::Error(error) => match error.port_failure() {
                Some(failure) => {
                    // Logged as `fail` logs a refusal (D217): the toast goes,
                    // the log keeps it.
                    tracing::warn!(host, port, ?failure, "port not stopped");
                    let named = shell.daemon_named(host);
                    let text = describe_port(failure, port, named.as_deref());
                    match failure {
                        PortFailure::NotListening => shell.inform(text, cx),
                        _ => shell.notice(text, cx),
                    }
                }
                None => shell.fail(host, &error, cx),
            },
            _ => shell.stop_forward(host, port, cx),
        });
    }

    /// A link that came back: every forward of its host asked again, the
    /// master being perhaps a new one — but one being cleared, which is
    /// asked once that is done.
    pub(in crate::gui) fn reforward(&mut self, host: HostId, cx: &mut Context<Self>) {
        let again: Vec<(u16, u16)> = self
            .forwards
            .by
            .iter()
            .filter(|((h, _), f)| *h == host && !f.clearing)
            .map(|((_, port), f)| (*port, f.local))
            .collect();
        for (port, local) in again {
            self.ask_forward(host, port, local, cx);
        }
    }

    /// Every port the sessions of `host` list.
    fn listed_ports(&self, host: HostId) -> HashSet<u16> {
        self.sessions_of(host).iter().flat_map(|info| info.ports().iter().copied()).collect()
    }

    /// The host's list changed: a forward whose port no session lists any
    /// more starts its minute, one listed again stops it; a port gone is
    /// no longer held; with `ports.auto` a port newly listed is forwarded
    /// without a click (D447).
    pub(in crate::gui) fn follow_ports(&mut self, host: HostId, cx: &mut Context<Self>) {
        let listed = self.listed_ports(host);
        self.forwards.held.retain(|(h, port)| *h != host || listed.contains(port));
        // The executor's clock: the tests' moves when they say.
        let now = cx.background_executor().now();
        let mut started = false;
        for ((_, port), forward) in self.forwards.by.iter_mut().filter(|((h, _), _)| *h == host) {
            match (listed.contains(port), forward.unlisted) {
                (true, _) => forward.unlisted = None,
                (false, None) => {
                    forward.unlisted = Some(now);
                    started = true;
                }
                (false, Some(_)) => {}
            }
        }
        if started {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNLISTED_FOR).await;
                let _ = this.update(cx, |shell, cx| shell.end_unlisted(host, cx));
            })
            .detach();
        }
        self.auto_forward(host, &listed, cx);
    }

    /// D447: the ports `host` lists, forwarded here without a click — none
    /// of this machine's, which are here already, none held, and no more
    /// than [`AUTO_CAP`], lowest first.
    fn auto_forward(&mut self, host: HostId, listed: &HashSet<u16>, cx: &mut Context<Self>) {
        let remote = self.links.get(&host).is_some_and(|link| !link.reach.is_local());
        // Quitting, its forwards are let go of already (`quit_and_stop`
        // waits for the daemon's answer, and the hosts still talk).
        if !remote || self.quitting || !self.settings().ports.auto || !self.connected_to(host) {
            return;
        }
        let forwards = &self.forwards;
        let mut fresh: Vec<u16> = listed
            .iter()
            .copied()
            .filter(|port| !forwards.by.contains_key(&(host, *port)) && !forwards.held.contains(&(host, *port)))
            .collect();
        fresh.sort_unstable();
        let made = forwards.by.iter().filter(|((h, _), forward)| *h == host && forward.auto).count();
        let room = AUTO_CAP.saturating_sub(made);
        if fresh.len() > room {
            if self.forwards.capped.insert(host) {
                let waiting = fresh.len() - room;
                tracing::warn!(host, cap = AUTO_CAP, waiting, "ports left to a click: the host is at the cap");
            }
        } else {
            self.forwards.capped.remove(&host);
        }
        for port in fresh.into_iter().take(room) {
            self.start_forward(host, port, false, cx);
        }
    }

    /// `ports.auto` as the settings say now (D447): on, every host's ports
    /// are forwarded at once, not at its next change; off, what was
    /// forwarded without a click and not clicked since goes, as if the
    /// setting had never been on.
    pub(in crate::gui) fn follow_auto_forward(&mut self, cx: &mut Context<Self>) {
        if self.settings().ports.auto {
            let hosts: Vec<HostId> = self.links.keys().copied().collect();
            for host in hosts {
                let listed = self.listed_ports(host);
                self.auto_forward(host, &listed, cx);
            }
        } else {
            let made: Vec<(HostId, u16)> =
                self.forwards.by.iter().filter(|(_, forward)| forward.auto).map(|(key, _)| *key).collect();
            for (host, port) in made {
                self.end_forward(host, port, cx);
            }
            // At the cap again after it is turned back on is said again.
            self.forwards.capped.clear();
        }
    }

    /// The forwards of `host` no session has listed for the minute; the
    /// room they leave under the cap goes to a port waiting for it.
    fn end_unlisted(&mut self, host: HostId, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let ended: Vec<u16> = self
            .forwards
            .by
            .iter()
            .filter(|((h, _), f)| *h == host && f.unlisted.is_some_and(|since| now - since >= UNLISTED_FOR))
            .map(|((_, port), _)| *port)
            .collect();
        if ended.is_empty() {
            return;
        }
        for port in ended {
            self.end_forward(host, port, cx);
        }
        let listed = self.listed_ports(host);
        self.auto_forward(host, &listed, cx);
    }

    /// A host out of the window (D447): its forwards cancelled on its
    /// master, then forgotten with what was held of it. Its link going
    /// ends only the window's own `ssh`; the master outlives it, for good
    /// while a browser keeps a connection through a forward open, and would
    /// hold the ports here. Called while its link is still there: the
    /// cancels are asked of it, and run after it is gone.
    pub(in crate::gui) fn let_go_forwards(&mut self, host: HostId, cx: &mut Context<Self>) {
        let gone: Vec<(u16, u16)> =
            self.forwards.by.iter().filter(|((h, _), _)| *h == host).map(|((_, port), f)| (*port, f.local)).collect();
        for (port, local) in gone {
            self.cancel(host, port, local, cx);
        }
        self.forwards.by.retain(|(h, _), _| *h != host);
        self.forwards.held.retain(|(h, _)| *h != host);
        self.forwards.capped.remove(&host);
    }

    /// The window process is ending (D447): every forward cancelled, as
    /// [`let_go_forwards`](Self::let_go_forwards) cancels one host's, but
    /// waited for here, up to [`QUIT_WAIT`]: a cancel still running when
    /// the process ends dies with it.
    pub(in crate::gui) fn let_go_every_forward(&mut self) {
        let links = &self.links;
        let jobs: Vec<(HostId, u16, PortJob)> = self
            .forwards
            .by
            .drain()
            .filter_map(|((host, port), forward)| {
                Some((host, port, links.get(&host)?.driver.forward(forward.local, port, true)?))
            })
            .collect();
        self.forwards.held.clear();
        self.forwards.capped.clear();
        run_all(jobs, QUIT_WAIT);
    }
}

/// Every one of `jobs` on a thread of its own, waited for together but no
/// longer than `within`: what is still running then is left to end with
/// the process.
fn run_all(jobs: Vec<(HostId, u16, PortJob)>, within: Duration) {
    let (done, finished) = std::sync::mpsc::channel();
    let count = jobs.len();
    for (host, port, job) in jobs {
        let done = done.clone();
        let spawned = std::thread::Builder::new().name("forward-cancel".into()).spawn(move || {
            if let Err(failure) = job() {
                tracing::debug!(host, port, "forward not cancelled: {}", failure.describe());
            }
            let _ = done.send(());
        });
        if let Err(error) = spawned {
            tracing::warn!(host, port, "forward not cancelled: {error}");
        }
    }
    // Every thread gone, sent or not, ends the wait.
    drop(done);
    let deadline = Instant::now() + within;
    for _ in 0..count {
        let left = deadline.saturating_duration_since(Instant::now());
        match finished.recv_timeout(left) {
            Ok(()) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                tracing::warn!("forwards not cancelled within {within:?}: left to the master");
                return;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forward_takes_the_same_port_here_or_the_next_free_one() {
        let none = HashSet::new();
        assert_eq!(free_port(3000, &none, |_| true), Some(3000), "the same number when it is free");
        assert_eq!(free_port(3000, &none, |port| port != 3000), Some(3001), "taken here");
        assert_eq!(free_port(3000, &HashSet::from([3000, 3001]), |_| true), Some(3002), "ours already");
        assert_eq!(free_port(3000, &none, |_| false), None, "nothing free near it");
        assert_eq!(free_port(u16::MAX, &none, |_| true), Some(u16::MAX));
        assert_eq!(url(3001), "http://localhost:3001");
    }

    #[test]
    fn a_port_something_listens_on_here_is_not_free() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert!(!free_here(listener.local_addr().unwrap().port()));
    }
}
