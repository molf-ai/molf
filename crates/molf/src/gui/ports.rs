//! A session's ports in the browser (D331). Its daemon says which ports
//! its processes listen on (D330); a click opens one at
//! `http://localhost:<port>` — this machine's at once, another host's
//! forwarded first over the master connection the window's `ssh` already
//! keeps to it (`ssh -O forward`), to the same port here when that is free,
//! else the next free one.
//!
//! A forward lasts until the person stops it, until no session of its host
//! has listed its port for a minute — a dev server restarted is back long
//! before — or until the window goes. A link that comes back asks for
//! every forward of its host again: a new master has none, and the old
//! one, still there, answers an identical forward with success.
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
        host::{driver::Failure, status::Describe as _},
        shell::Shell,
        table::{HostId, Key, wire},
    },
    t,
};

/// How long a forward outlives the last session that listed its port.
const UNLISTED_FOR: Duration = Duration::from_secs(60);

/// How far past the port asked for a free one is looked for here.
const LOOK_AHEAD: u16 = 100;

/// The forwards of every host, by the host and its port.
#[derive(Default)]
pub(in crate::gui) struct Forwards {
    by: HashMap<(HostId, u16), Forward>,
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
}

/// Where the browser goes for `port` here.
pub fn url(port: u16) -> String {
    format!("http://localhost:{port}")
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

    /// A click on a port (D331): the browser at it — another host's
    /// forwarded first, or at the forward it has.
    pub fn open_port(&mut self, host: HostId, port: u16, cx: &mut Context<Self>) {
        // The click reaches here a moment after it was made: its host may
        // have been taken out meanwhile.
        let Some(link) = self.links.get(&host) else { return };
        if link.reach.is_local() {
            cx.open_url(&url(port));
            return;
        }
        match self.forwards.by.get_mut(&(host, port)) {
            Some(forward) if forward.open => cx.open_url(&url(forward.local)),
            Some(forward) => forward.browse = true,
            None => self.start_forward(host, port, true, cx),
        }
    }

    /// The port of another host forwarded here, at the same number when it
    /// is free; the browser after it with `browse`.
    fn start_forward(&mut self, host: HostId, port: u16, browse: bool, cx: &mut Context<Self>) {
        let ours: HashSet<u16> = self.forwards.by.values().map(|forward| forward.local).collect();
        let free = self.ports_free.clone();
        let Some(local) = free_port(port, &ours, |port| free(port)) else {
            self.notice(t!("port-no-free", port = port.to_string()), cx);
            return;
        };
        self.forwards.by.insert((host, port), Forward { local, open: false, browse, unlisted: None });
        self.ask_forward(host, port, local, cx);
        cx.notify();
    }

    /// `ssh` asked for the forward, on a thread: it is waited for.
    fn ask_forward(&mut self, host: HostId, port: u16, local: u16, cx: &mut Context<Self>) {
        let Some(job) = self.links.get(&host).and_then(|link| link.driver.forward(local, port, false)) else {
            self.forwards.by.remove(&(host, port));
            return;
        };
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |shell, cx| shell.forward_made(host, port, local, done, cx));
        })
        .detach();
    }

    fn forward_made(&mut self, host: HostId, port: u16, local: u16, done: Result<(), Failure>, cx: &mut Context<Self>) {
        // Stopped, or another one made, meanwhile.
        let Some(forward) = self.forwards.by.get_mut(&(host, port)).filter(|forward| forward.local == local) else {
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
                let reason = failure.describe();
                tracing::warn!(host, port, local, "not forwarded: {reason}");
                self.notice(t!("port-forward-failed", port = port.to_string(), reason = reason.as_str()), cx);
            }
        }
        cx.notify();
    }

    /// "Stop forwarding": the port here is let go of.
    pub fn stop_forward(&mut self, host: HostId, port: u16, cx: &mut Context<Self>) {
        let Some(forward) = self.forwards.by.remove(&(host, port)) else { return };
        cx.notify();
        let Some(job) = self.links.get(&host).and_then(|link| link.driver.forward(forward.local, port, true)) else {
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
    /// window has several (D434); that nothing listens any more is news,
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
    /// master being perhaps a new one.
    pub(in crate::gui) fn reforward(&mut self, host: HostId, cx: &mut Context<Self>) {
        let again: Vec<(u16, u16)> =
            self.forwards.by.iter().filter(|((h, _), _)| *h == host).map(|((_, port), f)| (*port, f.local)).collect();
        for (port, local) in again {
            self.ask_forward(host, port, local, cx);
        }
    }

    /// The host's list changed: a forward whose port no session lists any
    /// more starts its minute, one listed again stops it; with `ports.auto`
    /// a port newly listed is forwarded without a click.
    pub(in crate::gui) fn follow_ports(&mut self, host: HostId, cx: &mut Context<Self>) {
        let listed: HashSet<u16> =
            self.sessions_of(host).iter().flat_map(|info| info.ports().iter().copied()).collect();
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
        let remote = self.links.get(&host).is_some_and(|link| !link.reach.is_local());
        if remote && self.settings().ports.auto && self.connected_to(host) {
            let mut fresh: Vec<u16> =
                listed.into_iter().filter(|port| !self.forwards.by.contains_key(&(host, *port))).collect();
            fresh.sort_unstable();
            for port in fresh {
                self.start_forward(host, port, false, cx);
            }
        }
    }

    /// The forwards of `host` no session has listed for the minute.
    fn end_unlisted(&mut self, host: HostId, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let ended: Vec<u16> = self
            .forwards
            .by
            .iter()
            .filter(|((h, _), f)| *h == host && f.unlisted.is_some_and(|since| now - since >= UNLISTED_FOR))
            .map(|((_, port), _)| *port)
            .collect();
        for port in ended {
            self.stop_forward(host, port, cx);
        }
    }

    /// A host out of the window: its forwards went with its master.
    pub(in crate::gui) fn forget_forwards(&mut self, host: HostId) {
        self.forwards.by.retain(|(h, _), _| *h != host);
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
