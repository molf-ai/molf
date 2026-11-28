//! What a person typed and the daemon has not said it took (D361).
//!
//! A connection that breaks takes with it whatever was written to it and
//! not delivered — and for the seconds before anybody notices the break,
//! everything typed. The typist is what outlives the connection: one per
//! host, it numbers every `Input` in one row across the connections made
//! to that host and keeps what a person meant to type, session by session,
//! until the daemon says it has it (`Update::InputTaken`). The next
//! connection says who types, and sends a session's input again right
//! after it attaches to that session — so it lands as typing does, at the
//! size and with the rights of that showing; the daemon remembers the last
//! number it took from this typist for each session and drops what it
//! already has. Eternal Terminal and VS Code's remote number and resend
//! the same way.
//!
//! What is kept for a session is one unbroken run of what was typed into
//! it, and it goes again whole or not at all — the end of a command
//! without its beginning is not what was typed. Three things let it go,
//! each judged at the moment it would be sent, and each said to the
//! person once ([`Again::Lost`]): another start of the daemon, which has
//! no memory of what the last took, and a line typed twice into a shell
//! is worse than a line lost; its oldest input past [`KEEP`]; and input
//! that went to [`TRIES`] connections and was taken by none — it may be
//! what breaks them.

use std::{
    collections::{HashMap, VecDeque},
    hash::{BuildHasher, Hasher},
    time::{Duration, Instant},
};

use molf_proto::{Input, InputEvent, KeyAction, SessionId};
use parking_lot::Mutex;

/// How long what was typed is worth sending again. A link that comes back
/// within a minute finds the person still at the line they were typing;
/// later, an Enter arriving on its own is a surprise, not a rescue. A
/// broken link is noticed in a quarter of that (`Liveness` in `lib.rs`).
pub const KEEP: Duration = Duration::from_secs(60);

/// The most that is kept for one session, in events. A person does not
/// type this much unanswered; a paste counts as one, and its size is the
/// wire's and the session's to refuse.
const MOST: usize = 4096;

/// How many connections an input goes to with the daemon taking nothing
/// of it. Past that it is what ends them — or the daemon will never take
/// it — and it is let go.
const TRIES: u32 = 3;

struct Typed {
    input: Input,
    at: Instant,
    /// Connections it was sent on.
    sends: u32,
}

/// What is kept for one session: an unbroken run of what was typed into
/// it, after everything the daemon took.
#[derive(Default)]
struct Stream {
    kept: VecDeque<Typed>,
    /// More was typed unanswered than is kept, up to this number: nothing
    /// is kept until the daemon has taken that far, or what is kept would
    /// have a hole in it.
    gap: Option<u64>,
    /// The connection on which what is kept was last sent or let go.
    connection: u64,
}

#[derive(Default)]
struct State {
    next: u64,
    streams: HashMap<SessionId, Stream>,
    /// The start of the daemon the kept input was sent to.
    run: Option<String>,
    /// Counts the connections.
    connection: u64,
}

/// What becomes, on a new connection, of a session's input the last one
/// did not deliver.
#[derive(Debug, PartialEq)]
pub(crate) enum Again {
    Nothing,
    /// It goes again, in this order.
    Send(Vec<Input>),
    /// It was let go; the oldest of it, for whoever tells the person.
    Lost(Input),
}

pub struct Typist {
    /// What the daemon knows this typist by; `None` types on one connection
    /// only and is not told to the daemon.
    id: Option<u64>,
    keep: Duration,
    state: Mutex<State>,
}

impl Typist {
    /// A typist for every connection to one host, under a number no other
    /// has: the daemon tells typists apart by it and by nothing else.
    pub fn new() -> Self {
        Self::keeping(KEEP)
    }

    /// `new`, with its own idea of how long typing is worth sending
    /// again: a test's, which cannot wait a minute.
    pub fn keeping(keep: Duration) -> Self {
        // The standard library's own source of randomness for its hash
        // maps: a number per process and call, which is all this needs.
        let id = std::collections::hash_map::RandomState::new().build_hasher().finish();
        Self { id: Some(id), keep, state: Mutex::default() }
    }

