//! One paired daemon, as the phone carries out its link (MB2, MB7): the
//! connection, the screens the phone looks at, and a thread that turns
//! whatever happened — a try's outcome, the daemon's news, a timer — into
//! events of the link's core (`molf_core::link`) and the list's
//! (`molf_core::sessions`, `molf_core::attention`), and does what they
//! answer. The thread waits; it decides nothing: when to try, when to give
//! up, what to do on the return from the background is the core's, the
//! same as the window's (D238, D249).
//!
//! Every address of the host is tried at once and the first handshake
//! wins. A new connection voids every screen held: each showing is
//! attached again for a full screen.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant, SystemTime},
};

use molf_client::{Client, Event as ClientEvent, ScreenReplica, View, overscan, selection::Side};
use molf_core::link::{
    self as common, Attempt, Failure, Policy, Timer,
    phone::{Effect, Event},
};
use molf_proto::{
    Call, CallResult, Encoding, ExtraKey, InputEvent, MouseButton, MouseInput, MouseKind, Pos, ProtocolError,
    SessionId, StateChange, Update,
};
use molf_tls::{Fingerprint, Identity};
use parking_lot::Mutex;

use crate::{
    api::Inner,
    showing::{SelectionRead, Showing, Swipe},
    types::{HostStatus, Notice},
};

/// How long one address gets to answer: connect and both handshakes.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a call the phone waits for may take.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a ping on return may take before the connection is remade.
const PING_WAIT: Duration = Duration::from_secs(3);
/// How long connections outlive the app's trip to the background (D126).
pub const BACKGROUND_GRACE: Duration = Duration::from_secs(30);

/// The phone's link (D238, MB7): a lost connection is made again at once —
/// on a phone it is mostly a change of network, or a socket Android cut —
/// a host out of reach is tried at every client's pace, a daemon stopped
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

/// What the interface reads of a host, under one lock: its link, the
/// connection, what its daemon said of itself, and the screens shown.
pub(crate) struct HostModel {
    pub(crate) link: molf_core::link::phone::Link,
    /// The connection of the latest try that reached the daemon.
    client: Option<Arc<Client>>,
    extra_keys: Option<Vec<Vec<ExtraKey>>>,
    /// The host's Claude Code accounts as its daemon last said (D340);
    /// `None` before it has, or from a daemon that tells phones none.
    accounts: Option<molf_proto::Accounts>,
    /// Its Codex accounts, likewise (D370).
    codex_accounts: Option<molf_proto::Accounts>,
    /// Voice input on at the host (V8): off until the daemon says.
    voice: bool,
    /// The daemon's home, what session folders are shown from.
    pub(crate) home: Option<std::path::PathBuf>,
    /// What the host calls itself, as its hello or its state last said
    /// (D218).
    name: Option<String>,
    showings: HashMap<SessionId, Showing>,
    /// The chats shown (D292), each with whether it was let go for the
    /// background.
    chats: HashMap<SessionId, Chat>,
}

/// A chat the phone shows: its copy, and whether the daemon was told to
/// stop sending it for the background (MB7).
#[derive(Default)]
pub(crate) struct Chat {
    store: molf_core::chat::ChatStore,
    detached: bool,
}

impl HostModel {
    /// The connection, while the link serves: calls wait for the list.
    fn serving(&self) -> Option<Arc<Client>> {
        self.client.clone().filter(|_| self.link.connected())
    }
}

/// What reaches the host's thread.
pub(crate) enum Msg {
    Link(Event),
    /// Try `.0` made a connection.
    Reached(Attempt, Box<(molf_proto::Framed<molf_tls::ClientStream>, molf_proto::ServerHello)>),
    /// From the connection of try `.0`.
    Client(Attempt, ClientEvent),
    /// The answer to `Subscribe` on the connection of try `.0`.
    Synced(Attempt, CallResult),
    Attached(Attempt, SessionId, CallResult),
    /// The answer to the `Submit` of a chat's message `.1`.
    ChatSent(SessionId, u64, CallResult),
    /// The answer to a text line's `Submit`, or a question's answer.
    Answered(CallResult),
    Stop,
}

