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
//! size and with the rights of that showing — or, if the person types
//! there before that, right before what they type; the daemon remembers
//! the last number it took from this typist for each session and drops
//! what it already has. Eternal Terminal and VS Code's remote number and
//! resend the same way.
//!
//! What is kept for a session is one unbroken run of what was typed into
//! it, and what of it did not go into this connection goes again whole or
//! not at all — the end of a command without its beginning is not what
//! was typed. Four things let it go, each judged at the moment it would be
//! sent, and said to the person ([`Again::Lost`]): another start of the
//! daemon, which has no memory of what the last took, and a line typed
//! twice into a shell is worse than a line lost; its oldest input past
//! [`KEEP`]; input that went into [`TRIES`] connections and was taken by
//! none — it may be what breaks them; and more typed unanswered than is
//! kept ([`MOST`]).

use std::{
    collections::{HashMap, VecDeque},
    hash::{BuildHasher, Hasher},
    time::{Duration, Instant},
};

use molf_proto::{Input, InputEvent, SessionId};
use parking_lot::Mutex;

/// How long what was typed is worth sending again. A link that comes back
/// within a minute and a half finds the person still at the line they
/// were typing; later, an Enter arriving on its own is a surprise, not a
/// rescue. No shorter, because a link that died has to be found out
/// first: TCP does that in a quarter of a minute
/// (`molf_platform::socket::notice_a_dead_link`), but `ssh` may take a
/// whole one (`reach::Ssh`), and then the connection is made again (D362).
pub const KEEP: Duration = Duration::from_secs(90);

/// The most that is kept for one session, in events. A person does not
/// type this much unanswered; a paste counts as one, and its size is the
/// wire's and the session's to refuse.
const MOST: usize = 4096;

/// How many connections an input goes into with the daemon taking nothing
/// of it. Past that it is what ends them — or the daemon will never take
/// it — and it is let go.
const TRIES: u32 = 3;

struct Typed {
    input: Input,
    at: Instant,
    /// Connections it went into.
    sends: u32,
    /// The last of them; none, typed into a connection already gone.
    into: Option<u64>,
}

/// What is kept for one session: an unbroken run of what was typed into
/// it, after everything the daemon took.
#[derive(Default)]
struct Stream {
    kept: VecDeque<Typed>,
    /// More was typed unanswered than is kept: nothing is kept until the
    /// daemon has taken as far as was typed, or what is kept would have a
    /// hole in it.
    gap: Option<Gap>,
}

/// What was typed into a session and not kept.
struct Gap {
    /// The last of it, without what it carried.
    upto: u64,
    incarnation: u32,
    /// When that was typed: a hole grows old like what it swallowed.
    at: Instant,
    /// The connection it went into, or which was told that it is lost.
    into: Option<u64>,
}

#[derive(Default)]
struct State {
    next: u64,
    streams: HashMap<SessionId, Stream>,
    /// The start of the daemon the kept input was sent to.
    run: Option<String>,
    /// Counts the connections made.
    connections: u64,
    /// The connection whoever holds the typist took for its own
    /// (`accept`): the one that sends again. Not simply the last made — a
    /// try at connecting that was given up on for a newer one may finish
    /// after it, and nobody speaks through that.
    live: u64,
    /// The first connection to this start of the daemon: input typed into
    /// an earlier one was for another daemon.
    run_since: u64,
}

/// Input that was let go: enough of it to tell the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lost {
    pub input_id: u64,
    pub session: SessionId,
    pub incarnation: u32,
}

/// What becomes, on a new connection, of a session's input that did not
/// go into it.
#[derive(Debug, PartialEq)]
pub(crate) enum Again {
    Nothing,
    /// It goes, in this order.
    Send(Vec<Input>),
    Lost(Lost),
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

