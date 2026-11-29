//! Looking at the daemon without touching it.
//!
//! A test asserts on sessions and screens the way any client sees them: over
//! the protocol. A screen is read by an observer attach, which neither
//! resizes nor scrolls what the window shows (DM10), so looking cannot change
//! what is looked at.

use std::{sync::Arc, time::Duration};

use molf_client::{Client, Event, ScreenReplica};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, Encoding, SessionId, SessionInfo};

/// How long one call may take before it counts as unanswered.
const ANSWER: Duration = Duration::from_secs(5);

pub struct Observer {
    dirs: Dirs,
    client: Option<Arc<Client>>,
}

impl Observer {
    pub fn new(dirs: Dirs) -> Self {
        Self { dirs, client: None }
    }

    /// A connection to whatever daemon answers now; a daemon that was killed
    /// and started again is a new connection, not an error.
    fn client(&mut self) -> Option<Arc<Client>> {
        if let Some(client) = &self.client
            && client.is_connected()
        {
            return Some(client.clone());
        }
        let (framed, hello) = molf_client::connect(
            &self.dirs.socket(),
            Encoding::MessagePack,
            molf_proto::ClientHello::window("molf-live"),
        )
        .ok()?;
        let client = Client::start(framed, hello, Box::new(|_: Event| {})).ok()?;
        self.client = Some(client.clone());
        Some(client)
    }

    /// Whether a daemon answers on the socket right now.
    pub fn answers(&mut self) -> bool {
        self.sessions().is_some()
    }

    /// Which start of the daemon answers (PR16): incarnations count within
    /// one run, so a new run is told apart by this, not by them.
    pub fn run(&mut self) -> Option<String> {
        Some(self.client()?.hello.run.clone())
    }

    pub fn call(&mut self, call: Call) -> Option<CallResult> {
        let client = self.client()?;
        let result = client.call_blocking(call, ANSWER);
        client.is_connected().then_some(result)
    }

    /// The sessions in the list's order; `None` when no daemon answers.
    pub fn sessions(&mut self) -> Option<Vec<SessionInfo>> {
        match self.call(Call::ListSessions)? {
            CallResult::Sessions { sessions } => Some(sessions),
            _ => None,
        }
    }

    pub fn session(&mut self, id: SessionId) -> Option<SessionInfo> {
        self.sessions()?.into_iter().find(|s| s.id == id)
    }

    /// The session's screen as text, one line per row, trailing blanks cut.
    pub fn screen(&mut self, id: SessionId) -> Option<String> {
        let replica = self.replica(id)?;
        Some(
            replica
                .screen
                .rows
                .iter()
                .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    /// The pictures standing on the session's screen (D363), in the order
    /// they are drawn.
    pub fn pictures(&mut self, id: SessionId) -> Option<Vec<molf_proto::Placement>> {
        Some(self.replica(id)?.screen.images)
    }

    /// One look at the session's screen, by an observer attach.
    fn replica(&mut self, id: SessionId) -> Option<ScreenReplica> {
        let session = self.session(id)?;
        let attach = Call::Attach {
            session: id,
            cols: session.cols,
            rows: session.rows,
            interval_ms: None,
            observer: true,
            overscan: 0,
            cell: None,
        };
        let result = self.call(attach)?;
        // An observer that stayed attached would be sent every delta of the
        // test's run for nothing.
        if let Some(client) = &self.client {
            client.send(Call::Detach { session: id });
        }
        let CallResult::Screen { screen } = result else { return None };
        let mut replica = ScreenReplica::default();
        replica.apply(&screen).ok()?;
        Some(replica)
    }

    /// Stops the daemon as every client does, through its master (D319),
    /// and waits for it to be gone.
    pub fn shutdown(&mut self) {
        if let Err(error) = molf_platform::running::stop(&self.dirs) {
            eprintln!("the daemon did not stop: {error}");
        }
    }
}