/// A host's thread and what it holds.
pub struct HostLink {
    model: Arc<Mutex<HostModel>>,
    to_worker: Sender<Msg>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HostLink {
    /// The link starts trying at once.
    pub(crate) fn start(
        fingerprint: Fingerprint,
        addrs: Vec<SocketAddr>,
        identity: Identity,
        inner: Arc<Inner>,
    ) -> Self {
        let model = Arc::new(Mutex::new(HostModel {
            link: molf_core::link::phone::Link::new(policy()),
            client: None,
            extra_keys: None,
            accounts: None,
            codex_accounts: None,
            voice: false,
            home: None,
            name: None,
            showings: HashMap::new(),
            chats: HashMap::new(),
        }));
        let (to_worker, inbox) = channel();
        let _ = to_worker.send(Msg::Link(common::Event::Start.into()));
        let worker = Worker {
            fingerprint,
            host: fingerprint.to_string(),
            addrs,
            identity,
            inner,
            model: model.clone(),
            inbox,
            to_self: to_worker.clone(),
            timers: Vec::new(),
        };
        let thread = std::thread::Builder::new()
            .name(format!("host {}", fingerprint.short()))
            .spawn(move || worker.run())
            .expect("host thread");
        Self { model, to_worker, thread: Some(thread) }
    }

    /// An event of the link: the app went away or came back, the network
    /// changed, the person tapped.
    pub(crate) fn tell(&self, event: Event) {
        let _ = self.to_worker.send(Msg::Link(event));
    }

    /// Ends the connection and the thread. Blocks until the thread is gone:
    /// the model is not touched after this returns.
    pub fn stop(mut self) {
        let _ = self.to_worker.send(Msg::Link(common::Event::Leaving.into()));
        let _ = self.to_worker.send(Msg::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// How the host stands, as the core decides it for every client
    /// (D254, D260).
    pub fn status(&self) -> HostStatus {
        // Listed or not is the window's foot; the phone has none.
        molf_core::status::of(&self.model.lock().link, true).into()
    }

    /// Asks for the screen of `session` at this size: a new showing, or a
    /// full screen again for one that fell out of step.
    pub fn attach(&self, session: SessionId, cols: u16, rows: u16) {
        let mut model = self.model.lock();
        let showing = model.showings.entry(session).or_insert_with(|| Showing::new(cols, rows));
        showing.cols = cols;
        showing.rows = rows;
        let (Some(client), attempt) = (model.serving(), model.link.attempt()) else {
            // Attached with the rest once the link serves.
            if let Some(showing) = model.showings.get_mut(&session) {
                showing.detached = false;
            }
            return;
        };
        drop(model);
        attach(&self.model, &self.to_worker, &client, attempt, session);
    }

    /// The live connection, while the link serves. Handed out for a call
    /// that waits (spawn, dictation): the caller waits for the answer after
    /// letting go of `links`, never under it.
    pub fn client(&self) -> Option<Arc<Client>> {
        self.model.lock().serving()
    }

    /// A call whose answer nobody waits for; dropped without a connection.
    pub fn send(&self, call: Call) {
        if let Some(client) = self.client() {
            client.send(call);
        }
    }

    pub fn extra_keys(&self) -> Option<Vec<Vec<ExtraKey>>> {
        self.model.lock().extra_keys.clone()
    }

    pub fn accounts(&self, provider: molf_proto::Provider) -> Option<molf_proto::Accounts> {
        let model = self.model.lock();
        match provider {
            molf_proto::Provider::Claude => model.accounts.clone(),
            molf_proto::Provider::Codex => model.codex_accounts.clone(),
        }
    }

    /// This host as the rule of who carries out a service sees it
    /// (`molf_core::provider`), under `key`: on the link when there is a
    /// client to ask, voice as its daemon last said.
    pub fn candidate<K>(&self, key: K) -> molf_core::provider::Candidate<K> {
        let voice = self.model.lock().voice;
        molf_core::provider::Candidate { key, connected: self.client().is_some(), voice }
    }

    /// The host's own name, once its daemon has said it (D218).
    pub fn name(&self) -> Option<String> {
        self.model.lock().name.clone()
    }

    /// The daemon's home, what session folders are shown from.
    pub fn home(&self) -> Option<std::path::PathBuf> {
        self.model.lock().home.clone()
    }

    /// Reads a showing that has had its first screen; reading moves a
    /// picture the daemon has since caught up with back to its viewport.
    pub fn showing<T>(&self, session: SessionId, read: impl FnOnce(&mut Showing) -> T) -> Option<T> {
        let mut model = self.model.lock();
        model.showings.get_mut(&session).filter(|s| s.replica.generation > 0).map(read)
    }

    /// Shows a session's chat: the daemon sends the conversation and every
    /// change (D292).
    pub fn chat_attach(&self, session: SessionId) {
        let client = {
            let mut model = self.model.lock();
            let chat = model.chats.entry(session).or_default();
            chat.detached = false;
            chat.store.reattached();
            model.serving()
        };
        // Without a connection, attached with the rest once the link serves.
        if let Some(client) = client {
            client.send(Call::ChatAttach { session });
        }
    }

    pub fn chat_detach(&self, session: SessionId) {
        self.model.lock().chats.remove(&session);
        self.send(Call::ChatDetach { session });
    }

    pub fn chat<T>(&self, session: SessionId, read: impl FnOnce(&molf_core::chat::ChatStore) -> T) -> Option<T> {
        self.model.lock().chats.get(&session).map(|chat| read(&chat.store))
    }

    /// A message of the chat's, pending at once and sent whole (D291) —
    /// `shown` in the chat, `text` with `attachments` pasted into the agent
    /// (D365); its answer comes to the host's thread, which says what
    /// became of it.
    pub fn chat_send(
        &self,
        session: SessionId,
        incarnation: Option<u32>,
        shown: String,
        text: String,
        attachments: Vec<molf_proto::Attachment>,
    ) -> Option<u64> {
        let (id, client) = {
            let mut model = self.model.lock();
            let id = model.chats.get_mut(&session)?.store.send(shown);
            (id, model.serving())
        };
        self.submit_chat(client, session, incarnation, id, text, attachments);
        Some(id)
    }

    /// Send again (D448): a message the agent did not take has Enter
    /// pressed on what its input holds — a `Submit` with no text, answered
    /// as the message's own — before it is typed anew; a refused one, or
    /// one that Enter did not take, goes as a new message. The id it goes
    /// by now.
    pub fn chat_retry(&self, session: SessionId, incarnation: Option<u32>, id: u64) -> Option<u64> {
        let (again, client) = {
            let mut model = self.model.lock();
            let again = model.chats.get_mut(&session)?.store.again(id)?;
            (again, model.serving())
        };
        match again {
            molf_core::chat::Again::Enter => {
                self.submit_chat(client, session, incarnation, id, String::new(), Vec::new());
                Some(id)
            }
            molf_core::chat::Again::Anew(text) => {
                self.chat_forget(session, id);
                self.chat_send(session, incarnation, text.clone(), text, Vec::new())
            }
        }
    }

    /// The chat's message `id` to the daemon; its answer, or "not
    /// connected", to the host's thread.
    fn submit_chat(
        &self,
        client: Option<Arc<Client>>,
        session: SessionId,
        incarnation: Option<u32>,
        id: u64,
        text: String,
        attachments: Vec<molf_proto::Attachment>,
    ) {
        let to_worker = self.to_worker.clone();
        match (client, incarnation) {
            (Some(client), Some(incarnation)) => {
                client.request_with(Call::Submit { session, incarnation, text, attachments }, move |result| {
                    let _ = to_worker.send(Msg::ChatSent(session, id, result));
                })
            }
            _ => {
                let refused = CallResult::Error(molf_proto::CallError::failed("not connected"));
                let _ = to_worker.send(Msg::ChatSent(session, id, refused));
            }
        }
    }

    pub fn chat_forget(&self, session: SessionId, id: u64) {
        if let Some(chat) = self.model.lock().chats.get_mut(&session) {
            chat.store.forget(id);
        }
    }

    /// The answer to a permission question (D293).
    pub fn chat_answer(&self, session: SessionId, ask: String, allow: bool) {
        self.answered(Call::ChatAnswer { session, ask, allow });
    }

    /// The text line, sent whole (D291).
    pub fn submit(&self, session: SessionId, incarnation: Option<u32>, text: String) {
        if let Some(incarnation) = incarnation {
            self.answered(Call::Submit { session, incarnation, text, attachments: Vec::new() });
        }
    }

    /// A call whose refusal is told to the person.
    fn answered(&self, call: Call) {
        let Some(client) = self.client() else { return };
        let to_worker = self.to_worker.clone();
        client.request_with(call, move |result| {
            let _ = to_worker.send(Msg::Answered(result));
        });
    }

    /// Stops showing a session.
    pub fn detach(&self, session: SessionId) {
        self.model.lock().showings.remove(&session);
        self.send(Call::Detach { session });
    }

    /// The showing changed size — rotation, the keyboard, a pinch (MB7):
    /// the pty takes the phone's size (MB3).
    pub fn resize(&self, session: SessionId, cols: u16, rows: u16) {
        {
            let mut model = self.model.lock();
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
        let swipe = self.model.lock().showings.get_mut(&session)?.swipe(rows);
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
        let mut model = self.model.lock();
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
        let (view, ask) = self.model.lock().showings.get_mut(&session)?.settle();
        if let Some(to) = ask {
            self.send(Call::Scroll { session, to });
        }
        Some(view)
    }
}

/// `Attach` for a showing, answered to the host's thread with the try it
/// was asked in.
fn attach(model: &Mutex<HostModel>, to_worker: &Sender<Msg>, client: &Client, attempt: Attempt, session: SessionId) {
    let (cols, rows) = {
        let mut model = model.lock();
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

/// A wait the link asked for: one of every link's, or the end of a trip's
/// grace (D126); or the deadline of a chat's delivered message (D448).
enum Due {
    Link(Timer),
    Grace(u64),
    Chat,
}

/// One look at the chats against their agents at `now` (D448): each told
/// what its session's agent does — nothing while the link does not serve
/// or the chat is let go for the background, as the conversation could not
/// show a message meanwhile — and its messages whose time at an idle prompt
/// ran out said not taken. The chats that changed, and the next deadline.
fn follow(
    chats: &mut HashMap<SessionId, Chat>,
    states: &[(SessionId, Option<molf_proto::AgentState>)],
    serving: bool,
    now: Instant,
) -> (Vec<SessionId>, Option<Instant>) {
    let mut expired = Vec::new();
    let mut next: Option<Instant> = None;
    for (session, state) in states {
        let Some(chat) = chats.get_mut(session) else { continue };
        let heard = serving && !chat.detached;
        chat.store.agent(state.filter(|_| heard), now);
        if chat.store.expire(now) {
            expired.push(*session);
        }
        next = next.into_iter().chain(chat.store.deadline()).min();
    }
    (expired, next)
}

/// The chats' one timer, at `next`, in place of the one before.
fn rearm(timers: &mut Vec<(Instant, Due)>, next: Option<Instant>) {
    timers.retain(|(_, due)| !matches!(due, Due::Chat));
    if let Some(at) = next {
        timers.push((at, Due::Chat));
    }
}

struct Worker {
    fingerprint: Fingerprint,
    host: String,
    addrs: Vec<SocketAddr>,
    identity: Identity,
    inner: Arc<Inner>,
    model: Arc<Mutex<HostModel>>,
    inbox: Receiver<Msg>,
    to_self: Sender<Msg>,
    /// The waits the link asked for, by when they are due.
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
                match due {
                    Due::Link(timer) => self.link(common::Event::Fired(timer, SystemTime::now()).into()),
                    Due::Grace(trip) => self.link(Event::GraceOver(trip)),
                    Due::Chat => self.follow_chats(now),
                }
            }
        }
        self.model.lock().client = None;
        self.inner.online(&self.host, false);
    }

    fn take(&mut self, msg: Msg) {
        let current = |model: &Mutex<HostModel>, attempt| model.lock().link.current(attempt);
        match msg {
            Msg::Link(event) => self.link(event),
            Msg::Reached(attempt, connection) if current(&self.model, attempt) => self.reached(attempt, *connection),
            Msg::Client(attempt, ClientEvent::Update(update)) if current(&self.model, attempt) => {
                self.update(attempt, *update)
            }
            Msg::Client(attempt, ClientEvent::Closed { intended }) if current(&self.model, attempt) => {
                tracing::info!(host = %self.fingerprint.short(), "connection lost");
                self.model.lock().client = None;
                // No echo comes over a lost link: the chats stop counting.
                self.follow_chats(Instant::now());
                self.link(common::Event::Closed { attempt, intended, at: SystemTime::now() }.into());
            }
            Msg::Synced(attempt, result) if current(&self.model, attempt) => self.synced(attempt, result),
            Msg::Attached(attempt, session, result) if current(&self.model, attempt) => self.attached(session, result),
            Msg::ChatSent(session, id, result) => self.chat_sent(session, id, result, Instant::now()),
            Msg::Answered(CallResult::Error(error)) => {
                tracing::info!("refused: {error}");
                self.inner.listener.notice(self.host.clone(), Notice::refused(&error, Notice::InputRejected));
            }
            Msg::Answered(_) => {}
            // News of a try that is over says nothing about the one now.
            Msg::Reached(..) | Msg::Client(..) | Msg::Synced(..) | Msg::Attached(..) | Msg::Stop => {}
        }
    }

    /// What the daemon answered to the chat's message `id`, at `now`.
    fn chat_sent(&mut self, session: SessionId, id: u64, result: CallResult, now: Instant) {
        {
            let mut model = self.model.lock();
            let Some(chat) = model.chats.get_mut(&session) else { return };
            match result {
                CallResult::Error(error) => {
                    tracing::info!(session = session.0, "chat message refused: {error}");
                    chat.store.refused(id);
                }
                _ => chat.store.delivered(id, now),
            }
        }
        self.follow_chats(now);
        self.inner.listener.chat_changed(self.host.clone(), session.0);
    }

    /// The chats' messages in the agent's input against their agent at
    /// `now` (D448), as the window does it (`follow`), and the next
    /// deadline waited for. The list and this host's model are never held
    /// together (`Inner::lists`).
    fn follow_chats(&mut self, now: Instant) {
        let sessions: Vec<SessionId> = self.model.lock().chats.keys().copied().collect();
        let states: Vec<(SessionId, Option<molf_proto::AgentState>)> = {
            let lists = self.inner.lists.lock();
            sessions
                .into_iter()
                .map(|session| {
                    let info = lists.sessions().get(&crate::api::Key::new(self.host.as_str(), session.0));
                    (session, info.and_then(|info| info.agent.as_ref()).map(|agent| agent.state))
                })
                .collect()
        };
        let (expired, next) = {
            let mut model = self.model.lock();
            let serving = model.serving().is_some();
            follow(&mut model.chats, &states, serving, now)
        };
        rearm(&mut self.timers, next);
        for session in expired {
            self.inner.listener.chat_changed(self.host.clone(), session.0);
        }
    }

    /// An event of the link, and what its core says to do.
    fn link(&mut self, event: Event) {
        let (before, effects, after) = {
            let mut model = self.model.lock();
            let shown = |link: &molf_core::link::Link| HostStatus::from(molf_core::status::of(link, true));
            let before = shown(&model.link);
            let effects = model.link.apply(event);
            (before, effects, shown(&model.link))
        };
        for effect in effects {
            self.carry_out(effect);
        }
        // What the phone shows of the host moved — a state, or a try begun
        // or over.
        if before != after {
            self.inner.listener.hosts_changed();
        }
    }

    fn carry_out(&mut self, effect: Effect) {
        match effect {
            // Never `replace`: that is the window's word to a daemon of
            // another build (D204), which the phone does not reach.
            Effect::Link(common::Effect::Connect { attempt, .. }) => self.connect(attempt),
            Effect::Link(common::Effect::Schedule(timer, wait)) => {
                self.timers.push((Instant::now() + wait, Due::Link(timer)))
            }
            Effect::Link(common::Effect::Disconnect) => self.model.lock().client = None,
            Effect::Link(common::Effect::Subscribe(attempt)) => {
                let Some(client) = self.model.lock().client.clone() else { return };
                // Ahead of anything spawned or typed from here: what a
                // program started from the phone hears its colours are (T11).
                client.send(Call::SetTheme(crate::types::THEME));
                // Answered through the connection's own order: nothing that
                // follows the snapshot is taken in before it.
                let to_self = self.to_self.clone();
                client.request_with(Call::Subscribe, move |result| {
                    let _ = to_self.send(Msg::Synced(attempt, result));
                });
            }
            Effect::Ping(attempt) => {
                let Some(client) = self.model.lock().client.clone() else { return };
                // A half-open socket on Android says it is open and is not
                // (MB7, orca's issue 5049): the answer is what proves it.
                let to_self = self.to_self.clone();
                let _ = std::thread::Builder::new().name("ping".into()).spawn(move || {
                    let alive = !matches!(client.call_blocking(Call::ConnectionStats, PING_WAIT), CallResult::Error(_));
                    let _ = to_self.send(Msg::Link(Event::Pinged(attempt, alive)));
                });
            }
            Effect::Link(common::Effect::Changed) => {
                let online = self.model.lock().link.connected();
                self.inner.online(&self.host, online);
                // The link serves or stops serving: the chats' clocks with it.
                self.follow_chats(Instant::now());
            }
            Effect::Resume { whole } => {
                self.resume(whole);
                self.follow_chats(Instant::now());
            }
            Effect::Detach => {
                self.detach();
                self.follow_chats(Instant::now());
            }
            Effect::Grace(trip, wait) => self.timers.push((Instant::now() + wait, Due::Grace(trip))),
        }
    }

    /// Try `attempt`, off this thread: the handshakes block, and the link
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
                    tracing::info!(host = %fingerprint.short(), "not reached: {failure}");
                    Msg::Link(common::Event::Failed(attempt, failure, SystemTime::now()).into())
                }
            };
            let _ = to_self.send(msg);
        });
    }

    /// Try `attempt` made a connection: its client starts, and the link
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
                return self.link(
                    common::Event::Failed(attempt, Failure::Daemon(error.to_string()), SystemTime::now()).into(),
                );
            }
        };
        let name = Some(machine.name).filter(|name| !name.is_empty());
        {
            let mut model = self.model.lock();
            model.client = Some(client);
            model.home = machine.home.map(|home| home.0);
            model.name = name.clone();
        }
        if let Some(name) = name {
            self.inner.named(&self.host, &name);
        }
        self.link(common::Event::Reached(attempt).into());
    }

    /// The daemon's state came (D259): the list into the core, the showings
    /// of sessions the daemon no longer has are over, and the rest is taken
    /// as a change would be.
    fn synced(&mut self, attempt: Attempt, result: CallResult) {
        let synced = match result {
            CallResult::State(state) => {
                let sessions = &state.sessions;
                tracing::info!(host = %self.fingerprint.short(), sessions = sessions.len(), "state received");
                {
                    let mut model = self.model.lock();
                    model.showings.retain(|id, _| sessions.iter().any(|s| s.id == *id));
                    model.chats.retain(|id, _| sessions.iter().any(|s| s.id == *id));
                }
                self.take_state(StateChange {
                    restarted: None,
                    problems: None,
                    voice: Some(state.voice),
                    name: Some(state.name.clone()),
                    extra_keys: state.extra_keys.clone(),
                    accounts: None,
                    integrations: None,
                    codex_accounts: None,
                });
                // Whole, unlike a change: a daemon from before D340 tells
                // phones none, and what an earlier connection held goes.
                self.take_accounts(molf_proto::Provider::Claude, state.accounts.clone());
                self.take_accounts(molf_proto::Provider::Codex, state.codex_accounts.clone());
                self.inner.synced(&self.host, state);
                self.follow_chats(Instant::now());
                Ok(())
            }
            CallResult::Error(error) => Err(Some(error)),
            _ => Err(None),
        };
        self.link(common::Event::Synced(attempt, synced, SystemTime::now()).into());
    }

    /// What the phone shows of its daemon besides the list. The problems
    /// are the window's to show.
    fn take_state(&mut self, change: StateChange) {
        if let Some(name) = change.name.filter(|name| !name.is_empty()) {
            self.inner.named(&self.host, &name);
            self.model.lock().name = Some(name);
            self.inner.listener.hosts_changed();
        }
        if let Some(accounts) = change.accounts {
            self.take_accounts(molf_proto::Provider::Claude, Some(accounts));
        }
        if let Some(accounts) = change.codex_accounts {
            self.take_accounts(molf_proto::Provider::Codex, Some(accounts));
        }
        if change.voice.is_none() && change.extra_keys.is_none() {
            return;
        }
        {
            let mut model = self.model.lock();
            if let Some(voice) = change.voice {
                model.voice = voice;
            }
            if let Some(rows) = change.extra_keys {
                model.extra_keys = Some(rows);
            }
        }
        self.inner.listener.settings_changed(self.host.clone());
    }

    /// The host's accounts of one provider as its daemon says them now
    /// (D340, D370), told to the interface when they differ from what it
    /// held.
    fn take_accounts(&self, provider: molf_proto::Provider, accounts: Option<molf_proto::Accounts>) {
        let changed = {
            let mut model = self.model.lock();
            let held = match provider {
                molf_proto::Provider::Claude => &mut model.accounts,
                molf_proto::Provider::Codex => &mut model.codex_accounts,
            };
            let changed = *held != accounts;
            *held = accounts;
            changed
        };
        if changed {
            self.inner.listener.accounts_changed(self.host.clone());
        }
    }

    /// Every screen the phone was looking at, again and whole: all of them
    /// on a new connection, the ones let go for the background on a return.
    fn resume(&self, whole: bool) {
        let (client, attempt, sessions) = {
            let model = self.model.lock();
            let sessions: Vec<SessionId> =
                model.showings.iter().filter(|(_, s)| whole || s.detached).map(|(id, _)| *id).collect();
            (model.client.clone(), model.link.attempt(), sessions)
        };
        let Some(client) = client else { return };
        for session in sessions {
            attach(&self.model, &self.to_self, &client, attempt, session);
        }
        // The chats too: each starts over from the daemon's copy.
        let chats: Vec<SessionId> = {
            let mut model = self.model.lock();
            model
                .chats
                .iter_mut()
                .filter(|(_, chat)| whole || chat.detached)
                .map(|(id, chat)| {
                    chat.detached = false;
                    chat.store.reattached();
                    *id
                })
                .collect()
        };
        for session in chats {
            client.send(Call::ChatAttach { session });
        }
    }

    /// The showings let go for the background (MB7): the daemon stops
    /// sending screens; the copies stay for the return.
    fn detach(&self) {
        let (client, sessions) = {
            let mut model = self.model.lock();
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
        let (client, chats) = {
            let mut model = self.model.lock();
            let chats: Vec<SessionId> = model
                .chats
                .iter_mut()
                .filter(|(_, chat)| !chat.detached)
                .map(|(id, chat)| {
                    chat.detached = true;
                    *id
                })
                .collect();
            (model.serving(), chats)
        };
        if let Some(client) = client {
            for session in chats {
                client.send(Call::ChatDetach { session });
            }
        }
    }

    fn update(&mut self, attempt: Attempt, update: Update) {
        match update {
            Update::Screen { delta } => {
                let outcome = {
                    let mut model = self.model.lock();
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
                    Ok(()) => self.inner.listener.screen_changed(self.host.clone(), delta.session.0),
                    // Out of step: a full screen is the way back (PR3).
                    Err(()) => {
                        tracing::info!(session = delta.session.0, "screen out of step, attaching again");
                        let client = self.model.lock().client.clone();
                        if let Some(client) = client {
                            attach(&self.model, &self.to_self, &client, attempt, delta.session);
                        }
                    }
                }
            }
            Update::StateChanged(change) => self.take_state(change),
            Update::Chat { session, reset, first, items, live } => {
                let applied = {
                    let mut model = self.model.lock();
                    let Some(chat) = model.chats.get_mut(&session) else { return };
                    let applied = chat.store.apply(reset, first, items, live);
                    if applied == molf_core::chat::Applied::Gap {
                        chat.store.reattached();
                    }
                    applied
                };
                match applied {
                    molf_core::chat::Applied::Taken { changed: true } => {
                        self.inner.listener.chat_changed(self.host.clone(), session.0)
                    }
                    molf_core::chat::Applied::Taken { changed: false } => {}
                    // Items this copy never had: the conversation again, whole.
                    molf_core::chat::Applied::Gap => {
                        if let Some(client) = self.model.lock().serving() {
                            client.send(Call::ChatDetach { session });
                            client.send(Call::ChatAttach { session });
                        }
                    }
                }
            }
            Update::InputRejected { session, error, .. } => {
                tracing::warn!(session = session.0, "input rejected: {error}");
                self.inner.listener.notice(self.host.clone(), Notice::refused(&error, Notice::InputRejected));
            }
            update @ (Update::SessionAdded { .. }
            | Update::SessionChanged { .. }
            | Update::SessionRemoved { .. }
            | Update::Meta(_)) => {
                if let Update::SessionRemoved { session } = &update {
                    self.model.lock().showings.remove(session);
                }
                self.inner.updated(&self.host, update);
                // An agent that began or ended a turn moves the chats' clocks.
                self.follow_chats(Instant::now());
            }
            Update::DevicePaired { .. }
            | Update::PairingClosed { .. }
            | Update::OpenWindow { .. }
            // The tray's are this machine's window's and its tray's (D411).
            | Update::ShowInWindow { .. }
            | Update::TrayFeed(_)
            | Update::Clipboard { .. }
            | Update::DaemonSettings(_)
            // The phone watches no repository (D300).
            | Update::GitStatus { .. }
            // The daemon stopping on purpose is the window's switch (D105);
            // to the phone its close says it, and the link tries for the
            // next one.
            | Update::ShuttingDown => {}
        }
    }

    fn attached(&self, session: SessionId, result: CallResult) {
        tracing::info!(session = session.0, ok = matches!(result, CallResult::Screen { .. }), "attached");
        {
            let mut model = self.model.lock();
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
                    self.inner.listener.notice(self.host.clone(), Notice::NoSuchSession);
                    return;
                }
            }
        }
        self.inner.listener.screen_changed(self.host.clone(), session.0);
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

