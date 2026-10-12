//! One paired daemon, as the phone carries out its line (MB2, MB7): the
//! connection, the screens the phone looks at, and a thread that turns
//! whatever happened — a try's outcome, the daemon's news, a timer — into
//! events of the line's core (`molf_core::line`) and the list's
//! (`molf_core::sessions`, `molf_core::attention`), and does what they
//! answer. The thread waits; it decides nothing: when to try, when to give
//! up, what to do on the return from the background is the core's, the
//! same as the window's (D238, D249).
//!
//! Every address of the computer is tried at once and the first handshake
//! wins. A new connection voids every screen held: each showing is
//! attached again for a full screen.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant, SystemTime},
};

use molf_client::{Client, Event as ClientEvent, ScreenReplica, View, overscan, selection::Side};
use molf_core::line::{
    self as common, Attempt, Failure, Policy, Timer,
    phone::{Effect, Event},
};
use molf_proto::{
    Call, CallResult, Encoding, ExtraKey, InputEvent, MouseButton, MouseInput, MouseKind, Pos, ProtocolError,
    SessionId, StateChange, Update,
};
use molf_tls::{Fingerprint, Identity};

use crate::{
    api::Inner,
    showing::{SelectionRead, Showing, Swipe},
    types::{ComputerStatus, Notice},
};

/// How long one address gets to answer: connect and both handshakes.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a call the phone waits for may take.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a ping on return may take before the connection is remade.
const PING_WAIT: Duration = Duration::from_secs(3);
/// How long connections outlive the app's trip to the background (D126).
pub const BACKGROUND_GRACE: Duration = Duration::from_secs(30);

/// The phone's line (D238, MB7): a lost connection is made again at once —
/// on a phone it is mostly a change of network, or a socket Android cut —
/// a computer out of reach is tried at every client's pace, a daemon stopped
/// on purpose cannot be started from here and is tried for, and the
/// connection outlives a trip to the background by the grace.
pub fn policy() -> Policy {
    Policy {
        local: false,
        can_start: false,
        install_on: None,
        quick: molf_core::retry::QUICK,
        after_loss: Duration::ZERO,
        grace: BACKGROUND_GRACE,
        list_wait: Some(ANSWER),
    }
}

/// What the interface reads of a computer, under one lock: its line, the
/// connection, what its daemon said of itself, and the screens shown.
pub(crate) struct ComputerModel {
    pub(crate) line: molf_core::line::phone::Line,
    /// The connection of the latest try that reached the daemon.
    client: Option<Arc<Client>>,
    extra_keys: Option<Vec<Vec<ExtraKey>>>,
    /// Voice input on at the computer (V8): off until the daemon says.
    voice: bool,
    /// The daemon's home, what session folders are shown from.
    pub(crate) home: Option<std::path::PathBuf>,
    /// What the computer calls itself, as its hello or its state last said
    /// (D218).
    name: Option<String>,
    showings: HashMap<SessionId, Showing>,
}

impl ComputerModel {
    /// The connection, while the line serves: calls wait for the list.
    fn serving(&self) -> Option<Arc<Client>> {
        self.client.clone().filter(|_| self.line.connected())
    }
}

/// What reaches the computer's thread.
pub(crate) enum Msg {
    Line(Event),
    /// Try `.0` made a connection.
    Reached(Attempt, Box<(molf_proto::Framed<molf_tls::ClientStream>, molf_proto::ServerHello)>),
    /// From the connection of try `.0`.
    Client(Attempt, ClientEvent),
    /// The answer to `Subscribe` on the connection of try `.0`.
    Synced(Attempt, CallResult),
    Attached(Attempt, SessionId, CallResult),
    Stop,
}

