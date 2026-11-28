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
//! Sent again only to the same start of the daemon: another one has no
//! memory of what the last took, and a line typed twice into a shell is
//! worse than a line lost. Only whole: a part of what was typed into a
//! session — the end of a command without its beginning — is never sent.
//! And only a few times: input that broke one connection after another
//! is the reason they break.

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
/// broken link is noticed in a quarter of that (`LIVENESS` in `lib.rs`).
pub const KEEP: Duration = Duration::from_secs(60);

/// The most that is kept for one session, in events. A person does not
/// type this much unanswered; a paste counts as one, and its size is the
/// wire's and the session's to refuse.
const MOST: usize = 4096;

/// How many connections in a row the same input is sent to with nothing
/// of it taken. Past that it is what ends them — or the daemon will never
/// take it — and it is let go.
const TRIES: u32 = 3;

struct Typed {
    input: Input,
    at: Instant,
}

/// What is kept for one session.
#[derive(Default)]
struct Stream {
    kept: VecDeque<Typed>,
    /// More was typed unanswered than is kept: what is kept has a hole in
    /// it, and none of it is sent again. Over once nothing is kept.
    holed: bool,
}

#[derive(Default)]
struct State {
    next: u64,
    streams: HashMap<SessionId, Stream>,
    /// The start of the daemon the kept input was sent to.
    run: Option<String>,
    /// Connections begun since the daemon last took anything kept.
    tries: u32,
}

pub struct Typist {
    /// What the daemon knows this typist by; `None` types on one connection
    /// only and is not told to the daemon.
    id: Option<u64>,
    state: Mutex<State>,
}

impl Typist {
    /// A typist for every connection to one host, under a number no other
    /// has: the daemon tells typists apart by it and by nothing else.
    pub fn new() -> Self {
        // The standard library's own source of randomness for its hash
        // maps: a number per process and call, which is all this needs.
        let id = std::collections::hash_map::RandomState::new().build_hasher().finish();
        Self { id: Some(id), state: Mutex::default() }
    }

    /// For one connection: numbers its input and keeps nothing.
    pub(crate) fn passing() -> Self {
        Self { id: None, state: Mutex::default() }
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
        if self.id.is_some() && meant(input.event()) {
            let stream = state.streams.entry(session).or_default();
            if stream.kept.len() >= MOST {
                stream.kept.clear();
                stream.holed = true;
            } else if !stream.holed {
                stream.kept.push_back(Typed { input: input.clone(), at: now });
            }
        }
        let id = input.input_id();
        send(input);
        id
    }

    /// The daemon took everything typed into `session` up to `upto`.
    pub(crate) fn taken(&self, session: SessionId, upto: u64) {
        let mut state = self.state.lock();
        let next = state.next;
        let Some(stream) = state.streams.get_mut(&session) else { return };
        let before = stream.kept.len();
        while stream.kept.front().is_some_and(|typed| typed.input.input_id() <= upto) {
            stream.kept.pop_front();
        }
        let moved = stream.kept.len() != before;
        if stream.kept.is_empty() && (!stream.holed || upto >= next) {
            state.streams.remove(&session);
        }
        if moved {
            state.tries = 0;
        }
    }

    /// Input `id` for `session` was not sent and will not be: nothing of
    /// it is kept.
    pub(crate) fn refused(&self, session: SessionId, id: u64) {
        let mut state = self.state.lock();
        if let Some(stream) = state.streams.get_mut(&session) {
            stream.kept.retain(|typed| typed.input.input_id() != id);
        }
    }

    /// Whether anything typed waits for the daemon's word: a connection
    /// with nothing else to hear of has this to listen for.
    pub(crate) fn waits(&self) -> bool {
        self.state.lock().streams.values().any(|stream| !stream.kept.is_empty())
    }