    /// For one connection: numbers its input and keeps nothing.
    pub(crate) fn passing() -> Self {
        Self { id: None, keep: KEEP, state: Mutex::default() }
    }

    pub(crate) fn id(&self) -> Option<u64> {
        self.id
    }

    /// What a person did, numbered and — if it is theirs to lose — kept;
    /// `send` puts it on its way. Under one lock with the numbering:
    /// input is taken by the daemon in the order of its numbers, and two
    /// threads typing must not send theirs the other way round.
    pub(crate) fn typed(
        &self,
        session: SessionId,
        incarnation: u32,
        event: InputEvent,
        now: Instant,
        send: impl FnOnce(Input),
    ) -> u64 {
        let mut state = self.state.lock();
        state.next += 1;
        let input = Input(state.next, session, incarnation, event);
        let id = input.input_id();
        if self.id.is_some() && meant(input.event()) {
            // New on this connection: nothing of it is from an earlier one.
            let connection = state.connection;
            let stream = state.streams.entry(session).or_insert_with(|| Stream { connection, ..Stream::default() });
            if let Some(gap) = &mut stream.gap {
                *gap = id;
            } else if stream.kept.len() >= MOST {
                stream.kept.clear();
                stream.gap = Some(id);
            } else {
                stream.kept.push_back(Typed { input: input.clone(), at: now, sends: 1 });
            }
        }
        send(input);
        id
    }

    /// The daemon took everything typed into `session` up to `upto`.
    pub(crate) fn taken(&self, session: SessionId, upto: u64) {
        let mut state = self.state.lock();
        let Some(stream) = state.streams.get_mut(&session) else { return };
        while stream.kept.front().is_some_and(|typed| typed.input.input_id() <= upto) {
            stream.kept.pop_front();
        }
        if stream.gap.is_some_and(|gap| upto >= gap) {
            stream.gap = None;
        }
        if stream.kept.is_empty() && stream.gap.is_none() {
            state.streams.remove(&session);
        }
    }

    /// Input `id` for `session` was not sent and will not be: it is not
    /// kept.
    pub(crate) fn refused(&self, session: SessionId, id: u64) {
        if let Some(stream) = self.state.lock().streams.get_mut(&session) {
            stream.kept.retain(|typed| typed.input.input_id() != id);
        }
    }

    /// The session is gone: so is what was typed into it.
    pub(crate) fn forget(&self, session: SessionId) {
        self.state.lock().streams.remove(&session);
    }

    /// A connection to the daemon's start `run` begins. Another start than
    /// the last connection's knows nothing of what that one took: what is
    /// kept is let go, and the oldest of each session is returned for the
    /// telling.
    pub(crate) fn begin(&self, run: &str) -> Vec<Input> {
        let mut state = self.state.lock();
        state.connection += 1;
        let same = state.run.as_deref().is_none_or(|last| last == run);
        state.run = Some(run.to_string());
        if same {
            return Vec::new();
        }
        let lost = state.streams.values().filter_map(|stream| Some(stream.kept.front()?.input.clone())).collect();
        state.streams.clear();
        lost
    }

    /// The connection is about to say something to `session` at `now` —
    /// it attaches to it, or (`before`) sends input of that number: what
    /// becomes of the session's input from earlier connections. Asked once
    /// a connection for each session; and judged here, when it would go,
    /// not when the connection began — the session may be shown minutes
    /// after it.
    pub(crate) fn again(&self, session: SessionId, before: Option<u64>, now: Instant) -> Again {
        let mut state = self.state.lock();
        let connection = state.connection;
        let Some(stream) = state.streams.get_mut(&session) else { return Again::Nothing };
        if std::mem::replace(&mut stream.connection, connection) == connection {
            return Again::Nothing;
        }
        let earlier =
            stream.kept.iter().take_while(|typed| before.is_none_or(|id| typed.input.input_id() < id)).count();
        let Some(oldest) = stream.kept.front().filter(|_| earlier > 0) else { return Again::Nothing };
        let stale = now.saturating_duration_since(oldest.at) >= self.keep;
        let spent = stream.kept.iter().take(earlier).any(|typed| typed.sends >= TRIES);
        if stale || spent {
            let lost = oldest.input.clone();
            stream.kept.drain(..earlier);
            return Again::Lost(lost);
        }
        Again::Send(
            stream
                .kept
                .iter_mut()
                .take(earlier)
                .map(|typed| {
                    typed.sends += 1;
                    typed.input.clone()
                })
                .collect(),
        )
    }
}

