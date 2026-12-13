//! One paired daemon, as the phone carries out its link: the
//! connection, the screens the phone looks at, and a thread that turns
//! whatever happened — a try's outcome, the daemon's news, a timer — into
//! events of the link's core (`molf_core::link`) and the list's
//! (`molf_core::sessions`, `molf_core::attention`), and does what they
//! answer. The thread waits; it decides nothing: when to try, when to give
//! up, what to do on the return from the background is the core's, the
//! same as the window's.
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

use molf_client::{
    Client, Event as ClientEvent, ScreenReplica, Typist, View, images::place, overscan, selection::Side,
};
use molf_core::activity::Refused;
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
    pictures::{Asked, Carrier, Named, Tell},
    showing::{SelectionRead, Showing, Swipe},
    types::{Grid, HostStatus, ScreenSnapshot},
};

/// How long one address gets to answer: connect and both handshakes.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a call the phone waits for may take.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a ping on return may take before the connection is remade.
const PING_WAIT: Duration = Duration::from_secs(3);
/// How long connections outlive the app's trip to the background.
pub const BACKGROUND_GRACE: Duration = Duration::from_secs(30);

/// The phone's link: a lost connection is made again at once —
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
    /// Voice input on at the host: off until the daemon says.
    voice: bool,
    /// The daemon's home, what session folders are shown from.
    pub(crate) home: Option<std::path::PathBuf>,
    /// What the host calls itself, as its hello or its state last said.
    name: Option<String>,
    showings: HashMap<SessionId, Showing>,
    /// Typing while a daemon that said it restarts is away, for the next
    /// one.
    held: molf_core::link::held::Held,
    /// Who types on this phone to this host, on every connection:
    /// what the last one did not deliver goes to the next.
    typist: Arc<Typist>,
}

impl HostModel {
    /// The connection, while the link serves: calls wait for the list.
    fn serving(&self) -> Option<Arc<Client>> {
        self.client.clone().filter(|_| self.link.connected())
    }

