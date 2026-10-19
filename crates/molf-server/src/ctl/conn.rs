//! One connection to the daemon for one `ctl` command, as a watcher: it
//! never keeps an idle daemon alive (DM3, TR3) and never takes the window's
//! seat. Everything the daemon sends unasked lands in one channel, read by
//! the commands that wait for something.

use std::{
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_client::{Client, Event, ScreenReplica, Sink};
use molf_platform::Dirs;
use molf_proto::{Call, CallError, CallResult, InputEvent, KeyAction, KeyInput, SessionId, SessionInfo, Update};

use super::{Failure, screen};
use crate::{
    cli::{self, Reach, Typed},
    t,
};

/// How long a call may take. The daemon answers at once; a spawn waits for
/// a fork.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a leaving process waits for its close frame to be written.
const GOODBYE: Duration = Duration::from_millis(500);

pub struct Conn {
    pub client: Arc<Client>,
    pub events: Receiver<Event>,
}

impl Conn {
    /// The daemon of `dirs`, started first when `start` and none runs — for
    /// the commands that make a session, as `molf DIR` would.
    pub fn open(dirs: &Dirs, start: bool) -> Result<Conn, Failure> {
        let (sender, events) = channel();
        let sink: Sink = Box::new(move |event| {
            let _ = sender.send(event);
        });
        match cli::reach(dirs, start, true, sink) {
            Ok(client) => Ok(Conn { client, events }),
            Err(Reach::Daemon(error)) => Err(Failure::new("no_daemon", 2, cli::no_daemon(error, Typed::Server))),
            Err(Reach::Silent) => Err(Failure::new("no_daemon", 2, t!("cli-daemon-no-answer"))),
        }
    }

    pub fn call(&self, call: Call) -> CallResult {
        self.client.call_blocking(call, ANSWER)
    }

    /// `Ok` or the reason why not.
    pub fn ok(&self, call: Call) -> Result<(), Failure> {
        match self.call(call) {
            CallResult::Ok => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    pub fn sessions(&self) -> Result<Vec<SessionInfo>, Failure> {
        match self.call(Call::ListSessions) {
            CallResult::Sessions { sessions } => Ok(sessions),
            other => Err(unexpected(other)),
        }
    }

    /// The session `id` names: its hexadecimal id, or a beginning of one
    /// that names no other.
    pub fn find(&self, id: &str) -> Result<SessionInfo, Failure> {
        find(self.sessions()?, id)
    }

    /// A key, pressed once.
    pub fn press(&self, info: &SessionInfo, key: &str) {
        let key = KeyInput { key: key.to_string(), mods: 0, text: None, action: KeyAction::Press };
        self.client.input(info.id, info.incarnation, InputEvent::Key(key));
    }

    /// Everything sent before this has been taken in by the daemon, and
    /// whatever it refused has been said: the daemon serves one connection
    /// in order, and its answer to a call comes after its refusals of the
    /// input before it (PR12). The refusal of input to `session`, if any.
    pub fn delivered(&self, session: SessionId) -> Result<(), Failure> {
        match self.call(Call::ConnectionStats) {
            CallResult::ConnectionStats { .. } => {}
            other => return Err(unexpected(other)),
        }
        while let Ok(event) = self.events.try_recv() {
            if let Event::Update(update) = event
                && let Update::InputRejected { session: refused, error, .. } = *update
                && refused == session
            {
                return Err(Failure::new("rejected", 2, t!("ctl-input-rejected", error = error.to_string())));
            }
        }
        Ok(())
    }

    /// The session's screen now, as an observer — which looks without
    /// resizing or scrolling anything, a window there or not (DM10) — with
    /// `overscan` rows of history above it. Let go of before returning:
    /// input from a connection that observes a session is refused.
    pub fn screen(&self, info: &SessionInfo, overscan: u16) -> Result<ScreenReplica, Failure> {
        let replica = self.attach(info, overscan)?;
        self.ok(Call::Detach { session: info.id })?;
        Ok(replica)
    }

    pub fn attach(&self, info: &SessionInfo, overscan: u16) -> Result<ScreenReplica, Failure> {
        let attach = Call::Attach {
            session: info.id,
            cols: info.cols,
            rows: info.rows,
            interval_ms: None,
            observer: true,
            overscan,
        };
        match self.call(attach) {
            CallResult::Screen { screen } => {
                let mut replica = ScreenReplica { overscan, ..ScreenReplica::default() };
                // The answer to an attach is always a whole screen.
                let _ = replica.apply(&screen);
                Ok(replica)
            }
            other => Err(unexpected(other)),
        }
    }

    /// Waits for a fresh shell to draw its prompt — something on the screen,
    /// then a moment of quiet — so that what is typed next reaches the line
    /// editor rather than an rc file still running. Gives up after `limit`:
    /// a prompt that never comes is no reason to drop the command; the
    /// terminal keeps it for whoever reads next.
    pub fn settle(&self, info: &SessionInfo, quiet: Duration, limit: Duration) -> Result<(), Failure> {
        let mut replica = self.attach(info, 0)?;
        let deadline = Instant::now() + limit;
        let mut last = Instant::now();
        while Instant::now() < deadline {
            if screen::drawn(&replica) && last.elapsed() >= quiet {
                break;
            }
            match self.events.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Update(update)) => match *update {
                    Update::Screen { delta } if delta.session == info.id => {
                        if replica.apply(&delta).is_err() {
                            replica = self.attach(info, 0)?;
                        }
                        last = Instant::now();
                    }
                    Update::SessionRemoved { session } if session == info.id => return Err(gone(info.id)),
                    _ => {}
                },
                Ok(Event::Closed { .. }) => return Err(Failure::new("no_daemon", 2, t!("cli-daemon-gone"))),
                Err(_) => {}
            }
        }
        self.ok(Call::Detach { session: info.id })
    }

    pub fn close(self) {
        self.client.close(GOODBYE);
    }
}

pub fn find(sessions: Vec<SessionInfo>, id: &str) -> Result<SessionInfo, Failure> {
    let wanted = id.trim().to_ascii_lowercase();
    if wanted.is_empty() || !wanted.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Failure::new("no_session", 3, t!("ctl-no-session", id = id.to_string())));
    }
    // The whole id first: a whole id that is also the beginning of
    // another's is still its own.
    if let Some(info) = sessions.iter().find(|info| info.id.to_string() == wanted) {
        return Ok(info.clone());
    }
    let mut matching = sessions.into_iter().filter(|info| info.id.to_string().starts_with(&wanted));
    match (matching.next(), matching.next()) {
        (Some(info), None) => Ok(info),
        (Some(_), Some(_)) => Err(Failure::new("ambiguous", 3, t!("ctl-ambiguous", id = id.to_string()))),
        (None, _) => Err(Failure::new("no_session", 3, t!("ctl-no-session", id = id.to_string()))),
    }
}

