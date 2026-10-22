//! One paired daemon: the connection to it, kept alive for as long as the
//! app is in front (MB7), the list of its sessions as the daemon tells it
//! (MB2), and the screens the phone is looking at (MB-3).
//!
//! Every address of the host is tried at once and the first handshake
//! wins. A lost connection is ordinary: the next attempt comes after a
//! pause that grows to thirty seconds and never gives up. A new `run` of
//! the daemon voids everything held: the list is asked for again, and
//! every showing is attached again for a full screen.

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use molf_client::{Client, Event};
use molf_proto::{
    AgentState, Attention, Call, CallResult, Encoding, ExtraKey, InputEvent, Line, MouseButton, MouseInput, MouseKind,
    Pos, ScreenReplica, Scroller, SessionId, SessionInfo, SessionList, Update, View, overscan,
    selection::{Granularity, Selection, Side},
};
use molf_tls::{Fingerprint, Identity};

use crate::{
    api::Listener,
    mirror::MirrorSink,
    types::{AgentDot, HostState},
};

/// How long one address gets to answer: connect and both handshakes. The
/// iroh path's first dial finds the daemon through n0's discovery first.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// How long `SubscribeSessions` may take to be answered.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a ping on return may take before the connection is remade.
const PING_WAIT: Duration = Duration::from_secs(3);

/// One session the phone shows: the copy of its screen and the size the
/// phone asked for.
pub struct Showing {
    pub replica: ScreenReplica,
    /// The picture under the finger, ahead of the daemon's viewport (T7).
    scroller: Scroller,
    /// Fractions of a row a swipe moved while the program had the mouse,
    /// until they make a whole wheel press.
    wheel_debt: f32,
    cols: u16,
    rows: u16,
    /// An `Attach` is out; a delta that arrives meanwhile is for the copy
    /// the answer replaces, and is dropped.
    attaching: bool,
    /// `Detach` was sent for the background (MB7); the copy is kept for
    /// the return, which attaches again.
    detached: bool,
    /// What the person selected (T5), by absolute row: it stays on its
    /// text while the picture scrolls, and goes when that text changes.
    pub selection: Option<Selection>,
    pub search: Option<Search>,
    /// Bells rung since the showing began (T19): the view flashes when it grows.
    pub bells: u64,
}

/// A search under way (T8): the query, which answer counts, and the match
/// the daemon scrolled to, by absolute row.
pub struct Search {
    pub query: String,
    revision: u64,
    pub current: Option<molf_proto::search::Match>,
    pub found: Option<bool>,
}

/// What copying a selection needs once it has ended (`take_selection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionRead {
    pub start: Pos,
    pub end: Pos,
    pub revision: u64,
    pub incarnation: Option<u32>,
    /// The text from the rows the phone held, when it held them all.
    pub here: Option<String>,
}

/// What a swipe comes to (`Showing::swipe`).
enum Swipe {
    /// Whole wheel presses for the program, negative for older.
    Wheel(i32),
    /// The picture moved; the daemon is asked for the row it reached.
    Moved(View, Option<molf_proto::ScrollTo>),
}