    /// The pictures the screens shown name now, and whether the
    /// daemon can be asked for them: the link serves. Without it they are
    /// named all the same — those held are on the screen still.
    fn pictures(&mut self) -> (Vec<Named>, bool) {
        let named = self.showings.iter_mut().flat_map(|(session, showing)| showing.pictures(*session)).collect();
        (named, self.serving().is_some())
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
    /// The answer to a call about a picture, made on the connection of
    /// try `.0` (`Carrier`).
    Picture(Attempt, Asked, CallResult),
    /// A word about pictures for the interface, said from this thread so
    /// that it comes in order with every other word about its screens
    /// (`Carrier`).
    Tell(Tell),
    /// What the screens name of pictures may have moved off this thread —
    /// a swipe, a size: it is looked at again.
    Pictures,
    Stop,
}

/// A host's thread and what it holds.
pub struct HostLink {
    fingerprint: Fingerprint,
    model: Arc<Mutex<HostModel>>,
    to_worker: Sender<Msg>,
    pictures: Arc<Carrier>,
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
            voice: false,
            home: None,
            name: None,
            showings: HashMap::new(),
            held: Default::default(),
            typist: Arc::default(),
        }));
        let (to_worker, inbox) = channel();
        let _ = to_worker.send(Msg::Link(common::Event::Start.into()));
        let pictures = inner.pictures.clone();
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
            named: (Vec::new(), false),
        };
        let tell = to_worker.clone();
        pictures.started(fingerprint, Box::new(move |told| tell.send(Msg::Tell(told)).is_ok()));
        let thread = std::thread::Builder::new()
            .name(format!("host {}", fingerprint.short()))
            .spawn(move || worker.run())
            .expect("host thread");
        Self { fingerprint, model, to_worker, pictures, thread: Some(thread) }
    }

    /// What the screens name of pictures may have moved: the host's thread
    /// looks, and tells the store if it did.
    pub(crate) fn pictures_moved(&self) {
        let _ = self.to_worker.send(Msg::Pictures);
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

    /// How the host stands, as the core decides it for every client.
    pub fn status(&self) -> HostStatus {
        HostStatus::of(&self.model.lock().link)
    }

    /// Asks for the screen of `session` at this size: a new showing, or a
    /// full screen again for one that fell out of step.
    pub fn attach(&self, session: SessionId, grid: Grid) {
        let mut model = self.model.lock();
        model.showings.entry(session).or_insert_with(|| Showing::new(grid)).fit(grid);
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

    /// This host as the rule of who carries out a service sees it
    /// (`molf_core::provider`), under `key`: on the link when there is a
    /// client to ask, voice as its daemon last said.
    pub fn candidate<K>(&self, key: K) -> molf_core::provider::Candidate<K> {
        let voice = self.model.lock().voice;
        molf_core::provider::Candidate { key, connected: self.client().is_some(), voice }
    }

    /// The host's own name, once its daemon has said it.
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

    /// The copy of the screen of `session`, whole, with what a frame
    /// draws of its pictures now. `None` before the first screen came.
    pub fn screen(&self, session: SessionId) -> Option<ScreenSnapshot> {
        let host = self.fingerprint;
        self.showing(session, |showing| {
            ScreenSnapshot::of(showing, |showing, top| {
                let Some(cell) = showing.cell else { return Vec::new() };
                let placements = &showing.replica.screen.images;
                if placements.is_empty() {
                    return Vec::new();
                }
                // Under the model's lock, which is the order the two are
                // ever taken in (`Carrier`).
                self.pictures
                    .read(|pictures, now| pictures.drawn(host, placements, top, (cell.width, cell.height), now))
            })
        })
    }

    /// The picture under the finger: at `col` cells from the left
    /// edge — fractional — and `down` of a cell from the top of absolute
    /// row `row`. The one drawn on top there among those a person sees:
    /// one the phone draws nothing for — not heard of yet, or gone at the
    /// daemon — hides none that is there.
    pub fn picture_at(&self, session: SessionId, col: f32, row: u64, down: f32) -> Option<u64> {
        let host = self.fingerprint;
        self.showing(session, |showing| {
            let cell = showing.cell?;
            let cell = (cell.width, cell.height);
            // Counted from the top of the row itself.
            let point = (col * cell.0, down * cell.1);
            // Under the model's lock, as `screen` reads them.
            self.pictures.read(|pictures, _| {
                let seen = |placement: &molf_proto::Placement| pictures.pointable(host, placement.image);
                place::under_where(&showing.replica.screen.images, point, row, cell, seen)
                    .map(|placement| placement.image)
            })
        })?
    }

    /// Stops showing a session.
    pub fn detach(&self, session: SessionId) {
        self.model.lock().showings.remove(&session);
        self.send(Call::Detach { session });
        self.pictures_moved();
    }

    /// The showing changed size — rotation, the keyboard, a pinch:
    /// the pty takes the phone's size.
    pub fn resize(&self, session: SessionId, grid: Grid) {
        let (cols, rows, cell) = {
            let mut model = self.model.lock();
            let Some(showing) = model.showings.get_mut(&session) else { return };
            if !showing.fit(grid) {
                return;
            }
            // The full screen that answers comes with the new rows around it.
            showing.replica.overscan = overscan(showing.rows);
            (showing.cols, showing.rows, showing.cell)
        };
        // The cell travels with the size: whoever types, his
        // size and his cell are the session's.
        self.send(Call::Resize {
            session,
            cols,
            rows,
            overscan: overscan(rows),
            cell: cell.map(crate::types::CellSize::wire),
        });
        // The pictures are placed by the cell, and a cell first said makes
        // them wanted.
        self.pictures_moved();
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
                    // Another row at the top: a picture around the screen
                    // may be on it now, and is wanted sooner.
                    self.pictures_moved();
                }
                Some(view)
            }
            Swipe::Wheel(presses) => {
                let button = if presses < 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
                for _ in 0..presses.unsigned_abs() {
                    self.input(session, incarnation, mouse_at(MouseKind::Press, button, col, row));
                }
                None
            }
        }
    }

    /// A tap over the cell (`col`, `row`). While the program has the mouse
    /// it is that program's click — pressed and let go there, as a
    /// mouse would — and the answer is `true`; otherwise nothing is sent,
    /// and the tap is the interface's to show the keyboard. The
    /// core decides, as for the swipe: it holds the copy of the screen
    /// that knows the mode.
    pub fn tap(&self, session: SessionId, incarnation: Option<u32>, col: u16, row: u16) -> bool {
        let mouse = self.model.lock().showings.get(&session).is_some_and(|s| s.replica.screen.mouse);
        if mouse {
            for kind in [MouseKind::Press, MouseKind::Release] {
                self.input(session, incarnation, mouse_at(kind, MouseButton::Left, col, row));
            }
        }
        mouse
    }

    /// Input to the session's current process; nothing without the
    /// process's incarnation. Without a connection it is held while
    /// a restart's next daemon is awaited, and dropped otherwise.
    pub fn input(&self, session: SessionId, incarnation: Option<u32>, event: InputEvent) {
        let Some(incarnation) = incarnation else { return };
        let client = {
            let mut model = self.model.lock();
            match model.serving() {
                Some(client) => client,
                None => return model.held.keep(Instant::now(), session, incarnation, event),
            }
        };
        client.input(session, incarnation, event);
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
    /// are there. Blocks for the answer. Without a connection, the rows
    /// the phone held are the text; a history renumbered since is `Err`
    /// with the refusal — nothing is copied rather than other text.
    /// The connection is handed in, taken out of the link beforehand: the
    /// answer is waited for with no lock of the core held.
    pub fn read_selection(
        client: Option<Arc<Client>>,
        session: SessionId,
        read: SelectionRead,
    ) -> Result<String, Refused> {
        let SelectionRead { start, end, revision, incarnation, here } = read;
        let (Some(client), Some(incarnation)) = (client, incarnation) else {
            return here.ok_or(Refused::Copy);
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
            CallResult::Error(error) if error.code == molf_proto::ErrorCode::Stale => Err(Refused::SelectionMoved),
            CallResult::Error(error) => {
                tracing::warn!(session = session.0, "selection not read: {error}");
                here.ok_or(crate::activity::refused(&error, Refused::Copy))
            }
            _ => here.ok_or(Refused::Copy),
        }
    }

    /// The finger is off and no fling carries the picture: it comes to rest
    /// on a whole row.
    pub fn settle(&self, session: SessionId) -> Option<View> {
        let (view, ask) = self.model.lock().showings.get_mut(&session)?.settle();
        if let Some(to) = ask {
            self.send(Call::Scroll { session, to });
        }
        self.pictures_moved();
        Some(view)
    }
}