    /// What a person did on `connection`, numbered and — if it is theirs
    /// to lose — kept; `send` puts it on its way and says whether it went.
    /// Under one lock with the numbering: input is taken by the daemon in
    /// the order of its numbers, and two threads typing must not send
    /// theirs the other way round.
    pub(crate) fn typed(
        &self,
        connection: u64,
        session: SessionId,
        incarnation: u32,
        event: InputEvent,
        now: Instant,
        send: impl FnOnce(Input) -> bool,
    ) -> u64 {
        let mut state = self.state.lock();
        state.next += 1;
        let input = Input(state.next, session, incarnation, event);
        let id = input.input_id();
        if self.id.is_none() || !input.event().typed() {
            send(input);
            return id;
        }
        // Typed into a connection to a start of the daemon that is no
        // longer the one spoken to — the window held the old client a
        // moment longer: it goes where it was typed, and is not for the
        // new daemon to be sent.
        if connection < state.run_since {
            send(input);
            return id;
        }
        let kept = match state.streams.get(&session) {
            Some(stream) => stream.gap.is_none() && stream.kept.len() < MOST,
            None => true,
        };
        let stream = state.streams.entry(session).or_default();
        if kept {
            let went = send(input.clone());
            stream.kept.push_back(Typed { input, at: now, sends: u32::from(went), into: went.then_some(connection) });
        } else {
            let went = send(input);
            // What was kept goes with it: a run with its end missing is
            // not sent either. If all of it went into this connection,
            // this connection needs no telling; anything of an earlier
            // one is lost with it, and the next look says so.
            let here = went && stream.kept.iter().all(|typed| typed.into == Some(connection));
            let here = here && stream.gap.as_ref().is_none_or(|gap| gap.into == Some(connection));
            stream.kept.clear();
            stream.gap = Some(Gap { upto: id, incarnation, at: now, into: here.then_some(connection) });
        }
        id
    }