pub fn gone(id: SessionId) -> Failure {
    Failure::new("gone", 3, t!("ctl-session-gone", id = id.to_string()))
}

/// An answer that is not the one the call has: an error the daemon gave in
/// its own code, or a daemon that did not answer at all.
pub fn unexpected(result: CallResult) -> Failure {
    match result {
        CallResult::Error(error) => refused(&error),
        other => {
            tracing::debug!(?other, "the daemon answered with something else");
            Failure::new("daemon", 2, t!("cli-daemon-no-answer"))
        }
    }
}

pub fn refused(error: &CallError) -> Failure {
    let code = if error.code == molf_proto::ErrorCode::NoSuchSession { "no_session" } else { "daemon" };
    let exit = if code == "no_session" { 3 } else { 2 };
    Failure::new(code, exit, t!("ctl-daemon-refused", error = error.to_string()))
}

#[cfg(test)]
mod tests {
    use molf_proto::{Lifecycle, WirePath};

    use super::*;

    fn session(id: u64) -> SessionInfo {
        SessionInfo {
            id: SessionId(id),
            incarnation: 1,
            name: String::new(),
            user_name: None,
            cwd: WirePath::new("/"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Lifecycle::Running,
            agent: None,
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
        }
    }

    #[test]
    fn a_session_is_named_by_its_id_or_a_beginning_no_other_shares() {
        let all = || vec![session(0x3fa1), session(0x3fb2), session(0x3fa)];
        assert_eq!(find(all(), "3fb").unwrap().id, SessionId(0x3fb2));
        assert_eq!(find(all(), "3FB2").unwrap().id, SessionId(0x3fb2), "either case");
        assert_eq!(find(all(), "3fa").unwrap().id, SessionId(0x3fa), "a whole id is its own");
        assert_eq!(find(all(), "3f").unwrap_err().code, "ambiguous");
        assert_eq!(find(all(), "77").unwrap_err().code, "no_session");
        assert_eq!(find(all(), "zz").unwrap_err().code, "no_session");
        assert_eq!(find(all(), "").unwrap_err().code, "no_session");
    }
}