/// `Attach` for a showing, answered to the host's thread with the try it
/// was asked in.
/// A mouse event over the middle of the finger's cell. The engine wants
/// pixels and the cell they are measured in; a cell of one by one makes
/// the finger's cell the pixel.
fn mouse_at(kind: MouseKind, button: MouseButton, col: u16, row: u16) -> InputEvent {
    InputEvent::Mouse(MouseInput {
        kind,
        button,
        mods: 0,
        x: f32::from(col) + 0.5,
        y: f32::from(row) + 0.5,
        cell_width: 1.0,
        cell_height: 1.0,
    })
}

fn attach(model: &Mutex<HostModel>, to_worker: &Sender<Msg>, client: &Client, attempt: Attempt, session: SessionId) {
    let (cols, rows, cell) = {
        let mut model = model.lock();
        let Some(showing) = model.showings.get_mut(&session) else { return };
        showing.attaching = true;
        showing.detached = false;
        (showing.cols, showing.rows, showing.cell)
    };
    let to_worker = to_worker.clone();
    client.request_with(
        Call::Attach {
            session,
            cols,
            rows,
            // The pace is the link's: each screen waits for the ack of the
            // last.
            interval_ms: None,
            observer: false,
            overscan: overscan(rows),
            // The phone's own cell, once its view has said it: a
            // showing that names none leaves the session's as it was.
            cell: cell.map(crate::types::CellSize::wire),
        },
        move |result| {
            let _ = to_worker.send(Msg::Attached(attempt, session, result));
        },
    );
}