/// A computer's thread and what it holds.
pub struct ComputerLink {
    model: Arc<Mutex<ComputerModel>>,
    to_worker: Sender<Msg>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ComputerLink {
    /// The line starts trying at once.
    pub(crate) fn start(
        fingerprint: Fingerprint,
        addrs: Vec<SocketAddr>,
        identity: Identity,
        inner: Arc<Inner>,
    ) -> Self {
        let model = Arc::new(Mutex::new(ComputerModel {
            line: molf_core::line::phone::Line::new(policy()),
            client: None,
            extra_keys: None,
            voice: false,
            home: None,
            name: None,
            showings: HashMap::new(),
        }));
        let (to_worker, inbox) = channel();
        let _ = to_worker.send(Msg::Line(common::Event::Start.into()));
        let worker = Worker {
            fingerprint,
            computer: fingerprint.to_string(),
            addrs,
            identity,
            inner,
            model: model.clone(),
            inbox,
            to_self: to_worker.clone(),
            timers: Vec::new(),
        };
        let thread = std::thread::Builder::new()
            .name(format!("computer {}", fingerprint.short()))
            .spawn(move || worker.run())
            .expect("computer thread");
        Self { model, to_worker, thread: Some(thread) }
    }

    /// An event of the line: the app went away or came back, the network
    /// changed, the person tapped.
    pub(crate) fn tell(&self, event: Event) {
        let _ = self.to_worker.send(Msg::Line(event));
    }

    /// Ends the connection and the thread. Blocks until the thread is gone:
    /// the model is not touched after this returns.
    pub fn stop(mut self) {
        let _ = self.to_worker.send(Msg::Line(common::Event::Leaving.into()));
        let _ = self.to_worker.send(Msg::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// How the computer stands, as the core decides it for every client
    /// (D254, D260).
    pub fn status(&self) -> ComputerStatus {
        // Listed or not is the window's foot; the phone has none.
        molf_core::status::of(&self.model.lock().unwrap().line, true).into()
    }

    /// Asks for the screen of `session` at this size: a new showing, or a
    /// full screen again for one that fell out of step.
    pub fn attach(&self, session: SessionId, cols: u16, rows: u16) {
        let mut model = self.model.lock().unwrap();
        let showing = model.showings.entry(session).or_insert_with(|| Showing::new(cols, rows));
        showing.cols = cols;
        showing.rows = rows;
        let (Some(client), attempt) = (model.serving(), model.line.attempt()) else {
            // Attached with the rest once the line serves.
            if let Some(showing) = model.showings.get_mut(&session) {
                showing.detached = false;
            }
            return;
        };
        drop(model);
        attach(&self.model, &self.to_worker, &client, attempt, session);
    }

    /// The live connection, while the line serves. Handed out for a call
    /// that waits (spawn, dictation): the caller waits for the answer after
    /// letting go of `links`, never under it.
    pub fn client(&self) -> Option<Arc<Client>> {
        self.model.lock().unwrap().serving()
    }

    /// A call whose answer nobody waits for; dropped without a connection.
    pub fn send(&self, call: Call) {
        if let Some(client) = self.client() {
            client.send(call);
        }
    }

    pub fn extra_keys(&self) -> Option<Vec<Vec<ExtraKey>>> {
        self.model.lock().unwrap().extra_keys.clone()
    }

    /// This computer as the rule of who carries out a service sees it
    /// (`molf_core::provider`), under `key`: on the line when there is a
    /// client to ask, voice as its daemon last said.
    pub fn candidate<K>(&self, key: K) -> molf_core::provider::Candidate<K> {
        let voice = self.model.lock().unwrap().voice;
        molf_core::provider::Candidate { key, connected: self.client().is_some(), voice }
    }

    /// The computer's own name, once its daemon has said it (D218).
    pub fn name(&self) -> Option<String> {
        self.model.lock().unwrap().name.clone()
    }

    /// The daemon's home, what session folders are shown from.
    pub fn home(&self) -> Option<std::path::PathBuf> {
        self.model.lock().unwrap().home.clone()
    }

    /// Reads a showing that has had its first screen; reading moves a
    /// picture the daemon has since caught up with back to its viewport.
    pub fn showing<T>(&self, session: SessionId, read: impl FnOnce(&mut Showing) -> T) -> Option<T> {
        let mut model = self.model.lock().unwrap();
        model.showings.get_mut(&session).filter(|s| s.replica.generation > 0).map(read)
    }

    /// Stops showing a session.
    pub fn detach(&self, session: SessionId) {
        self.model.lock().unwrap().showings.remove(&session);
        self.send(Call::Detach { session });
    }

    /// The showing changed size — rotation, the keyboard, a pinch (MB7):
    /// the pty takes the phone's size (MB3).
    pub fn resize(&self, session: SessionId, cols: u16, rows: u16) {
        {
            let mut model = self.model.lock().unwrap();
            let Some(showing) = model.showings.get_mut(&session) else { return };
            if (showing.cols, showing.rows) == (cols, rows) {
                return;
            }
            showing.cols = cols;
            showing.rows = rows;
            // The full screen that answers comes with the new rows around it.
            showing.replica.overscan = overscan(rows);
        }
        self.send(Call::Resize { session, cols, rows, overscan: overscan(rows) });
    }

    /// A swipe over the showing, with the finger over the cell (`col`,
    /// `row`). The answer is where the picture is now, or `None` when the
    /// swipe went to the program as the wheel; `incarnation` is the
    /// session's process the wheel is for.
    pub fn swipe(&self, session: SessionId, incarnation: Option<u32>, rows: f32, col: u16, row: u16) -> Option<View> {
        let swipe = self.model.lock().unwrap().showings.get_mut(&session)?.swipe(rows);
        match swipe {
            Swipe::Moved(view, ask) => {
                if let Some(to) = ask {
                    self.send(Call::Scroll { session, to });
                }
                Some(view)
            }
            Swipe::Wheel(presses) => {
                let button = if presses < 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
                for _ in 0..presses.unsigned_abs() {
                    // The engine wants pixels and the cell they are measured
                    // in; a cell of one by one makes the finger's cell the
                    // pixel.
                    self.input(
                        session,
                        incarnation,
                        InputEvent::Mouse(MouseInput {
                            kind: MouseKind::Press,
                            button,
                            mods: 0,
                            x: col as f32 + 0.5,
                            y: row as f32 + 0.5,
                            cell_width: 1.0,
                            cell_height: 1.0,
                        }),
                    );
                }
                None
            }
        }
    }

    /// Input to the session's current process; nothing without the
    /// process's incarnation or a connection (PR12).
    pub fn input(&self, session: SessionId, incarnation: Option<u32>, event: InputEvent) {
        if let (Some(client), Some(incarnation)) = (self.client(), incarnation) {
            client.input(session, incarnation, event);
        }
    }

    /// A selection made, grown or cleared by `change`, answered with where
    /// it now is: first and last cell, inclusive.
    pub fn select(&self, session: SessionId, change: impl FnOnce(&mut Showing)) -> Option<(Pos, Pos)> {
        self.showing(session, |showing| {
            change(showing);
            showing.selection.as_ref().filter(|s| !s.is_empty()).map(molf_client::selection::Selection::range)
        })?
    }

    pub fn select_word(&self, session: SessionId, at: Pos, side: Side) -> Option<(Pos, Pos)> {
        self.select(session, |showing| showing.select_word(at, side))
    }

    pub fn select_extend(&self, session: SessionId, to: Pos, side: Side) -> Option<(Pos, Pos)> {
        self.select(session, |showing| showing.select_extend(to, side))
    }

    /// Copy, first half: the selection ends, and what reading it needs is
    /// kept — taken at once, under the lock, so that nothing the view
    /// draws next can bring it back.
    pub fn take_selection(&self, session: SessionId, incarnation: Option<u32>) -> Option<SelectionRead> {
        let mut model = self.model.lock().unwrap();
        let showing = model.showings.get_mut(&session)?;
        let here = showing.selected_here();
        let selection = showing.selection.take().filter(|s| !s.is_empty())?;
        let (start, end) = selection.range();
        Some(SelectionRead { start, end, revision: showing.replica.screen.history_revision, incarnation, here })
    }

    /// Copy, second half: the text, read by the daemon — soft-wrapped rows
    /// come back as the one line they are, and rows the phone never held
    /// are there (T6). Blocks for the answer. Without a connection, the rows
    /// the phone held are the text; a history renumbered since is `Err`
    /// with the notice — nothing is copied rather than other text.
    /// The connection is handed in, taken out of the link beforehand: the
    /// answer is waited for with no lock of the core held.
    pub fn read_selection(
        client: Option<Arc<Client>>,
        session: SessionId,
        read: SelectionRead,
    ) -> Result<String, Notice> {
        let SelectionRead { start, end, revision, incarnation, here } = read;
        let (Some(client), Some(incarnation)) = (client, incarnation) else {
            return here.ok_or(Notice::CopyFailed);
        };
        let call = Call::ReadSelection {
            session,
            incarnation,
            history_revision: revision,
            start: (start.row, start.col),
            end: (end.row, end.col),
        };
        match client.call_blocking(call, ANSWER) {
            CallResult::Text { text } => Ok(text),
            CallResult::Error(error) if error.code == molf_proto::ErrorCode::Stale => Err(Notice::SelectionMoved),
            CallResult::Error(error) => {
                tracing::warn!(session = session.0, "selection not read: {error}");
                here.ok_or(Notice::refused(&error, Notice::CopyFailed))
            }
            _ => here.ok_or(Notice::CopyFailed),
        }
    }

    /// The finger is off and no fling carries the picture: it comes to rest
    /// on a whole row.
    pub fn settle(&self, session: SessionId) -> Option<View> {
        let (view, ask) = self.model.lock().unwrap().showings.get_mut(&session)?.settle();
        if let Some(to) = ask {
            self.send(Call::Scroll { session, to });
        }
        Some(view)
    }
}

/// `Attach` for a showing, answered to the computer's thread with the try it
/// was asked in.
fn attach(
    model: &Mutex<ComputerModel>,
    to_worker: &Sender<Msg>,
    client: &Client,
    attempt: Attempt,
    session: SessionId,
) {
    let (cols, rows) = {
        let mut model = model.lock().unwrap();
        let Some(showing) = model.showings.get_mut(&session) else { return };
        showing.attaching = true;
        showing.detached = false;
        (showing.cols, showing.rows)
    };
    let to_worker = to_worker.clone();
    client.request_with(
        Call::Attach {
            session,
            cols,
            rows,
            // The pace is the link's: each screen waits for the ack of the
            // last (MB8, D144).
            interval_ms: None,
            observer: false,
            overscan: overscan(rows),
        },
        move |result| {
            let _ = to_worker.send(Msg::Attached(attempt, session, result));
        },
    );
}

/// A wait the line asked for: one of every line's, or the end of a trip's
/// grace (D126).
enum Due {
    Line(Timer),
    Grace(u64),
}

struct Worker {
    fingerprint: Fingerprint,
    computer: String,
    addrs: Vec<SocketAddr>,
    identity: Identity,
    inner: Arc<Inner>,
    model: Arc<Mutex<ComputerModel>>,
    inbox: Receiver<Msg>,
    to_self: Sender<Msg>,
    /// The waits the line asked for, by when they are due.
    timers: Vec<(Instant, Due)>,
}

impl Worker {
    fn run(mut self) {
        loop {
            let next = self.timers.iter().map(|(at, _)| *at).min();
            let msg = match next {
                Some(at) => self.inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => self.inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match msg {
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(msg) => self.take(msg),
                Err(RecvTimeoutError::Timeout) => {}
            }
            // Every pass, not only on a quiet inbox: a busy agent's updates
            // would hold back the grace or a retry for as long as they come.
            let now = Instant::now();
            let (due, later): (Vec<_>, Vec<_>) = self.timers.drain(..).partition(|(at, _)| *at <= now);
            self.timers = later;
            for (_, due) in due {
                self.line(match due {
                    Due::Line(timer) => common::Event::Fired(timer, SystemTime::now()).into(),
                    Due::Grace(trip) => Event::GraceOver(trip),
                });
            }
        }
        self.model.lock().unwrap().client = None;
        self.inner.online(&self.computer, false);
    }

    fn take(&mut self, msg: Msg) {
        let current = |model: &Mutex<ComputerModel>, attempt| model.lock().unwrap().line.current(attempt);
        match msg {
            Msg::Line(event) => self.line(event),
            Msg::Reached(attempt, connection) if current(&self.model, attempt) => self.reached(attempt, *connection),
            Msg::Client(attempt, ClientEvent::Update(update)) if current(&self.model, attempt) => {
                self.update(attempt, *update)
            }
            Msg::Client(attempt, ClientEvent::Closed { intended }) if current(&self.model, attempt) => {
                tracing::info!(computer = %self.fingerprint.short(), "connection lost");
                self.model.lock().unwrap().client = None;
                self.line(common::Event::Closed { attempt, intended, at: SystemTime::now() }.into());
            }
            Msg::Synced(attempt, result) if current(&self.model, attempt) => self.synced(attempt, result),
            Msg::Attached(attempt, session, result) if current(&self.model, attempt) => self.attached(session, result),
            // News of a try that is over says nothing about the one now.
            Msg::Reached(..) | Msg::Client(..) | Msg::Synced(..) | Msg::Attached(..) | Msg::Stop => {}
        }
    }

    /// An event of the line, and what its core says to do.
    fn line(&mut self, event: Event) {
        let (before, effects, after) = {
            let mut model = self.model.lock().unwrap();
            let shown = |line: &molf_core::line::Line| ComputerStatus::from(molf_core::status::of(line, true));
            let before = shown(&model.line);
            let effects = model.line.apply(event);
            (before, effects, shown(&model.line))
        };
        for effect in effects {
            self.carry_out(effect);
        }
        // What the phone shows of the computer moved — a state, or a try begun
        // or over.
        if before != after {
            self.inner.listener.computers_changed();
        }
    }

    fn carry_out(&mut self, effect: Effect) {
        match effect {
            // Never `replace`: that is the window's word to a daemon of
            // another build (D204), which the phone does not reach.
            Effect::Line(common::Effect::Connect { attempt, .. }) => self.connect(attempt),
            Effect::Line(common::Effect::Schedule(timer, wait)) => {
                self.timers.push((Instant::now() + wait, Due::Line(timer)))
            }
            Effect::Line(common::Effect::Disconnect) => self.model.lock().unwrap().client = None,
            Effect::Line(common::Effect::Subscribe(attempt)) => {
                let Some(client) = self.model.lock().unwrap().client.clone() else { return };
                // Answered through the connection's own order: nothing that
                // follows the snapshot is taken in before it.
                let to_self = self.to_self.clone();
                client.request_with(Call::Subscribe, move |result| {
                    let _ = to_self.send(Msg::Synced(attempt, result));
                });
            }
            Effect::Ping(attempt) => {
                let Some(client) = self.model.lock().unwrap().client.clone() else { return };
                // A half-open socket on Android says it is open and is not
                // (MB7, orca's issue 5049): the answer is what proves it.
                let to_self = self.to_self.clone();
                let _ = std::thread::Builder::new().name("ping".into()).spawn(move || {
                    let alive = !matches!(client.call_blocking(Call::ConnectionStats, PING_WAIT), CallResult::Error(_));
                    let _ = to_self.send(Msg::Line(Event::Pinged(attempt, alive)));
                });
            }
            Effect::Line(common::Effect::Changed) => {
                let online = self.model.lock().unwrap().line.connected();
                self.inner.online(&self.computer, online);
            }
            Effect::Resume { whole } => self.resume(whole),
            Effect::Detach => self.detach(),
            Effect::Grace(trip, wait) => self.timers.push((Instant::now() + wait, Due::Grace(trip))),
        }
    }

    /// Try `attempt`, off this thread: the handshakes block, and the line
    /// may give up on the try meanwhile.
    fn connect(&self, attempt: Attempt) {
        let (addrs, identity, fingerprint, to_self) =
            (self.addrs.clone(), self.identity.clone(), self.fingerprint, self.to_self.clone());
        let name = format!("molf-android/{} {}", env!("CARGO_PKG_VERSION"), self.inner.device_name);
        let _ = std::thread::Builder::new().name(format!("try {}", fingerprint.short())).spawn(move || {
            let outcome = molf_tls::client_config(&identity, fingerprint)
                .map_err(|e| Failure::Unreachable(e.to_string()))
                .and_then(|config| connect_first(&addrs, config, &name));
            let msg = match outcome {
                Ok(connection) => Msg::Reached(attempt, Box::new(connection)),
                Err(failure) => {
                    tracing::info!(computer = %fingerprint.short(), "not reached: {failure}");
                    Msg::Line(common::Event::Failed(attempt, failure, SystemTime::now()).into())
                }
            };
            let _ = to_self.send(msg);
        });
    }

    /// Try `attempt` made a connection: its client starts, and the line
    /// hears it.
    fn reached(
        &mut self,
        attempt: Attempt,
        (framed, hello): (molf_proto::Framed<molf_tls::ClientStream>, molf_proto::ServerHello),
    ) {
        let events = self.to_self.clone();
        let machine = hello.machine.clone();
        let client = match Client::start(
            framed,
            hello,
            Box::new(move |event| {
                let _ = events.send(Msg::Client(attempt, event));
            }),
        ) {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!("connection thread did not start: {error}");
                return self.line(
                    common::Event::Failed(attempt, Failure::Daemon(error.to_string()), SystemTime::now()).into(),
                );
            }
        };
        let name = Some(machine.name).filter(|name| !name.is_empty());
        {
            let mut model = self.model.lock().unwrap();
            model.client = Some(client);
            model.home = machine.home.map(|home| home.0);
            model.name = name.clone();
        }
        if let Some(name) = name {
            self.inner.named(&self.computer, &name);
        }
        self.line(common::Event::Reached(attempt).into());
    }

    /// The daemon's state came (D259): the list into the core, the showings
    /// of sessions the daemon no longer has are over, and the rest is taken
    /// as a change would be.
    fn synced(&mut self, attempt: Attempt, result: CallResult) {
        let synced = match result {
            CallResult::State(state) => {
                let sessions = &state.sessions;
                tracing::info!(computer = %self.fingerprint.short(), sessions = sessions.len(), "state received");
                self.model.lock().unwrap().showings.retain(|id, _| sessions.iter().any(|s| s.id == *id));
                self.take_state(StateChange {
                    problems: None,
                    voice: Some(state.voice),
                    name: Some(state.name.clone()),
                    extra_keys: state.extra_keys.clone(),
                });
                self.inner.synced(&self.computer, state);
                Ok(())
            }
            CallResult::Error(error) => Err(Some(error)),
            _ => Err(None),
        };
        self.line(common::Event::Synced(attempt, synced, SystemTime::now()).into());
    }

    /// What the phone shows of its daemon besides the list. The problems
    /// are the window's to show.
    fn take_state(&mut self, change: StateChange) {
        if let Some(name) = change.name.filter(|name| !name.is_empty()) {
            self.inner.named(&self.computer, &name);
            self.model.lock().unwrap().name = Some(name);
            self.inner.listener.computers_changed();
        }
        if change.voice.is_none() && change.extra_keys.is_none() {
            return;
        }
        {
            let mut model = self.model.lock().unwrap();
            if let Some(voice) = change.voice {
                model.voice = voice;
            }
            if let Some(rows) = change.extra_keys {
                model.extra_keys = Some(rows);
            }
        }
        self.inner.listener.settings_changed(self.computer.clone());
    }

    /// Every screen the phone was looking at, again and whole: all of them
    /// on a new connection, the ones let go for the background on a return.
    fn resume(&self, whole: bool) {
        let (client, attempt, sessions) = {
            let model = self.model.lock().unwrap();
            let sessions: Vec<SessionId> =
                model.showings.iter().filter(|(_, s)| whole || s.detached).map(|(id, _)| *id).collect();
            (model.client.clone(), model.line.attempt(), sessions)
        };
        let Some(client) = client else { return };
        for session in sessions {
            attach(&self.model, &self.to_self, &client, attempt, session);
        }
    }

    /// The showings let go for the background (MB7): the daemon stops
    /// sending screens; the copies stay for the return.
    fn detach(&self) {
        let (client, sessions) = {
            let mut model = self.model.lock().unwrap();
            let sessions: Vec<SessionId> = model
                .showings
                .iter_mut()
                .filter(|(_, s)| !s.detached)
                .map(|(id, s)| {
                    s.detached = true;
                    *id
                })
                .collect();
            (model.serving(), sessions)
        };
        if let Some(client) = client {
            for session in sessions {
                client.send(Call::Detach { session });
            }
        }
    }

    fn update(&mut self, attempt: Attempt, update: Update) {
        match update {
            Update::Screen { delta } => {
                let outcome = {
                    let mut model = self.model.lock().unwrap();
                    let Some(showing) = model.showings.get_mut(&delta.session) else {
                        tracing::debug!(session = delta.session.0, "a screen of a session not shown");
                        return;
                    };
                    if showing.attaching {
                        tracing::debug!(session = delta.session.0, "a screen while attaching, dropped");
                        return;
                    }
                    let revision = showing.replica.screen.history_revision;
                    match showing.replica.apply(&delta) {
                        Ok(changes) => {
                            showing.keep_selection(revision, |first, last| changes.touches(first, last));
                            Ok(())
                        }
                        Err(_) => Err(()),
                    }
                };
                match outcome {
                    Ok(()) => self.inner.listener.screen_changed(self.computer.clone(), delta.session.0),
                    // Out of step: a full screen is the way back (PR3).
                    Err(()) => {
                        tracing::info!(session = delta.session.0, "screen out of step, attaching again");
                        let client = self.model.lock().unwrap().client.clone();
                        if let Some(client) = client {
                            attach(&self.model, &self.to_self, &client, attempt, delta.session);
                        }
                    }
                }
            }
            Update::StateChanged(change) => self.take_state(change),
            Update::InputRejected { session, error, .. } => {
                tracing::warn!(session = session.0, "input rejected: {error}");
                self.inner.listener.notice(self.computer.clone(), Notice::refused(&error, Notice::InputRejected));
            }
            update @ (Update::SessionAdded { .. }
            | Update::SessionChanged { .. }
            | Update::SessionRemoved { .. }
            | Update::Meta(_)) => {
                if let Update::SessionRemoved { session } = &update {
                    self.model.lock().unwrap().showings.remove(session);
                }
                self.inner.updated(&self.computer, update);
            }
            Update::DevicePaired { .. }
            | Update::PairingClosed { .. }
            | Update::OpenWindow { .. }
            | Update::Clipboard { .. }
            | Update::DaemonSettings(_)
            // The daemon stopping on purpose is the window's switch (D105);
            // to the phone its close says it, and the line tries for the
            // next one.
            | Update::ShuttingDown => {}
        }
    }

    fn attached(&self, session: SessionId, result: CallResult) {
        tracing::info!(session = session.0, ok = matches!(result, CallResult::Screen { .. }), "attached");
        {
            let mut model = self.model.lock().unwrap();
            let Some(showing) = model.showings.get_mut(&session) else { return };
            showing.attaching = false;
            match result {
                CallResult::Screen { screen } => {
                    let old = std::mem::replace(
                        &mut showing.replica,
                        ScreenReplica { overscan: overscan(showing.rows), ..ScreenReplica::default() },
                    );
                    let _ = showing.replica.apply(&screen);
                    // A full screen again — the return from the background,
                    // a copy out of step — keeps a selection whose rows it
                    // brought back as they were.
                    let replica = &showing.replica;
                    let touched =
                        |first: u64, last: u64| (first..=last).any(|row| old.line_at(row) != replica.line_at(row));
                    let differs = showing.selection.as_ref().is_some_and(|s| {
                        let (first, last) = s.rows();
                        touched(first, last)
                    });
                    showing.keep_selection(old.screen.history_revision, |_, _| differs);
                }
                other => {
                    tracing::warn!(session = session.0, ?other, "attach refused");
                    model.showings.remove(&session);
                    drop(model);
                    self.inner.listener.notice(self.computer.clone(), Notice::NoSuchSession);
                    return;
                }
            }
        }
        self.inner.listener.screen_changed(self.computer.clone(), session.0);
    }
}

/// Every address at once; the first handshake wins (MB4). Blocks up to
/// `CONNECT_TIMEOUT`. A daemon that answered and refused the phone's
/// certificate on any address is the answer when none let it in (D250).
pub fn connect_first(
    addrs: &[SocketAddr],
    config: Arc<rustls::ClientConfig>,
    client: &str,
) -> Result<(molf_proto::Framed<molf_tls::ClientStream>, molf_proto::ServerHello), Failure> {
    if addrs.is_empty() {
        return Err(Failure::Unreachable("no address".into()));
    }
    let (tx, rx) = channel();
    for addr in addrs {
        let (tx, config, client, addr) = (tx.clone(), config.clone(), client.to_string(), *addr);
        std::thread::Builder::new()
            .name(format!("connect {addr}"))
            .spawn(move || {
                let result = molf_client::connect_tls(addr, config, Encoding::MessagePack, &client, CONNECT_TIMEOUT);
                let _ = tx.send((addr, result));
            })
            .expect("connect thread");
    }
    drop(tx);
    let mut failure = Failure::Unreachable("no address answered".into());
    while let Ok((addr, result)) = rx.recv() {
        match result {
            Ok(connected) => {
                tracing::info!(%addr, "connected");
                return Ok(connected);
            }
            Err(ProtocolError::NotLetIn(alert)) => failure = Failure::NotLetIn(format!("{addr}: {alert}")),
            Err(error) if !matches!(failure, Failure::NotLetIn(_)) => {
                failure = Failure::Unreachable(format!("{addr}: {error}"))
            }
            Err(_) => {}
        }
    }
    Err(failure)
}