#[cfg(test)]
mod tests {
    use molf_core::chat::TAKE_WITHIN;
    use molf_proto::{AgentState, ChatLive};

    use super::*;

    const SESSION: SessionId = SessionId(1);

    /// A chat of session 1 with one message the daemon put into the agent's
    /// input at `at`.
    fn chats_with_one_delivered(at: Instant) -> HashMap<SessionId, Chat> {
        let mut chat = Chat::default();
        chat.store.apply(true, 0, Vec::new(), ChatLive::default());
        let id = chat.store.send("hello".into());
        chat.store.delivered(id, at);
        HashMap::from([(SESSION, chat)])
    }

    fn chat_timers(timers: &[(Instant, Due)]) -> Vec<Instant> {
        timers.iter().filter(|(_, due)| matches!(due, Due::Chat)).map(|(at, _)| *at).collect()
    }

    /// D448: what the phone's host thread does at each look — the agent
    /// at its prompt counts a delivered message, its deadline is waited
    /// for, and when it is past the chat changed.
    #[test]
    fn an_idle_agent_has_a_message_said_not_taken_at_its_deadline() {
        let start = Instant::now();
        let mut chats = chats_with_one_delivered(start);
        let idle = [(SESSION, Some(AgentState::Present))];
        assert_eq!(follow(&mut chats, &idle, true, start), (vec![], Some(start + TAKE_WITHIN)));
        let second = Duration::from_secs(1);
        assert_eq!(follow(&mut chats, &idle, true, start + TAKE_WITHIN - second), (vec![], Some(start + TAKE_WITHIN)));
        assert_eq!(follow(&mut chats, &idle, true, start + TAKE_WITHIN), (vec![SESSION], None));
        assert_eq!(follow(&mut chats, &idle, true, start + TAKE_WITHIN * 2), (vec![], None), "said once");
    }