/// A wait the link asked for: one of every link's, or the end of a trip's
/// grace.
enum Due {
    Link(Timer),
    Grace(u64),
    /// A picture still on its way is due its frame (`Pictures::due`).
    Frames,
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
    /// The pictures this host's screens name and whether its daemon can be
    /// asked for them, as the store was last told.
    named: (Vec<Named>, bool),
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
                self.link(match due {
                    Due::Link(timer) => common::Event::Fired(timer, SystemTime::now()).into(),
                    Due::Grace(trip) => Event::GraceOver(trip),
                    Due::Frames => {
                        let host = self.fingerprint;
                        self.inner.pictures.act(|pictures, now| pictures.frames_due(host, now));
                        continue;
                    }
                });
            }
            self.pictures();
        }
        self.model.lock().client = None;
        // From here nothing more is handed to this thread to tell; what
        // was handed already — a copy to let go — is told before it goes.
        self.inner.pictures.ended(self.fingerprint);
        for msg in self.inbox.try_iter() {
            if let Msg::Tell(told) = msg {
                self.tell(told);
            }
        }
        self.inner.online(&self.host, false);
    }

    fn tell(&self, told: Tell) {
        match told {
            Tell::Redraw(session) => self.inner.listener.screen_changed(self.host.clone(), session.0),
            Tell::Dropped(picture) => self.inner.listener.picture_dropped(picture),
            Tell::Viewed => self.inner.listener.picture_view_changed(),
        }
    }

    /// After whatever just happened — a screen, a swipe, the link — the
    /// store hears what this host's screens name of pictures, if that
    /// moved, and the thread wakes when the first of those still on their
    /// way is due its frame. Nearly every pass finds nothing moved.
    fn pictures(&mut self) {
        let host = self.fingerprint;
        let named = self.model.lock().pictures();
        if named != self.named {
            self.named.clone_from(&named);
            let (named, serving) = named;
            self.inner.pictures.act(|pictures, now| pictures.named(host, named, serving, now));
        }
        self.timers.retain(|(_, due)| !matches!(due, Due::Frames));
        if let Some(wait) = self.inner.pictures.due_in(host) {
            self.timers.push((Instant::now() + wait, Due::Frames));
        }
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
                self.inner.pictures.interrupted(self.fingerprint);
                self.link(common::Event::Closed { attempt, intended, at: SystemTime::now() }.into());
            }
            Msg::Synced(attempt, result) if current(&self.model, attempt) => self.synced(attempt, result),
            Msg::Attached(attempt, session, result) if current(&self.model, attempt) => self.attached(session, result),
            Msg::Picture(attempt, asked, result) if current(&self.model, attempt) => {
                let host = self.fingerprint;
                self.inner.pictures.act(|pictures, now| pictures.answered(host, asked, result, now));
            }
            Msg::Tell(told) => self.tell(told),
            // Looked at after every message (`run`).
            Msg::Pictures => {}
            // News of a try that is over says nothing about the one now.
            Msg::Reached(..) | Msg::Client(..) | Msg::Synced(..) | Msg::Attached(..) | Msg::Picture(..) | Msg::Stop => {
            }
        }
    }

    /// An event of the link, and what its core says to do.
    fn link(&mut self, event: Event) {
        let (before, effects, after, entry) = {
            let mut model = self.model.lock();
            let shown = |link: &molf_core::link::Link| HostStatus::of(link);
            let (before, serving) = (shown(&model.link), model.link.connected());
            let effects = model.link.apply(event);
            // Serving again: what was typed in the gap goes first, under the
            // lock, so that nothing typed after it overtakes it.
            if !serving && let Some(client) = model.serving() {
                for (session, incarnation, event) in model.held.release(Instant::now()) {
                    client.input(session, incarnation, event);
                }
            }
            (before, effects, shown(&model.link), crate::activity::of_link(&self.host, &model.link))
        };
        for effect in effects {
            self.carry_out(effect);
        }
        // What the phone shows of the host moved — a state, or a try begun
        // or over.
        if before != after {
            self.inner.listener.hosts_changed();
        }
        // The same standing as an Activity entry: put in place of the last,
        // so one that stayed the same says nothing.
        self.inner.link_entry(&self.host, entry);
    }

    fn carry_out(&mut self, effect: Effect) {
        match effect {
            // Never `replace`: that is the window's word to a daemon of
            // another build, which the phone does not reach.
            Effect::Link(common::Effect::Connect { attempt, .. }) => self.connect(attempt),
            Effect::Link(common::Effect::Schedule(timer, wait)) => {
                self.timers.push((Instant::now() + wait, Due::Link(timer)))
            }
            Effect::Link(common::Effect::Disconnect) => {
                self.model.lock().client = None;
                self.inner.pictures.interrupted(self.fingerprint);
            }
            Effect::Link(common::Effect::Subscribe(attempt)) => {
                let Some(client) = self.model.lock().client.clone() else { return };
                // Ahead of anything spawned or typed from here: what a
                // program started from the phone hears its colours are.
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
                // (orca's issue 5049): the answer is what proves it.
                let to_self = self.to_self.clone();
                let pinging = std::thread::Builder::new().name("ping".into()).spawn(move || {
                    let alive = !matches!(client.call_blocking(Call::ConnectionStats, PING_WAIT), CallResult::Error(_));
                    let _ = to_self.send(Msg::Link(Event::Pinged(attempt, alive)));
                });
                if let Err(error) = pinging {
                    tracing::warn!(host = %self.fingerprint.short(), "the connection not checked: no thread: {error}");
                }
            }
            Effect::Link(common::Effect::Changed) => {
                let online = self.model.lock().link.connected();
                self.inner.online(&self.host, online);
            }
            Effect::Resume { whole } => self.resume(whole),
            Effect::Detach => self.detach(),
            Effect::Grace(trip, wait) => self.timers.push((Instant::now() + wait, Due::Grace(trip))),
        }
    }

    /// Try `attempt`, off this thread: the handshakes block, and the link
    /// may give up on the try meanwhile.
    fn connect(&self, attempt: Attempt) {
        let (addrs, identity, fingerprint, to_self) =
            (self.addrs.clone(), self.identity.clone(), self.fingerprint, self.to_self.clone());
        let name = format!("molf-android/{} {}", env!("CARGO_PKG_VERSION"), self.inner.device_name);
        // When each try starts, beside "not reached" and "connected": a
        // restart's retry landing at 2 s instead of 0.5 s (emulator,
        // 2026-10-23) was not explained by the log without it.
        tracing::info!(host = %fingerprint.short(), attempt, addrs = addrs.len(), "trying");
        let tried = to_self.clone();
        let trying = std::thread::Builder::new().name(format!("try {}", fingerprint.short())).spawn(move || {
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
            let _ = tried.send(msg);
        });
        // A try that never started is a try that failed: unheard, the link
        // would wait for its outcome for good.
        if let Err(error) = trying {
            tracing::warn!(host = %fingerprint.short(), "not tried: no thread: {error}");
            let failure = Failure::Unreachable(format!("no thread to try on: {error}"));
            let _ = to_self.send(Msg::Link(common::Event::Failed(attempt, failure, SystemTime::now()).into()));
        }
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
        let typist = self.model.lock().typist.clone();
        let client = match Client::start_typing(
            framed,
            hello,
            Box::new(move |event| {
                let _ = events.send(Msg::Client(attempt, event));
            }),
            typist,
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
        self.inner.pictures.connected(self.fingerprint, &client.hello.run, self.caller(attempt, &client));
        {
            // The try was the current one (checked before the client was
            // started): this is the connection the typist speaks through.
            client.typing_here();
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

    /// How the pictures' calls reach the daemon over `client` (`Carrier`):
    /// queued on the connection, and answered to this thread as a message
    /// of try `attempt` — never on the connection's own thread, under
    /// whatever the caller holds. The connection is not kept alive by it.
    fn caller(&self, attempt: Attempt, client: &Arc<Client>) -> crate::pictures::Caller {
        let (client, to_self) = (Arc::downgrade(client), self.to_self.clone());
        Box::new(move |call, asked| {
            let Some(client) = client.upgrade() else { return };
            match asked {
                Some(asked) => {
                    let to_self = to_self.clone();
                    client.request_with(call, move |result| {
                        let _ = to_self.send(Msg::Picture(attempt, asked, result));
                    });
                }
                // Nothing to do about the answer, whatever it is.
                None => client.send(call),
            }
        })
    }

    /// The daemon's state came: the list into the core, the showings
    /// of sessions the daemon no longer has are over, and the rest is taken
    /// as a change would be.
    fn synced(&mut self, attempt: Attempt, result: CallResult) {
        let synced = match result {
            CallResult::State(state) => {
                let sessions = &state.sessions;
                tracing::info!(host = %self.fingerprint.short(), sessions = sessions.len(), "state received");
                self.model.lock().showings.retain(|id, _| sessions.iter().any(|s| s.id == *id));
                self.take_state(StateChange {
                    conditions: None,
                    voice: Some(state.voice),
                    name: Some(state.name.clone()),
                    extra_keys: state.extra_keys.clone(),
                });
                self.inner.synced(&self.host, state);
                Ok(())
            }
            CallResult::Error(error) => Err(Some(error)),
            _ => Err(None),
        };
        self.link(common::Event::Synced(attempt, synced, SystemTime::now()).into());
    }

    /// What the phone shows of its daemon besides the list. The conditions
    /// are the window's to show.
    fn take_state(&mut self, change: StateChange) {
        if let Some(name) = change.name.filter(|name| !name.is_empty()) {
            self.inner.named(&self.host, &name);
            self.model.lock().name = Some(name);
            self.inner.listener.hosts_changed();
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
    }

    /// The showings let go for the background: the daemon stops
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
                    showing.told(&delta);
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
                    // Out of step: a full screen is the way back.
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
            Update::InputRejected { session, error, .. } => {
                tracing::warn!(session = session.0, "input rejected: {error}");
                self.inner.say(crate::activity::refusal(crate::activity::refused(&error, Refused::Input)));
            }
            update @ (Update::SessionAdded { .. }
            | Update::SessionChanged { .. }
            | Update::SessionRemoved { .. }
            | Update::Presence { .. }
            | Update::Meta(_)) => {
                if let Update::SessionRemoved { session } = &update {
                    self.model.lock().showings.remove(session);
                }
                self.inner.updated(&self.host, update);
            }
            Update::DevicePaired { .. }
            | Update::PairingClosed { .. }
            | Update::OpenWindow { .. }
            | Update::Clipboard { .. }
            | Update::DaemonSettings(_)
            // The daemon stopping on purpose is the window's switch;
            // to the phone its close says it, and the link tries for the
            // next one.
            | Update::ShuttingDown
            // The typist's, taken by the connection itself.
            | Update::InputTaken { .. } => {}
            // The daemon leaves for another and its sessions stay, as in the
            // window: typing is held for the next one, which is tried for at
            // once, and the host looks connected for a moment longer.
            Update::Restarting => {
                self.model.lock().held.start(Instant::now());
                self.link(common::Event::Restart.into());
            }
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
                    showing.told(&screen);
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
                    // Gone, if the daemon says so; otherwise it could not
                    // be shown, which is another thing to be told.
                    let why = match &other {
                        CallResult::Error(error) => crate::activity::refused(error, Refused::Show),
                        _ => Refused::Show,
                    };
                    self.inner.say(crate::activity::refusal(why));
                    return;
                }
            }
        }
        self.inner.listener.screen_changed(self.host.clone(), session.0);
    }
}

/// Every address at once; the first handshake wins. Blocks up to
/// `CONNECT_TIMEOUT`. A daemon that answered and refused the phone's
/// certificate on any address is the answer when none let it in.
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
