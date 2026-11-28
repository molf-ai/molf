//! What a person typed and the daemon has not said it took (D361).
//!
//! A connection that breaks takes with it whatever was written to it and
//! not delivered — and for the seconds before anybody notices the break,
//! everything typed. The typist is what outlives the connection: one per
//! host, it numbers every `Input` in one row across the connections made
//! to that host and keeps what a person meant to type until the daemon
//! says it has it (`Update::InputTaken`). The next connection begins by
//! saying who types and sending again what was kept; the daemon remembers
//! the last number it took from this typist and drops what it already
//! has. Eternal Terminal and VS Code's remote number and resend the same
//! way.
//!
//! Sent again only to the same start of the daemon: another one has no
//! memory of what the last took, and a line typed twice into a shell is
//! worse than a line lost. And only whole: a part of what was typed —
//! the end of a command without its beginning — is never sent.

use std::{
    collections::VecDeque,
    hash::{BuildHasher, Hasher},
    time::{Duration, Instant},
};

use molf_proto::{Input, InputEvent, KeyAction, SessionId};
use parking_lot::Mutex;

/// How long what was typed is worth sending again. A link that comes back
/// within a minute finds the person still at the line they were typing;
/// later, an Enter arriving on its own is a surprise, not a rescue.
pub const KEEP: Duration = Duration::from_secs(60);

/// The most that is kept, in events. A person does not type this much
/// unanswered; a paste counts as one, and its size is the daemon's to
/// refuse.
const MOST: usize = 4096;

struct Typed {
    input: Input,
    at: Instant,
}

#[derive(Default)]
struct State {
    next: u64,
    kept: VecDeque<Typed>,
    /// More was typed unanswered than is kept: what is kept has a hole in
    /// it, and none of it is sent again. Over once the daemon has taken
    /// everything typed so far.
    holed: bool,
    /// The start of the daemon the kept input was sent to.
    run: Option<String>,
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
        if self.id.is_some() && meant(input.event()) && !state.holed {
            if state.kept.len() >= MOST {
                state.kept.clear();
                state.holed = true;
            } else {
                state.kept.push_back(Typed { input: input.clone(), at: now });
            }
        }
        let id = input.input_id();
        send(input);
        id
    }

    /// The daemon took everything up to `upto`.
    pub(crate) fn taken(&self, upto: u64) {
        let mut state = self.state.lock();
        while state.kept.front().is_some_and(|typed| typed.input.input_id() <= upto) {
            state.kept.pop_front();
        }
        if upto >= state.next {
            state.holed = false;
        }
    }

    /// A connection to the daemon's start `run` begins at `now`: what goes
    /// to it first. Everything kept, in the order typed — unless the
    /// daemon is another one, or the oldest of it is past [`KEEP`]: then
    /// nothing, and nothing is kept.
    pub(crate) fn again(&self, run: &str, now: Instant, mut send: impl FnMut(Input)) {
        let mut state = self.state.lock();
        let same = state.run.as_deref().is_none_or(|last| last == run);
        let fresh = state.kept.front().is_none_or(|typed| now.saturating_duration_since(typed.at) < KEEP);
        state.run = Some(run.to_string());
        if !same || !fresh || state.holed {
            state.kept.clear();
            state.holed = false;
            return;
        }
        for typed in &state.kept {
            send(typed.input.clone());
        }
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

    fn text(text: &str) -> InputEvent {
        InputEvent::Text { text: text.into() }
    }

    fn type_(typist: &Typist, word: &str, now: Instant) -> u64 {
        typist.typed(SessionId(1), 1, text(word), now, |_| {})
    }

    fn again(typist: &Typist, run: &str, now: Instant) -> Vec<u64> {
        let mut sent = Vec::new();
        typist.again(run, now, |input| sent.push(input.input_id()));
        sent
    }

    /// What the daemon has not taken goes to the next connection, in
    /// order, with the numbers it had; what it took does not.
    #[test]
    fn what_was_not_taken_is_sent_again() {
        let (typist, t0) = (Typist::new(), Instant::now());
        assert!(again(&typist, "run", t0).is_empty());
        let ids: Vec<u64> = ["a", "b", "c"].iter().map(|word| type_(&typist, word, t0)).collect();
        assert_eq!(ids, [1, 2, 3]);
        typist.taken(1);
        assert_eq!(again(&typist, "run", t0 + Duration::from_secs(5)), [2, 3]);
        // And again, if that connection broke too before an answer.
        assert_eq!(again(&typist, "run", t0 + Duration::from_secs(9)), [2, 3]);
        typist.taken(3);
        assert!(again(&typist, "run", t0 + Duration::from_secs(10)).is_empty());
        assert_eq!(type_(&typist, "d", t0), 4, "the row goes on across connections");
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
    fn old_input_takes_the_rest_with_it() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "run", t0);
        type_(&typist, "rm -rf", t0);
        type_(&typist, " build", t0 + KEEP - Duration::from_secs(1));
        assert!(again(&typist, "run", t0 + KEEP).is_empty());
    }

    /// The mouse, the focus and a key let go are numbered and not kept.
    #[test]
    fn only_what_was_meant_is_kept() {
        let (typist, t0) = (Typist::new(), Instant::now());
        again(&typist, "run", t0);
        typist.typed(SessionId(1), 1, InputEvent::Focus { focused: true }, t0, |_| {});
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
        typist.taken(last);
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