    /// The daemon took everything typed into `session` up to `upto`.
    pub(crate) fn taken(&self, session: SessionId, upto: u64) {
        let mut state = self.state.lock();
        let Some(stream) = state.streams.get_mut(&session) else { return };
        while stream.kept.front().is_some_and(|typed| typed.input.input_id() <= upto) {
            stream.kept.pop_front();
        }
        if stream.gap.as_ref().is_some_and(|gap| upto >= gap.upto) {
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

    /// A connection is made: its number. Nothing else yet — whether it
    /// is the one spoken through is its holder's to say (`accept`).
    pub(crate) fn begin(&self) -> u64 {
        let mut state = self.state.lock();
        state.connections += 1;
        state.connections
    }

    /// Whoever holds the typist took `connection`, to the daemon's start
    /// `run`, for its own at `now`: from here on it is the one that sends
    /// again. Returns what was let go here, one of each session for the
    /// telling: all of it, when this is another start than the last
    /// accepted connection's, which knows nothing of what that one took;
    /// and what has grown old meanwhile — its session may be gone, and
    /// would never be attached to be told of.
    pub(crate) fn accept(&self, connection: u64, run: &str, now: Instant) -> Vec<Lost> {
        let mut state = self.state.lock();
        state.live = connection;
        let same = state.run.as_deref().is_none_or(|last| last == run);
        state.run = Some(run.to_string());
        if !same {
            state.run_since = connection;
        }
        let keep = self.keep;
        let mut lost = Vec::new();
        state.streams.retain(|session, stream| {
            let oldest = stream.kept.front().map(|typed| typed.at).or(stream.gap.as_ref().map(|gap| gap.at));
            let stale = oldest.is_some_and(|at| now.saturating_duration_since(at) >= keep);
            if same && !stale {
                return true;
            }
            lost.extend(stream.oldest(*session));
            false
        });
        lost
    }

    /// `connection` is about to say something to `session` at `now` — it
    /// attaches to it, or (`before`) sends input of that number: what
    /// becomes of the session's input that did not go into this
    /// connection. Judged here, when it would go, not when the connection
    /// began — the session may be shown minutes after it.
    pub(crate) fn again(&self, connection: u64, session: SessionId, before: Option<u64>, now: Instant) -> Again {
        let mut state = self.state.lock();
        // Only the connection spoken through sends anything again. An
        // older one still alive — not yet known to be dead — would send it
        // back, and the two would count each other's sends until the
        // input was taken for one no connection survives.
        if connection != state.live {
            return Again::Nothing;
        }
        let Some(stream) = state.streams.get_mut(&session) else { return Again::Nothing };
        // A hole from another connection: what fell into it may never
        // have arrived, and cannot be sent.
        if let Some(gap) = &mut stream.gap
            && gap.into != Some(connection)
        {
            gap.into = Some(connection);
            return Again::Lost(Lost { input_id: gap.upto, session, incarnation: gap.incarnation });
        }
        let earlier =
            |typed: &Typed| typed.into != Some(connection) && before.is_none_or(|id| typed.input.input_id() < id);
        let Some(oldest) = stream.kept.iter().find(|typed| earlier(typed)) else { return Again::Nothing };
        let stale = now.saturating_duration_since(oldest.at) >= self.keep;
        let spent = stream.kept.iter().any(|typed| earlier(typed) && typed.sends >= TRIES);
        if stale || spent {
            let lost = Lost { input_id: oldest.input.input_id(), session, incarnation: oldest.input.incarnation() };
            stream.kept.retain(|typed| !earlier(typed));
            return Again::Lost(lost);
        }
        let mut inputs = Vec::new();
        for typed in stream.kept.iter_mut().filter(|typed| earlier(typed)) {
            typed.sends += 1;
            typed.into = Some(connection);
            inputs.push(typed.input.clone());
        }
        Again::Send(inputs)
    }
}

impl Stream {
    /// The oldest of what is held for `session`, kept or fallen into a
    /// hole.
    fn oldest(&self, session: SessionId) -> Option<Lost> {
        let kept = self.kept.front().map(|typed| (typed.input.input_id(), typed.input.incarnation()));
        let gap = self.gap.as_ref().map(|gap| (gap.upto, gap.incarnation));
        kept.or(gap).map(|(input_id, incarnation)| Lost { input_id, session, incarnation })
    }
}

impl Default for Typist {
    fn default() -> Self {
        Self::new()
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

    /// A typist and the connections it makes, one after another.
    struct Desk {
        typist: Typist,
        connection: u64,
    }

    impl Desk {
        fn new() -> Self {
            let typist = Typist::new();
            let connection = typist.begin();
            assert!(typist.accept(connection, "run", Instant::now()).is_empty());
            Self { typist, connection }
        }

        /// The link broke and a connection was made again.
        fn reconnect(&mut self) {
            self.reconnect_at(Instant::now());
        }

        /// As `reconnect`, at `now`: old input is judged by it.
        fn reconnect_at(&mut self, now: Instant) -> Vec<Lost> {
            self.connection = self.typist.begin();
            self.typist.accept(self.connection, "run", now)
        }

        fn type_into(&self, session: SessionId, word: &str, now: Instant) -> u64 {
            self.typist.typed(self.connection, session, 1, text(word), now, |_| true)
        }

        fn type_(&self, word: &str, now: Instant) -> u64 {
            self.type_into(ONE, word, now)
        }

        /// The numbers that go again when this connection attaches to
        /// `session` at `now`; `None` when they were let go.
        fn attach(&self, session: SessionId, now: Instant) -> Option<Vec<u64>> {
            match self.typist.again(self.connection, session, None, now) {
                Again::Nothing => Some(Vec::new()),
                Again::Send(inputs) => Some(inputs.iter().map(Input::input_id).collect()),
                Again::Lost(_) => None,
            }
        }
    }

    /// What the daemon has not taken goes to the next connection, in
    /// order, with the numbers it had; what it took does not, and what
    /// went into this connection does not go into it twice.
    #[test]
    fn what_was_not_taken_is_sent_again() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let ids: Vec<u64> = ["a", "b", "c"].iter().map(|word| desk.type_(word, t0)).collect();
        assert_eq!(ids, [1, 2, 3]);
        assert_eq!(desk.attach(ONE, t0), Some(vec![]), "they went into this connection");
        desk.typist.taken(ONE, 1);
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0 + Duration::from_secs(5)), Some(vec![2, 3]));
        assert_eq!(desk.attach(ONE, t0), Some(vec![]), "once a connection");
        desk.typist.taken(ONE, 3);
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0 + Duration::from_secs(10)), Some(vec![]));
        assert_eq!(desk.type_("d", t0), 4, "the row goes on across connections");
    }

    /// Typed on the new connection before its session is attached: what
    /// was kept goes just before it, and not the new input itself.
    #[test]
    fn what_was_kept_goes_before_what_is_typed_now() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let old = desk.type_("old", t0);
        desk.reconnect();
        let new = desk.type_("new", t0);
        let Again::Send(inputs) = desk.typist.again(desk.connection, ONE, Some(new), t0) else {
            panic!("it goes again")
        };
        assert_eq!(inputs.iter().map(Input::input_id).collect::<Vec<_>>(), [old]);
    }

    /// A key typed into the old connection after the new one was begun —
    /// the window still held the dead client for a moment — did not go
    /// into the new one, and is sent there: by the session's attaching, or
    /// before the next thing typed.
    #[test]
    fn what_was_typed_into_the_old_connection_late_still_goes() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let old = desk.connection;
        desk.reconnect();
        let late = desk.typist.typed(old, ONE, 1, text("late"), t0, |_| true);
        assert_eq!(desk.attach(ONE, t0), Some(vec![late]));

        desk.reconnect();
        desk.typist.taken(ONE, late);
        assert_eq!(desk.attach(ONE, t0), Some(vec![]));
        let later = desk.typist.typed(old, ONE, 1, text("later"), t0, |_| false);
        let next = desk.type_("next", t0);
        let Again::Send(inputs) = desk.typist.again(desk.connection, ONE, Some(next), t0) else { panic!("it goes") };
        assert_eq!(inputs.iter().map(Input::input_id).collect::<Vec<_>>(), [later]);
    }

    /// Two connections alive at once — the old one not yet known to be
    /// dead: only the newest sends anything again, so the two do not send
    /// the same input back and forth until it counts as one no connection
    /// survives.
    #[test]
    fn an_older_connection_sends_nothing_again() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let old = desk.connection;
        let id = desk.type_("a", t0);
        desk.reconnect();
        for _ in 0..TRIES * 2 {
            assert_eq!(desk.typist.again(old, ONE, None, t0), Again::Nothing);
        }
        assert_eq!(desk.attach(ONE, t0), Some(vec![id]));
    }

    /// Typed into a connection to a daemon that is no longer the one
    /// spoken to: not kept for the new one, which never had it coming.
    #[test]
    fn what_was_typed_for_another_daemon_late_is_not_for_this_one() {
        let (desk, t0) = (Desk::new(), Instant::now());
        let old = desk.connection;
        let new = desk.typist.begin();
        assert!(desk.typist.accept(new, "another", t0).is_empty());
        desk.typist.typed(old, ONE, 1, text("late"), t0, |_| true);
        assert_eq!(desk.typist.again(new, ONE, None, t0), Again::Nothing);
    }

    /// What has grown old by the time a connection is made is let go and
    /// told then: its session may be gone and never be attached.
    #[test]
    fn what_grew_old_is_told_when_the_connection_is_made() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let id = desk.type_("a", t0);
        let fresh = desk.type_into(TWO, "b", t0 + KEEP - Duration::from_secs(1));
        let lost = desk.reconnect_at(t0 + KEEP);
        assert_eq!(lost, [Lost { input_id: id, session: ONE, incarnation: 1 }]);
        assert_eq!(desk.attach(TWO, t0 + KEEP), Some(vec![fresh]));
    }

    /// Each session is a line of its own: what one took says nothing of
    /// the other, and one grown old does not take the other with it.
    #[test]
    fn sessions_are_kept_apart() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let old = desk.type_into(ONE, "old", t0);
        let new = desk.type_into(TWO, "new", t0 + KEEP - Duration::from_secs(1));
        desk.typist.taken(TWO, old);
        // Made in time; the sessions are shown too late for one of them.
        assert!(desk.reconnect_at(t0).is_empty());
        assert_eq!(desk.attach(ONE, t0 + KEEP), None);
        assert_eq!(desk.attach(TWO, t0 + KEEP), Some(vec![new]));
    }

    /// Another start of the daemon does not know what the last one took:
    /// nothing is sent to it, and the person is told of what went.
    #[test]
    fn another_daemon_is_sent_nothing() {
        let (desk, t0) = (Desk::new(), Instant::now());
        let id = desk.type_("a", t0);
        let connection = desk.typist.begin();
        let lost = desk.typist.accept(connection, "another", t0);
        assert_eq!(lost, [Lost { input_id: id, session: ONE, incarnation: 1 }]);
        assert_eq!(desk.typist.again(connection, ONE, None, t0), Again::Nothing);
    }

    /// Past a minute nothing is sent — judged when the session is shown,
    /// however long after the connection began — and the newer of it
    /// neither: the end of a line without its beginning is not what was
    /// typed.
    #[test]
    fn old_input_is_let_go_when_it_would_be_sent() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let first = desk.type_("rm -rf", t0);
        desk.type_(" build", t0 + KEEP - Duration::from_secs(1));
        // The connection is made in time; the session is shown too late.
        assert!(desk.reconnect_at(t0).is_empty());
        let lost = desk.typist.again(desk.connection, ONE, None, t0 + KEEP);
        assert_eq!(lost, Again::Lost(Lost { input_id: first, session: ONE, incarnation: 1 }));
        assert_eq!(desk.attach(ONE, t0 + KEEP), Some(vec![]), "all of it went");
    }

    /// Input that went into three connections and was taken by none is let
    /// go; connections it never went into — its session was not shown, or
    /// the connection was gone when it was typed — do not count.
    #[test]
    fn input_no_connection_survives_is_let_go() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let id = desk.typist.typed(desk.connection, ONE, 1, text("poison"), t0, |_| false);
        for _ in 0..10 {
            desk.reconnect();
        }
        for _ in 0..TRIES {
            desk.reconnect();
            assert_eq!(desk.attach(ONE, t0), Some(vec![id]));
        }
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0), None);
        assert_eq!(desk.attach(ONE, t0), Some(vec![]));
    }

    /// What was never sent — too large for the wire — is not kept, nor is
    /// what was typed into a session that is gone.
    #[test]
    fn refused_and_forgotten_input_is_not_kept() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let small = desk.type_("a", t0);
        let large = desk.type_("large", t0);
        desk.typist.refused(ONE, large);
        desk.type_into(TWO, "gone", t0);
        desk.typist.forget(TWO);
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0), Some(vec![small]));
        assert_eq!(desk.attach(TWO, t0), Some(vec![]));
    }

    /// The mouse, the focus and a key let go are numbered and not kept.
    #[test]
    fn only_what_was_meant_is_kept() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        desk.typist.typed(desk.connection, ONE, 1, InputEvent::Focus { focused: true }, t0, |_| true);
        let kept = desk.type_("a", t0);
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0), Some(vec![kept]));
    }

    /// More unanswered than is kept: nothing of the session is kept until
    /// the daemon has taken as far as was typed into it — whatever was
    /// typed elsewhere meanwhile — and a connection after that is told,
    /// once, that it is lost.
    #[test]
    fn more_than_is_kept_leaves_no_part_behind_and_is_told() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        for _ in 0..MOST {
            desk.type_("x", t0);
        }
        let last = desk.type_("y", t0);
        desk.type_into(TWO, "elsewhere", t0);
        assert_eq!(desk.attach(ONE, t0), Some(vec![]), "it went into this connection");
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0), None, "told");
        assert_eq!(desk.attach(ONE, t0), Some(vec![]), "once");
        desk.typist.taken(ONE, last - 1);
        let behind = desk.type_("still behind the hole", t0);
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0), None);
        desk.typist.taken(ONE, behind);
        let next = desk.type_("kept", t0);
        desk.reconnect();
        assert_eq!(desk.attach(ONE, t0), Some(vec![next]));
    }

    /// The hole opens on a new connection while input of the old one is
    /// still kept: that goes with it, and the new connection is told —
    /// though the input that opened the hole went into it.
    #[test]
    fn a_hole_that_takes_an_older_connections_input_is_told() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        for _ in 0..MOST {
            desk.type_("x", t0);
        }
        desk.reconnect();
        desk.type_("the one too many", t0);
        assert_eq!(desk.attach(ONE, t0), None, "the old connection's input is lost, and said so");
        assert_eq!(desk.attach(ONE, t0), Some(vec![]));
    }

    /// A try at connecting that was given up on finishes after the one
    /// that replaced it: its connection is the last made and nobody's.
    /// The one that was accepted goes on sending again.
    #[test]
    fn a_connection_made_later_and_never_accepted_changes_nothing() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        let id = desk.type_("a", t0);
        desk.reconnect();
        let stray = desk.typist.begin();
        assert_eq!(desk.typist.again(stray, ONE, None, t0), Again::Nothing);
        assert_eq!(desk.attach(ONE, t0), Some(vec![id]));
    }

    /// A hole grows old like what fell into it.
    #[test]
    fn a_hole_grows_old() {
        let (mut desk, t0) = (Desk::new(), Instant::now());
        for _ in 0..=MOST {
            desk.type_("x", t0);
        }
        let lost = desk.reconnect_at(t0 + KEEP);
        assert_eq!(lost.len(), 1);
        assert_eq!(desk.attach(ONE, t0 + KEEP), Some(vec![]), "told when the connection was accepted");
    }

    /// A typist of one connection keeps nothing and is nobody to the daemon.
    #[test]
    fn a_passing_typist_only_numbers() {
        let (typist, t0) = (Typist::passing(), Instant::now());
        assert_eq!(typist.id(), None);
        let connection = typist.begin();
        typist.accept(connection, "run", t0);
        assert_eq!(typist.typed(connection, ONE, 1, text("a"), t0, |_| true), 1);
        assert_eq!(typist.again(connection + 1, ONE, None, t0), Again::Nothing);
    }
}