impl Showing {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            replica: ScreenReplica::default(),
            scroller: Scroller::new(),
            wheel_debt: 0.0,
            cols,
            rows,
            attaching: false,
            detached: false,
            selection: None,
            search: None,
            bells: 0,
        }
    }

    /// A long press: the word under the finger. Over a blank — past the
    /// end of a line, between words — the one cell, so that a press
    /// always shows something to take the handles from.
    fn select_word(&mut self, at: Pos, side: Side) {
        let cols = self.replica.screen.cols;
        let row = self.replica.line_at(at.row).cloned();
        let blank = row.as_deref().is_none_or(|row| {
            let text = molf_proto::grid::RowText::new(row);
            text.index_at_col(at.col).is_none_or(|index| text.first_char(index).is_whitespace())
        });
        self.selection = Some(if blank {
            let mut cell = Selection::start(at, Side::Left, Granularity::Cell, row.as_deref(), cols);
            cell.extend(at, Side::Right, row.as_deref(), cols);
            cell
        } else {
            Selection::start(at, side, Granularity::Word, row.as_deref(), cols)
        });
    }

    /// A click: the cell, the word or the line under the pointer, which a drag then extends by the same.
    fn select_start(&mut self, at: Pos, side: Side, granularity: Granularity) {
        let row = self.replica.line_at(at.row).cloned();
        self.selection = Some(Selection::start(at, side, granularity, row.as_deref(), self.replica.screen.cols));
    }

    fn select_extend(&mut self, to: Pos, side: Side) {
        let cols = self.replica.screen.cols;
        let row = self.replica.line_at(to.row).cloned();
        if let Some(selection) = self.selection.as_mut() {
            selection.extend(to, side, row.as_deref(), cols);
        }
    }

    /// The rows of the selection, when the phone holds every one of them:
    /// the text without the daemon, for when it cannot be asked.
    fn selected_here(&self) -> Option<String> {
        let selection = self.selection.as_ref().filter(|s| !s.is_empty())?;
        let (first, last) = selection.rows();
        let rows: Vec<Line> = (first..=last).map(|row| self.replica.line_at(row).cloned()).collect::<Option<_>>()?;
        Some(molf_proto::selection::text_from_screen(selection, &rows, first, self.replica.screen.cols))
    }

    /// After the copy changed: a selection whose rows were renumbered or
    /// rewritten goes rather than copy other text than it shows (T6).
    fn keep_selection(&mut self, revision: u64, touched: impl FnOnce(u64, u64) -> bool) {
        let Some(selection) = &self.selection else { return };
        let (first, last) = selection.rows();
        if revision != self.replica.screen.history_revision || touched(first, last) {
            self.selection = None;
        }
    }

    /// Where the picture is drawn from now.
    pub fn view(&mut self) -> View {
        self.scroller.view(&self.replica)
    }

    /// A swipe of `rows`, any fraction of one. While the program has the
    /// mouse (D107) the history it is looking at is its own — the
    /// alternate screen has none to scroll — so the swipe reaches it as
    /// wheel presses, one a row, as the window's trackpad does. Otherwise
    /// the picture moves ahead of the daemon's viewport over the rows the
    /// phone holds around it (T7).
    fn swipe(&mut self, rows: f32) -> Swipe {
        if self.replica.screen.mouse {
            self.wheel_debt += rows;
            let whole = self.wheel_debt.trunc();
            self.wheel_debt -= whole;
            return Swipe::Wheel(whole as i32);
        }
        let (view, ask) = self.scroller.by(&self.replica, f64::from(rows));
        Swipe::Moved(view, ask)
    }

    /// The finger is off: the picture rests on a whole row.
    fn settle(&mut self) -> (View, Option<molf_proto::ScrollTo>) {
        self.wheel_debt = 0.0;
        self.scroller.settle(&self.replica)
    }
}

/// How a host is reached: a paired daemon over TLS (MB5), or the daemon of
/// this computer over its unix socket — started from `daemon` when nothing
/// answers there (DM1), and taken as the window's seat (A4).
pub enum Reach {
    Remote { fingerprint: Fingerprint, addrs: Vec<SocketAddr>, node: Option<String>, identity: Identity },
    Local { socket: PathBuf, daemon: Option<(PathBuf, Vec<String>)>, launchd: Option<String> },
}

impl Reach {
    fn screens_ahead(&self) -> u16 {
        match self {
            Reach::Remote { .. } => 3,
            Reach::Local { .. } => 1,
        }
    }
}

/// What the interface reads of a host, under one lock.
#[derive(Default)]
struct HostModel {
    state: HostState,
    sessions: SessionList,
    extra_keys: Option<Vec<Vec<ExtraKey>>>,
    /// Voice input on at the host (V8): off until the daemon says.
    voice: bool,
    /// The daemon's `run`, for telling a restart from a hiccup (PR7).
    run: Option<String>,
    /// The daemon's home, what session folders are shown from.
    home: Option<std::path::PathBuf>,
    /// The live connection, while there is one: what input goes through.
    client: Option<Arc<Client>>,
    showings: HashMap<SessionId, Showing>,
    mirrors: HashMap<SessionId, Mirroring>,
    mirrorable: bool,
    /// Sessions `molf <folder>` asked the window to open (A4), until the
    /// interface takes them.
    opened: Vec<u64>,
    problems: Vec<molf_proto::DaemonProblem>,
}

struct Mirroring {
    sink: Arc<dyn MirrorSink>,
    size: Option<(u16, u16)>,
}

fn send_mirror(client: &Client, session: SessionId, size: Option<(u16, u16)>) {
    client.request_with(Call::Mirror { session }, move |result| {
        if let CallResult::Error(error) = result {
            tracing::warn!(session = session.0, "mirror refused: {error}");
        }
    });
    if let Some((cols, rows)) = size {
        client.send(Call::Resize { session, cols, rows, overscan: 0 });
    }
}

/// What reaches the host's thread: the connection's events, the answers
/// to `Attach`, and orders from the core.
pub enum Msg {
    /// From the connection numbered `.0`: one that is over says nothing
    /// about the one that replaced it.
    Event(u64, Event),
    Attached(u64, SessionId, Box<CallResult>),
    /// The answer to `Search`, in its place among the screens: the daemon
    /// queues the screen it scrolled to ahead of it.
    Found(u64, SessionId, Box<CallResult>),
    /// Drop this connection and make a new one now: the network changed,
    /// or a ping went unanswered (MB7).
    Reconnect,
    /// Back from the background: a connection still held is proved alive
    /// by a ping, then every showing is attached again, whole; one that
    /// does not answer is remade (MB7).
    Return,
}