    /// A connection to the daemon's start `run` begins at `now`: what is
    /// to go to it again, session by session, each in the order typed.
    /// Nothing for another daemon; nothing for a session whose oldest
    /// input is past [`KEEP`] or which has a hole; nothing at all once the
    /// same input has gone to [`TRIES`] connections untaken. What is not
    /// to go is not kept either.
    pub(crate) fn again(&self, run: &str, now: Instant) -> HashMap<SessionId, Vec<Input>> {
        let mut state = self.state.lock();
        let same = state.run.as_deref().is_none_or(|last| last == run);
        state.run = Some(run.to_string());
        state.tries += 1;
        if !same || state.tries > TRIES {
            state.streams.clear();
            state.tries = 0;
        }
        state.streams.retain(|_, stream| {
            !stream.holed && stream.kept.front().is_some_and(|typed| now.saturating_duration_since(typed.at) < KEEP)
        });
        if state.streams.is_empty() {
            state.tries = 0;
        }
        state
            .streams
            .iter()
            .map(|(session, stream)| (*session, stream.kept.iter().map(|typed| typed.input.clone()).collect()))
            .collect()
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

    /// The numbers to go again, for session one.
    fn again(typist: &Typist, run: &str, now: Instant) -> Vec<u64> {
        typist.again(run, now).remove(&ONE).unwrap_or_default().iter().map(Input::input_id).collect()
    }

    /// What the daemon has not taken goes to the next connection, in
    /// order, with the numbers it had; what it took does not.
    #[test]
    fn what_was_not_taken_is_sent_again() {
        let (typist, t0) = (Typist::new(), Instant::now());
        assert!(again(&typist, "run", t0).is_empty());
        let ids: Vec<u64> = ["a", "b", "c"].iter().map(|word| type_(&typist, word, t0)).collect();
        assert_eq!(ids, [1, 2, 3]);
        assert!(typist.waits());
        typist.taken(ONE, 1);
        assert_eq!(again(&typist, "run", t0 + Duration::from_secs(5)), [2, 3]);
        typist.taken(ONE, 3);
        assert!(!typist.waits());
        assert!(again(&typist, "run", t0 + Duration::from_secs(10)).is_empty());
        assert_eq!(type_(&typist, "d", t0), 4, "the row goes on across connections");
    }

    /// Each session is a line of its own: what one took says nothing of
    /// the other, and one grown old does not take the other with it.
    #[test]
    fn sessions_are_kept_apart() {
        let (typist, t0) = (Typist::new(), Instant::now());
        typist.again("run", t0);
        let old = type_into(&typist, ONE, "old", t0);
        let new = type_into(&typist, TWO, "new", t0 + KEEP - Duration::from_secs(1));
        typist.taken(ONE, new);
        assert!(typist.waits(), "the other session's is still kept");
        let _ = old;
        let other = type_into(&typist, ONE, "again", t0);
        let sent = typist.again("run", t0 + KEEP);
        assert!(!sent.contains_key(&ONE), "its oldest is a minute old: {other}");
        assert_eq!(sent[&TWO].iter().map(Input::input_id).collect::<Vec<_>>(), [new]);
    }

    /// Another start of the daemon does not know what the last one took:
    /// nothing is sent to it, and nothing after it either.
    #[test]
    fn another_daemon_is_sent_nothing() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "one", t0);
        type_(&typist, "a", t0);
        assert!(again(&typist, "two", t0).is_empty());
        assert!(again(&typist, "two", t0).is_empty(), "dropped, not put off");
    }

    /// Past a minute nothing is sent, the newer of it neither: the end of
    /// a line without its beginning is not what was typed.
    #[test]
    fn old_input_takes_the_rest_of_its_session_with_it() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "run", t0);
        type_(&typist, "rm -rf", t0);
        type_(&typist, " build", t0 + KEEP - Duration::from_secs(1));
        assert!(again(&typist, "run", t0 + KEEP).is_empty());
        assert!(!typist.waits());
    }

    /// Input that goes to one connection after another and is never taken
    /// is let go: it may be what ends them.
    #[test]
    fn input_no_connection_survives_is_let_go() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "run", t0);
        let id = type_(&typist, "poison", t0);
        for _ in 0..TRIES {
            assert_eq!(again(&typist, "run", t0), [id]);
        }
        assert!(again(&typist, "run", t0).is_empty());
        assert!(!typist.waits());
        // While the daemon takes some of it each time, it is not counted
        // against what is left.
        let ids: Vec<u64> = (0..TRIES * 2 + 1).map(|_| type_(&typist, "a", t0)).collect();
        for id in &ids[..ids.len() - 1] {
            assert!(!again(&typist, "run", t0).is_empty());
            typist.taken(ONE, *id);
        }
        assert_eq!(again(&typist, "run", t0), ids[ids.len() - 1..]);
    }

    /// What was never sent — too large for the wire — is not kept.
    #[test]
    fn refused_input_is_not_kept() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "run", t0);
        let small = type_(&typist, "a", t0);
        let large = type_(&typist, "large", t0);
        typist.refused(ONE, large);
        assert_eq!(again(&typist, "run", t0), [small]);
    }

    /// The mouse, the focus and a key let go are numbered and not kept.
    #[test]
    fn only_what_was_meant_is_kept() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "run", t0);
        typist.typed(ONE, 1, InputEvent::Focus { focused: true }, t0, |_| {});
        let kept = type_(&typist, "a", t0);
        assert_eq!(again(&typist, "run", t0), [kept]);
    }

    /// More unanswered than is kept: none of it is sent again, until the
    /// daemon has caught up with what is typed.
    #[test]
    fn more_than_is_kept_is_not_sent_in_part() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "run", t0);
        for _ in 0..=MOST {
            type_(&typist, "x", t0);
        }
        let last = type_(&typist, "y", t0);
        assert!(again(&typist, "run", t0).is_empty());
        typist.taken(ONE, last);
        let next = type_(&typist, "z", t0);
        assert_eq!(again(&typist, "run", t0), [next]);
    }

    /// A typist of one connection keeps nothing and is nobody to the daemon.
    #[test]
    fn a_passing_typist_only_numbers() {
        let (typist, t0) = (Typist::passing(), Instant::now());
        assert_eq!(typist.id(), None);
        assert_eq!(type_(&typist, "a", t0), 1);
        assert!(again(&typist, "run", t0).is_empty());
    }
}