impl Default for Typist {
    fn default() -> Self {
        Self::new()
    }
}

/// What a person would miss: a key going down, text, a paste. A key let
/// go, the mouse and the focus are of the moment they happened in; sent a
/// minute late they mean nothing, or something else.
fn meant(event: &InputEvent) -> bool {
    match event {
        InputEvent::Key(key) => key.action != KeyAction::Release,
        InputEvent::Text { .. } | InputEvent::Paste { .. } => true,
        InputEvent::Mouse(_) | InputEvent::Focus { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: SessionId = SessionId(1);
    const TWO: SessionId = SessionId(2);

    fn text(text: &str) -> InputEvent {
        InputEvent::Text { text: text.into() }
    }

    fn type_into(typist: &Typist, session: SessionId, word: &str, now: Instant) -> u64 {
        typist.typed(session, 1, text(word), now, |_| {})
    }

    fn type_(typist: &Typist, word: &str, now: Instant) -> u64 {
        type_into(typist, ONE, word, now)
    }

    /// The numbers that go again for `session` on a new connection that
    /// attaches to it at `now`; `None` when they were let go.
    fn reattach(typist: &Typist, session: SessionId, now: Instant) -> Option<Vec<u64>> {
        assert!(typist.begin("run").is_empty());
        match typist.again(session, None, now) {
            Again::Nothing => Some(Vec::new()),
            Again::Send(inputs) => Some(inputs.iter().map(Input::input_id).collect()),
            Again::Lost(_) => None,
        }
    }

    /// What the daemon has not taken goes to the next connection, in
    /// order, with the numbers it had; what it took does not.
    #[test]
    fn what_was_not_taken_is_sent_again() {
        let (typist, t0) = (Typist::new(), Instant::now());
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![]));
        let ids: Vec<u64> = ["a", "b", "c"].iter().map(|word| type_(&typist, word, t0)).collect();
        assert_eq!(ids, [1, 2, 3]);
        typist.taken(ONE, 1);
        assert_eq!(reattach(&typist, ONE, t0 + Duration::from_secs(5)), Some(vec![2, 3]));
        assert_eq!(typist.again(ONE, None, t0), Again::Nothing, "once a connection");
        typist.taken(ONE, 3);
        assert_eq!(reattach(&typist, ONE, t0 + Duration::from_secs(10)), Some(vec![]));
        assert_eq!(type_(&typist, "d", t0), 4, "the row goes on across connections");
    }

    /// Typed on the new connection before its session is attached: what
    /// was kept goes just before it, and not the new input itself.
    #[test]
    fn what_was_kept_goes_before_what_is_typed_now() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.begin("run");
        let old = type_(&typist, "old", t0);
        typist.begin("run");
        let new = type_(&typist, "new", t0);
        let Again::Send(inputs) = typist.again(ONE, Some(new), t0) else { panic!("it goes again") };
        assert_eq!(inputs.iter().map(Input::input_id).collect::<Vec<_>>(), [old]);
    }

    /// Each session is a line of its own: what one took says nothing of
    /// the other, and one grown old does not take the other with it.
    #[test]
    fn sessions_are_kept_apart() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.begin("run");
        let old = type_into(&typist, ONE, "old", t0);
        let new = type_into(&typist, TWO, "new", t0 + KEEP - Duration::from_secs(1));
        typist.taken(TWO, old);
        typist.begin("run");
        assert!(matches!(typist.again(ONE, None, t0 + KEEP), Again::Lost(lost) if lost.input_id() == old));
        let Again::Send(inputs) = typist.again(TWO, None, t0 + KEEP) else { panic!("fresh") };
        assert_eq!(inputs[0].input_id(), new);
    }

    /// Another start of the daemon does not know what the last one took:
    /// nothing is sent to it, and the person is told of what went.
    #[test]
    fn another_daemon_is_sent_nothing() {
        let (typist, t0) = (Typist::new(), Instant::now());
        assert!(typist.begin("one").is_empty());
        let id = type_(&typist, "a", t0);
        let lost = typist.begin("two");
        assert_eq!(lost.iter().map(Input::input_id).collect::<Vec<_>>(), [id]);
        assert_eq!(typist.again(ONE, None, t0), Again::Nothing);
    }

    /// Past a minute nothing is sent — judged when the session is shown,
    /// however long after the connection began — and the newer of it
    /// neither: the end of a line without its beginning is not what was
    /// typed.
    #[test]
    fn old_input_is_let_go_when_it_would_be_sent() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.begin("run");
        let first = type_(&typist, "rm -rf", t0);
        type_(&typist, " build", t0 + KEEP - Duration::from_secs(1));
        // The connection is made in time; the session is shown too late.
        typist.begin("run");
        assert!(matches!(typist.again(ONE, None, t0 + KEEP), Again::Lost(lost) if lost.input_id() == first));
        assert_eq!(reattach(&typist, ONE, t0 + KEEP), Some(vec![]), "all of it went");
    }

    /// Input that went to three connections and was taken by none is let
    /// go; connections it never went to — its session was not shown —
    /// do not count.
    #[test]
    fn input_no_connection_survives_is_let_go() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.begin("run");
        let id = type_(&typist, "poison", t0);
        for _ in 0..10 {
            // Connections that never show the session.
            typist.begin("run");
        }
        for _ in 1..TRIES {
            assert_eq!(reattach(&typist, ONE, t0), Some(vec![id]));
        }
        assert_eq!(reattach(&typist, ONE, t0), None);
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![]));
    }

    /// What was never sent — too large for the wire — is not kept, nor is
    /// what was typed into a session that is gone.
    #[test]
    fn refused_and_forgotten_input_is_not_kept() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.begin("run");
        let small = type_(&typist, "a", t0);
        let large = type_(&typist, "large", t0);
        typist.refused(ONE, large);
        type_into(&typist, TWO, "gone", t0);
        typist.forget(TWO);
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![small]));
        assert_eq!(typist.again(TWO, None, t0), Again::Nothing);
    }

    /// The mouse, the focus and a key let go are numbered and not kept.
    #[test]
    fn only_what_was_meant_is_kept() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.begin("run");
        typist.typed(ONE, 1, InputEvent::Focus { focused: true }, t0, |_| {});
        let kept = type_(&typist, "a", t0);
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![kept]));
    }

    /// More unanswered than is kept: nothing of the session is kept until
    /// the daemon has taken as far as was typed into it — whatever was
    /// typed elsewhere meanwhile.
    #[test]
    fn more_than_is_kept_leaves_no_part_behind() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.begin("run");
        for _ in 0..=MOST {
            type_(&typist, "x", t0);
        }
        let last = type_(&typist, "y", t0);
        type_into(&typist, TWO, "elsewhere", t0);
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![]));
        typist.taken(ONE, last - 1);
        type_(&typist, "still behind the hole", t0);
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![]));
        let caught_up = type_(&typist, "z", t0);
        typist.taken(ONE, caught_up);
        let next = type_(&typist, "kept", t0);
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![next]));
    }

    /// A typist of one connection keeps nothing and is nobody to the daemon.
    #[test]
    fn a_passing_typist_only_numbers() {
        let (typist, t0) = (Typist::passing(), Instant::now());
        assert_eq!(typist.id(), None);
        assert_eq!(type_(&typist, "a", t0), 1);
        assert_eq!(reattach(&typist, ONE, t0), Some(vec![]));
    }
}