/// A host's connection thread and what it holds.
pub struct HostLink {
    model: Arc<Mutex<HostModel>>,
    to_worker: Sender<Msg>,
    /// Which connection is current; grows with every one made.
    generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    ahead: u16,
}

/// Whether the app is in front, shared with every host's thread: a
/// connection lost in the background is not made anew until the return
/// (MB7) — Android aborts a cached app's sockets on its own, and a
/// reconnect there would only be aborted again.
impl HostLink {
    pub fn start(
        id: String,
        reach: Reach,
        listener: Arc<dyn Listener>,
        device_name: String,
        active: Arc<AtomicBool>,
    ) -> Self {
        let model = Arc::new(Mutex::new(HostModel::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let generation = Arc::new(AtomicU64::new(0));
        let (to_worker, inbox) = channel();
        let ahead = reach.screens_ahead();
        let worker = Worker {
            id: id.clone(),
            reach,
            listener,
            model: model.clone(),
            stop: stop.clone(),
            active,
            generation: generation.clone(),
            inbox,
            to_self: to_worker.clone(),
            device_name,
            reported: std::cell::Cell::new(0),
        };
        let thread = std::thread::Builder::new()
            .name(format!("host {}", &id[..id.len().min(8)]))
            .spawn(move || worker.run())
            .expect("host thread");
        Self { model, to_worker, generation, stop, thread: Some(thread), ahead }
    }

    /// The showings let go for the background (MB7): the daemon stops
    /// sending screens; the copies stay for the return.
    pub fn detach_all(&self) {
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
            (model.client.clone(), sessions)
        };
        if let Some(client) = client {
            for session in sessions {
                client.send(Call::Detach { session });
            }
        }
    }

    pub fn order(&self, msg: Msg) {
        let _ = self.to_worker.send(msg);
    }

    pub fn mirrorable(&self) -> bool {
        let model = self.model.lock().unwrap();
        model.client.is_some() && model.mirrorable
    }

    pub fn connected(&self) -> bool {
        self.model.lock().unwrap().client.is_some()
    }

    /// Ends the connection and the thread. Blocks until the thread is gone:
    /// the model is not touched after this returns.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.to_worker.send(Msg::Reconnect);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Asks for the screen of `session` at this size: a new showing, or a
    /// full screen again for one that fell out of step.
    pub fn attach(&self, session: SessionId, cols: u16, rows: u16) {
        let client = {
            let mut model = self.model.lock().unwrap();
            let showing = model.showings.entry(session).or_insert_with(|| Showing::new(cols, rows));
            showing.cols = cols;
            showing.rows = rows;
            showing.attaching = true;
            showing.detached = false;
            model.client.clone()
        };
        let Some(client) = client else { return };
        let to_worker = self.to_worker.clone();
        let generation = self.generation.load(Ordering::Acquire);
        client.request_with(
            Call::Attach {
                session,
                cols,
                rows,
                // The pace is the link's: each screen waits for the ack of the
                // last (MB8, D144).
                interval_ms: None,
                observer: false,
                overscan: overscan(rows) * self.ahead,
            },
            move |result| {
                let _ = to_worker.send(Msg::Attached(generation, session, Box::new(result)));
            },
        );
    }

    pub fn mirror(&self, session: SessionId, sink: Arc<dyn MirrorSink>) {
        let client = {
            let mut model = self.model.lock().unwrap();
            model.mirrors.insert(session, Mirroring { sink, size: None });
            model.client.clone().filter(|_| model.mirrorable)
        };
        if let Some(client) = client {
            send_mirror(&client, session, None);
        }
    }

    pub fn unmirror(&self, session: SessionId) {
        let client = {
            let mut model = self.model.lock().unwrap();
            model.mirrors.remove(&session).and(model.client.clone())
        };
        if let Some(client) = client {
            client.send(Call::Detach { session });
        }
    }

    pub fn mirror_resize(&self, session: SessionId, cols: u16, rows: u16) {
        let client = {
            let mut model = self.model.lock().unwrap();
            let Some(mirroring) = model.mirrors.get_mut(&session) else { return };
            mirroring.size = Some((cols, rows));
            model.client.clone().filter(|_| model.mirrorable)
        };
        if let Some(client) = client {
            client.send(Call::Resize { session, cols, rows, overscan: 0 });
        }
    }

    /// The live connection, if there is one right now. Handed out for a call
    /// that waits (spawn, dictation): the caller waits for the answer after
    /// letting go of `links`, never under it.
    pub fn client(&self) -> Option<Arc<Client>> {
        self.model.lock().unwrap().client.clone()
    }

    /// A call whose answer nobody waits for; dropped without a connection.
    pub fn send(&self, call: Call) {
        if let Some(client) = self.client() {
            client.send(call);
        }
    }

    /// A call answered to `then`, on the connection's thread.
    pub fn request(&self, call: Call, then: impl FnOnce(CallResult) + Send + 'static) {
        if let Some(client) = self.client() {
            client.request_with(call, then);
        }
    }

    /// Input to the session's current process; nothing when the phone does
    /// not know the session or has no connection (PR12).
    pub fn input(&self, session: SessionId, event: InputEvent) {
        let (client, incarnation) = {
            let model = self.model.lock().unwrap();
            (model.client.clone(), model.sessions.incarnation(session))
        };
        if let (Some(client), Some(incarnation)) = (client, incarnation) {
            client.input(session, incarnation, event);
        }
    }

    /// State, sessions, how many agents wait unseen, and how many need the
    /// person at all: a row of Computers.
    pub fn summary(&self) -> (HostState, usize, usize, usize) {
        let model = self.model.lock().unwrap();
        let agents = || model.sessions.all().iter().filter_map(|s| s.agent.as_ref());
        let waiting = agents().filter(|a| a.state == AgentState::Waiting && !a.seen).count();
        let needs_you =
            agents().filter(|a| a.state == AgentState::Waiting || (a.state == AgentState::Done && !a.seen)).count();
        (model.state, model.sessions.len(), waiting, needs_you)
    }

    /// The sessions, and the home their folders are shown from.
    pub fn sessions<T>(&self, read: impl FnOnce(&[SessionInfo], Option<&std::path::Path>) -> T) -> T {
        let model = self.model.lock().unwrap();
        read(model.sessions.all(), model.home.as_deref())
    }

    pub fn incarnation(&self, session: SessionId) -> Option<u32> {
        self.model.lock().unwrap().sessions.incarnation(session)
    }

    pub fn extra_keys(&self) -> Option<Vec<Vec<ExtraKey>>> {
        self.model.lock().unwrap().extra_keys.clone()
    }

    pub fn problems(&self) -> Vec<crate::types::DaemonIssue> {
        self.model.lock().unwrap().problems.iter().map(Into::into).collect()
    }

    pub fn take_opened(&self) -> Vec<u64> {
        std::mem::take(&mut self.model.lock().unwrap().opened)
    }

    pub fn voice(&self) -> bool {
        self.model.lock().unwrap().voice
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
            showing.replica.overscan = overscan(rows) * self.ahead;
        }
        self.send(Call::Resize { session, cols, rows, overscan: overscan(rows) * self.ahead });
    }