    #[test]
    fn a_busy_agent_has_no_deadline() {
        let start = Instant::now();
        let mut chats = chats_with_one_delivered(start);
        for state in [Some(AgentState::Working), Some(AgentState::Waiting), Some(AgentState::Unknown), None] {
            assert_eq!(follow(&mut chats, &[(SESSION, state)], true, start), (vec![], None), "{state:?}");
        }
        // The turn over: counted from then.
        let done = start + TAKE_WITHIN * 3;
        let at_prompt = [(SESSION, Some(AgentState::Done))];
        assert_eq!(follow(&mut chats, &at_prompt, true, done), (vec![], Some(done + TAKE_WITHIN)));
    }

    /// No echo can come while the link does not serve or the chat is let
    /// go for the background: nothing is counted, and the count starts over
    /// when it can come again.
    #[test]
    fn a_chat_that_cannot_hear_counts_nothing() {
        let start = Instant::now();
        let mut chats = chats_with_one_delivered(start);
        let idle = [(SESSION, Some(AgentState::Done))];
        assert!(follow(&mut chats, &idle, true, start).1.is_some());
        assert_eq!(follow(&mut chats, &idle, false, start + TAKE_WITHIN), (vec![], None), "the link down");
        let back = start + TAKE_WITHIN * 2;
        assert_eq!(follow(&mut chats, &idle, true, back), (vec![], Some(back + TAKE_WITHIN)), "counted anew");
        chats.get_mut(&SESSION).unwrap().detached = true;
        assert_eq!(follow(&mut chats, &idle, true, back + TAKE_WITHIN), (vec![], None), "in the background");
    }

    #[test]
    fn the_chats_timer_is_replaced_not_added() {
        let start = Instant::now();
        let mut timers = vec![(start, Due::Grace(7))];
        rearm(&mut timers, Some(start + TAKE_WITHIN));
        rearm(&mut timers, Some(start + TAKE_WITHIN * 2));
        assert_eq!(chat_timers(&timers), [start + TAKE_WITHIN * 2]);
        assert!(timers.iter().any(|(_, due)| matches!(due, Due::Grace(7))), "the others stay");
        rearm(&mut timers, None);
        assert!(chat_timers(&timers).is_empty());
        assert_eq!(timers.len(), 1);
    }
}