    /// A swipe over the showing, with the finger over the cell (`col`,
    /// `row`). The answer is where the picture is now, or `None` when the
    /// swipe went to the program as the wheel. The choice is made here,
    /// where the copy of the screen says which it is, not on the phone,
    /// which only drew it.
    pub fn swipe(&self, session: SessionId, rows: f32, col: u16, row: u16) -> Option<View> {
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

    /// A selection made, grown or cleared by `change`, answered with where
    /// it now is: first and last cell, inclusive.
    pub fn select(&self, session: SessionId, change: impl FnOnce(&mut Showing)) -> Option<(Pos, Pos)> {
        self.showing(session, |showing| {
            change(showing);
            showing.selection.as_ref().filter(|s| !s.is_empty()).map(Selection::range)
        })?
    }

    pub fn select_word(&self, session: SessionId, at: Pos, side: Side) -> Option<(Pos, Pos)> {
        self.select(session, |showing| showing.select_word(at, side))
    }

    pub fn select_start(
        &self,
        session: SessionId,
        at: Pos,
        side: Side,
        granularity: Granularity,
    ) -> Option<(Pos, Pos)> {
        self.select(session, |showing| showing.select_start(at, side, granularity))
    }

    pub fn select_extend(&self, session: SessionId, to: Pos, side: Side) -> Option<(Pos, Pos)> {
        self.select(session, |showing| showing.select_extend(to, side))
    }

    /// Copy, first half: the selection ends, and what reading it needs is
    /// kept — taken at once, under the lock, so that nothing the view
    /// draws next can bring it back.
    pub fn take_selection(&self, session: SessionId) -> Option<SelectionRead> {
        let mut model = self.model.lock().unwrap();
        let incarnation = model.sessions.incarnation(session);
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
    /// with the notice's code — nothing is copied rather than other text.
    pub fn read_selection(&self, session: SessionId, read: SelectionRead) -> Result<String, String> {
        let SelectionRead { start, end, revision, incarnation, here } = read;
        let (Some(client), Some(incarnation)) = (self.client(), incarnation) else {
            return here.ok_or_else(|| "failed".into());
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
            CallResult::Error(error) if error.code == molf_proto::ErrorCode::Stale => {
                Err(crate::api::code_name(&error))
            }
            CallResult::Error(error) => {
                tracing::warn!(session = session.0, "selection not read: {error}");
                here.ok_or_else(|| crate::api::code_name(&error))
            }
            _ => here.ok_or_else(|| "failed".into()),
        }
    }

    /// The next match of `query` towards older output or newer (T8): the
    /// daemon scrolls to it, and the showing marks it and every other one
    /// on the rows it holds.
    pub fn search(&self, session: SessionId, query: String, direction: molf_proto::SearchDirection) {
        let (client, incarnation, revision) = {
            let mut model = self.model.lock().unwrap();
            let incarnation = model.sessions.incarnation(session);
            let client = model.client.clone();
            let Some(showing) = model.showings.get_mut(&session) else { return };
            let revision = showing.search.as_ref().map_or(0, |s| s.revision) + 1;
            showing.search = Some(Search { query: query.clone(), revision, current: None, found: None });
            (client, incarnation, revision)
        };
        let (Some(client), Some(incarnation)) = (client, incarnation) else { return };
        if query.is_empty() {
            return;
        }
        let to_worker = self.to_worker.clone();
        let generation = self.generation.load(Ordering::Acquire);
        client.request_with(
            Call::Search { session, incarnation, query, query_revision: revision, direction },
            move |result| {
                let _ = to_worker.send(Msg::Found(generation, session, Box::new(result)));
            },
        );
    }

    pub fn search_close(&self, session: SessionId) {
        if let Some(showing) = self.model.lock().unwrap().showings.get_mut(&session) {
            showing.search = None;
        }
        self.send(Call::SearchClose { session });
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

struct Worker {
    id: String,
    reach: Reach,
    listener: Arc<dyn Listener>,
    model: Arc<Mutex<HostModel>>,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    inbox: Receiver<Msg>,
    to_self: Sender<Msg>,
    device_name: String,
    reported: std::cell::Cell<u64>,
}

impl Worker {
    fn report(&self, client: &Client) {
        if !matches!(self.reach, Reach::Remote { .. }) {
            return;
        }
        let (lines, end) = crate::journal::JOURNAL.since(self.reported.get());
        if !lines.is_empty() {
            client.send(Call::Report { lines });
        }
        self.reported.set(end);
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn host(&self) -> String {
        self.id.clone()
    }

    fn short(&self) -> &str {
        &self.id[..self.id.len().min(8)]
    }

    fn set_state(&self, state: HostState) {
        let changed = {
            let mut model = self.model.lock().unwrap();
            let changed = model.state != state;
            model.state = state;
            changed
        };
        if changed {
            self.listener.hosts_changed();
        }
    }

    fn run(self) {
        let mut backoff = BACKOFF_START;
        let name = client_name(&self.device_name);
        // A daemon stopped on purpose is not brought back (PR16): only one that starts by itself is joined.
        let mut may_start = true;
        loop {
            if self.stopping() {
                break;
            }
            // Out of sight, a lost connection stays lost until the return:
            // the orders that arrive meanwhile are kept for then.
            if !self.active.load(Ordering::Acquire) {
                self.set_state(HostState::Offline);
                while !self.active.load(Ordering::Acquire) && !self.stopping() {
                    // Orders given to a connection that is gone are void.
                    while self.inbox.try_recv().is_ok() {}
                    std::thread::sleep(Duration::from_millis(250));
                }
                continue;
            }
            while self.inbox.try_recv().is_ok() {}
            self.set_state(HostState::Connecting);
            let served = match &self.reach {
                Reach::Remote { fingerprint, addrs, node, identity } => {
                    let Some(config) = molf_tls::client_config(identity, *fingerprint).ok() else { break };
                    // Bound to the network the phone is on now, and alive as long as the
                    // connection it carries (D176): iroh does not see a phone change networks.
                    let tunnel = node.as_deref().and_then(|node| {
                        molf_iroh::Tunnel::dial(node).inspect_err(|error| tracing::warn!("no iroh path: {error}")).ok()
                    });
                    let addrs: Vec<SocketAddr> = addrs.iter().copied().chain(tunnel.as_ref().map(|t| t.1)).collect();
                    connect_first(&addrs, config, &name).map(|(framed, hello)| self.serve(framed, hello, false))
                }
                Reach::Local { socket, daemon, launchd } => {
                    let start = || match (launchd.as_ref(), daemon.as_ref()) {
                        _ if !may_start => Err(std::io::ErrorKind::NotFound.into()),
                        (Some(label), _) => kickstart(label),
                        (None, Some((exe, args))) => spawn_daemon(exe, args),
                        (None, None) => Err(std::io::ErrorKind::NotFound.into()),
                    };
                    molf_client::connect_or_start(socket, Encoding::MessagePack, &name, start, &self.stop)
                        .map(|(framed, hello)| self.serve(framed, hello, true))
                        .map_err(|error| error.to_string())
                }
            };
            match served {
                Ok(intended) => {
                    may_start = !intended;
                    backoff = BACKOFF_START;
                    if self.stopping() {
                        break;
                    }
                    // Lost: back at once, then with a growing pause.
                    continue;
                }
                Err(error) => {
                    tracing::info!(host = self.short(), "unreachable: {error}");
                    self.set_state(HostState::Offline);
                    let deadline = std::time::Instant::now() + backoff;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now())
                        && !self.stopping()
                    {
                        if let Ok(Msg::Return | Msg::Reconnect) =
                            self.inbox.recv_timeout(left.min(Duration::from_millis(250)))
                        {
                            backoff = BACKOFF_START;
                            break;
                        }
                    }
                }
            }
        }
        self.model.lock().unwrap().client = None;
        self.set_state(HostState::Offline);
    }

    /// One connection, from hello to close.
    fn serve<S: molf_proto::Transport>(
        &self,
        framed: molf_proto::Framed<S>,
        hello: molf_proto::ServerHello,
        window: bool,
    ) -> bool {
        let events = self.to_self.clone();
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let client = match Client::start(
            framed,
            hello.clone(),
            Box::new(move |event| {
                let _ = events.send(Msg::Event(generation, event));
            }),
        ) {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!("connection thread did not start: {error}");
                return false;
            }
        };
        // A new run of the daemon: what was held is void (PR7).
        {
            let mut model = self.model.lock().unwrap();
            if model.run.as_deref() != Some(hello.run.as_str()) {
                model.sessions.replace(Vec::new());
                model.run = Some(hello.run.clone());
            }
            model.home = hello.home.map(|home| home.0);
            model.mirrorable = hello.mirror;
        }
        // The seat comes before any attach: a local client without it only looks (DM8).
        if window && let CallResult::Error(error) = client.call_blocking(Call::RegisterGui, ANSWER) {
            tracing::warn!("the window's seat is taken: {error}");
        }
        match client.call_blocking(Call::SubscribeSessions, ANSWER) {
            CallResult::Sessions { sessions } => {
                self.model.lock().unwrap().sessions.replace(sessions);
            }
            other => {
                tracing::warn!(?other, "no session list");
                return false;
            }
        }
        let (showings, mirrors): (Vec<(SessionId, u16, u16)>, Vec<(SessionId, Option<(u16, u16)>)>) = {
            let mut model = self.model.lock().unwrap();
            model.client = Some(client.clone());
            // A showing of a session the daemon no longer has is over.
            let HostModel { sessions, showings, mirrors, .. } = &mut *model;
            showings.retain(|id, _| sessions.contains(*id));
            mirrors.retain(|id, _| sessions.contains(*id));
            let mirrors = match model.mirrorable {
                true => model.mirrors.iter().map(|(id, m)| (*id, m.size)).collect(),
                false => Vec::new(),
            };
            (model.showings.iter().map(|(id, s)| (*id, s.cols, s.rows)).collect(), mirrors)
        };
        self.set_state(HostState::Connected);
        self.listener.sessions_changed(self.host());
        // Every screen the phone was looking at, again and whole.
        tracing::info!(host = self.short(), showings = showings.len(), "session list received");
        for (session, cols, rows) in showings {
            self.reattach(&client, session, cols, rows);
        }
        for (session, size) in mirrors {
            send_mirror(&client, session, size);
        }
        loop {
            if self.stopping() {
                self.model.lock().unwrap().client = None;
                return false;
            }
            self.report(&client);
            match self.inbox.recv_timeout(Duration::from_millis(250)) {
                // A connection that is over says nothing about this one.
                Ok(Msg::Event(from, _)) | Ok(Msg::Attached(from, _, _)) | Ok(Msg::Found(from, _, _))
                    if from != generation => {}
                Ok(Msg::Found(_, session, result)) => self.on_found(session, *result),
                Ok(Msg::Event(_, Event::Update(update))) => self.on_update(&client, *update),
                Ok(Msg::Attached(_, session, result)) => self.on_attached(session, *result),
                Ok(Msg::Reconnect) => {
                    tracing::info!(host = self.short(), "reconnecting on request");
                    self.model.lock().unwrap().client = None;
                    self.set_state(HostState::Connecting);
                    return false;
                }
                // A half-open socket on Android says it is open and is not
                // (MB7, orca's issue 5049): the answer is what proves it.
                Ok(Msg::Return) => {
                    if matches!(client.call_blocking(Call::ConnectionStats, PING_WAIT), CallResult::Error(_)) {
                        tracing::info!(host = self.short(), "no answer on return, reconnecting");
                        self.model.lock().unwrap().client = None;
                        self.set_state(HostState::Connecting);
                        return false;
                    }
                    let showings: Vec<(SessionId, u16, u16)> = {
                        let model = self.model.lock().unwrap();
                        model.showings.iter().filter(|(_, s)| s.detached).map(|(id, s)| (*id, s.cols, s.rows)).collect()
                    };
                    for (session, cols, rows) in showings {
                        self.reattach(&client, session, cols, rows);
                    }
                }
                Ok(Msg::Event(_, Event::Closed { intended })) => {
                    tracing::info!(host = self.short(), intended, "connection lost");
                    self.model.lock().unwrap().client = None;
                    self.set_state(HostState::Connecting);
                    return intended;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.model.lock().unwrap().client = None;
                    self.set_state(HostState::Connecting);
                    return false;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn reattach(&self, client: &Arc<Client>, session: SessionId, cols: u16, rows: u16) {
        if let Some(showing) = self.model.lock().unwrap().showings.get_mut(&session) {
            showing.attaching = true;
            showing.detached = false;
        }
        let to_worker = self.to_self.clone();
        let generation = self.generation.load(Ordering::Acquire);
        client.request_with(
            Call::Attach {
                session,
                cols,
                rows,
                // The pace is the link's: each screen waits for the ack of the
                // last (MB8, D144).
                interval_ms: None,
                observer: false,
                overscan: overscan(rows) * self.reach.screens_ahead(),
            },
            move |result| {
                let _ = to_worker.send(Msg::Attached(generation, session, Box::new(result)));
            },
        );
    }

    fn on_update(&self, client: &Arc<Client>, update: Update) {
        match update {
            Update::Screen { delta } => {
                let outcome = {
                    let mut model = self.model.lock().unwrap();
                    let Some(showing) = model.showings.get_mut(&delta.session) else { return };
                    if showing.attaching {
                        return;
                    }
                    let revision = showing.replica.screen.history_revision;
                    match showing.replica.apply(&delta) {
                        Ok(changes) => {
                            showing.keep_selection(revision, |first, last| changes.touches(first, last));
                            Ok(())
                        }
                        Err(_) => Err((showing.cols, showing.rows)),
                    }
                };
                match outcome {
                    Ok(()) => self.listener.screen_changed(self.host(), delta.session.0),
                    // Out of step: a full screen is the way back (PR3).
                    Err((cols, rows)) => self.reattach(client, delta.session, cols, rows),
                }
            }
            Update::Mirror { session, frames } => {
                let sink = self.model.lock().unwrap().mirrors.get(&session).map(|m| m.sink.clone());
                if let Some(sink) = sink {
                    sink.chunks(frames.into_iter().map(Into::into).collect());
                }
            }
            Update::MobileSettings { extra_keys } => {
                self.model.lock().unwrap().extra_keys = Some(extra_keys);
                self.listener.settings_changed(self.host());
            }
            Update::Voice { enabled } => {
                self.model.lock().unwrap().voice = enabled;
                self.listener.settings_changed(self.host());
            }
            Update::InputRejected { session, error, .. } => {
                tracing::warn!(session = session.0, "input rejected: {error}");
                self.listener.notice(self.host(), crate::api::code_name(&error));
            }
            Update::Meta(meta) => {
                let (retitled, rung) = {
                    let mut model = self.model.lock().unwrap();
                    let retitled =
                        meta.title.as_deref().is_some_and(|title| model.sessions.set_title(meta.session, title));
                    let rung =
                        meta.bell && model.showings.get_mut(&meta.session).map(|showing| showing.bells += 1).is_some();
                    (retitled, rung)
                };
                if retitled {
                    self.listener.sessions_changed(self.host());
                }
                if rung {
                    self.listener.screen_changed(self.host(), meta.session.0);
                }
            }
            Update::DevicePaired { .. } if matches!(self.reach, Reach::Local { .. }) => {
                self.listener.notice(self.host(), "device_paired".into());
            }
            Update::Problems { problems } => {
                self.model.lock().unwrap().problems = problems;
                self.listener.settings_changed(self.host());
            }
            Update::DevicePaired { .. } | Update::PairingClosed { .. } => {}
            Update::OpenWindow { request_id, cwd } if matches!(self.reach, Reach::Local { .. }) => {
                self.open_window(client, request_id, cwd);
            }
            Update::ShuttingDown | Update::OpenWindow { .. } => {}
            other => {
                // What the agent wants of the person, read before the list
                // is rewritten (MB9, S11): news is posted, a request that is
                // over is taken back.
                let attention = match &other {
                    Update::SessionChanged { session } | Update::SessionAdded { session } => {
                        let model = self.model.lock().unwrap();
                        let before = model.sessions.get(session.id);
                        match Attention::new_in(before, session) {
                            Some(news) => Some((session.id, session.name.clone(), Some(news))),
                            None => (Attention::of(before.and_then(|s| s.agent.as_ref())).is_some()
                                && Attention::of(session.agent.as_ref()).is_none())
                            .then(|| (session.id, session.name.clone(), None)),
                        }
                    }
                    _ => None,
                };
                let changed = {
                    let mut model = self.model.lock().unwrap();
                    if let Update::SessionRemoved { session } = &other {
                        model.showings.remove(session);
                        model.mirrors.remove(session);
                    }
                    model.sessions.apply(&other)
                };
                if changed {
                    self.listener.sessions_changed(self.host());
                }
                if let Some((session, name, news)) = attention {
                    match news {
                        Some(Attention::Waiting) => {
                            self.listener.attention(self.host(), session.0, name, AgentDot::Waiting)
                        }
                        Some(Attention::Done) => self.listener.attention(self.host(), session.0, name, AgentDot::Done),
                        None => self.listener.attention_gone(self.host(), session.0),
                    }
                }
            }
        }
    }

    /// The window's half of `molf <folder>`: a session there, the answer
    /// that lets the command line return, and the session queued for the
    /// interface to show.
    fn open_window(&self, client: &Arc<Client>, request_id: String, cwd: Option<molf_proto::WirePath>) {
        let spawn = molf_proto::Spawn {
            cwd: cwd.unwrap_or_else(|| molf_proto::WirePath::new(std::path::Path::new("~"))),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: None,
            colors: None,
            palette: None,
            accents: Default::default(),
        };
        let (model, listener, host, answer) = (self.model.clone(), self.listener.clone(), self.host(), client.clone());
        client.request_with(Call::Spawn(spawn), move |result| {
            if let CallResult::Spawned { session } = result {
                model.lock().unwrap().opened.push(session.id.0);
                listener.sessions_changed(host);
            }
            answer.send(Call::WindowOpened { request_id });
        });
    }

    fn on_found(&self, session: SessionId, result: CallResult) {
        let CallResult::Match { query_revision, found } = result else { return };
        {
            let mut model = self.model.lock().unwrap();
            let Some(showing) = model.showings.get_mut(&session) else { return };
            let offset = showing.replica.screen.scrollback.offset;
            let Some(search) = showing.search.as_mut().filter(|s| s.revision == query_revision) else { return };
            search.found = Some(found.is_some());
            search.current =
                found.map(|m| molf_proto::search::Match { row: offset + u64::from(m.row), col: m.col, len: m.len });
        }
        self.listener.screen_changed(self.host(), session.0);
    }

    fn on_attached(&self, session: SessionId, result: CallResult) {
        tracing::info!(session = session.0, ok = matches!(result, CallResult::Screen { .. }), "attached");
        {
            let mut model = self.model.lock().unwrap();
            let Some(showing) = model.showings.get_mut(&session) else { return };
            showing.attaching = false;
            match result {
                CallResult::Screen { screen } => {
                    let old = std::mem::replace(
                        &mut showing.replica,
                        ScreenReplica {
                            overscan: overscan(showing.rows) * self.reach.screens_ahead(),
                            ..ScreenReplica::default()
                        },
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
                    self.listener.notice(self.host(), "no_such_session".into());
                    return;
                }
            }
        }
        self.listener.screen_changed(self.host(), session.0);
    }
}

fn kickstart(label: &str) -> std::io::Result<()> {
    let target = format!("gui/{}/{label}", unsafe { libc::getuid() });
    let status = std::process::Command::new("/bin/launchctl")
        .args(["kickstart", &target])
        .stdin(std::process::Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("launchctl kickstart {target}: {status}")))
    }
}

/// The daemon is started as the GUI starts it (A1): the executable given,
/// `--daemon`, and the directories this core looks at.
fn spawn_daemon(exe: &std::path::Path, args: &[String]) -> std::io::Result<()> {
    let mut command = std::process::Command::new(exe);
    if let Some(path) = molf_platform::shell::login_path(Duration::from_secs(5)) {
        command.env("PATH", path);
    }
    command
        .arg("--daemon")
        .args(args)
        .stdin(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| child.wait())
        .map(drop)
}

pub fn client_name(device: &str) -> String {
    format!("molf-{}/{} {device}", std::env::consts::OS, env!("CARGO_PKG_VERSION"))
}

/// Every address at once; the first handshake wins (MB4). Blocks up to
/// `CONNECT_TIMEOUT`.
pub fn connect_first(
    addrs: &[SocketAddr],
    config: Arc<rustls::ClientConfig>,
    client: &str,
) -> Result<(molf_proto::Framed<molf_tls::ClientStream>, molf_proto::ServerHello), String> {
    if addrs.is_empty() {
        return Err("no address".into());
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
    let mut last_error = String::from("no address answered");
    while let Ok((addr, result)) = rx.recv() {
        match result {
            Ok(connected) => {
                tracing::info!(%addr, "connected");
                return Ok(connected);
            }
            Err(error) => last_error = format!("{addr}: {error}"),
        }
    }
    Err(last_error)
}
