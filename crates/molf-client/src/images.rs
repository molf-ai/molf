//! The pictures of the screens a client shows (D363): which to ask the
//! daemon for, in which order and how much at a time, and which to keep.
//!
//! A screen names its pictures by key (`Placement::image`) and carries no
//! pixels. Whoever shows screens tells this store which keys they name now
//! ([`ImageStore::show`]); the store says what to ask the daemon
//! ([`ImageStore::ask`]) and takes the answers ([`ImageStore::answered`]).
//! The daemon keeps no account of what a client holds, so nothing here
//! needs telling to it: a picture dropped is simply asked for again when a
//! screen names it again.
//!
//! No socket, no thread and no clock of its own: the calls it wants made
//! are handed out, the answers and the time handed in. The window and the
//! phone drive the same rules, each over its own way of calling.
//!
//! What is kept is the holder's own kind of picture, `T` — a texture, a
//! bitmap — not the bytes that came: the store hands a finished download
//! over once ([`ImageStore::take_fetched`]) and is given back what the
//! holder made of it ([`ImageStore::hold`]), with what that costs to keep.
//! Every key is a daemon's, and two daemons count from the same numbers, so
//! each is told apart by where it came from, `O` — the holder's name for a
//! host.

use std::{collections::HashMap, hash::Hash, time::Instant};

use molf_proto::{Call, CallResult, ImageFormat, SessionId, pace};

pub mod place;
pub mod view;

/// How much a store asks one daemon for ahead of its answers, in bytes: as
/// much as a connection ever lets fly ([`pace::MOST`]), so the store is
/// never why a link stands idle — and no more, so a picture that stops
/// being wanted has little left to take back.
pub const AHEAD: usize = pace::MOST;

/// The most a daemon may say a picture weighs and be believed: the engine
/// keeps none larger (`max_size` in its `graphics_image.zig`), and the
/// bytes are allocated here on its word.
const MOST_BYTES: u64 = 400 * 1024 * 1024;

/// How soon a picture is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// Some row of it is in a viewport now.
    OnView,
    /// It stands on the rows kept around one: there by the time the
    /// picture scrolls to it.
    Around,
}

/// One picture some shown screen names.
#[derive(Debug, Clone, Copy)]
pub struct Wanted<O> {
    pub origin: O,
    /// A session whose screen names it: the daemon is asked through it.
    pub session: SessionId,
    pub image: u64,
    pub rank: Rank,
    /// Which telling of that session's pictures names it: a count the
    /// holder keeps of the sets the daemon has sent (`ScreenDelta::images`),
    /// never smaller than before. What "gone" is measured against.
    pub set: u64,
}

/// A picture as it came: what `ImageBegun` said of it, and all its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub width: u32,
    pub height: u32,
    pub format: ImageFormat,
    pub bytes: Vec<u8>,
}

/// Which answer a call's is: handed out with the call, handed back with
/// its result. `asking` tells one asking of a picture from another: given
/// up and named again, a picture is asked for anew, and the answers still
/// on their way to the first asking are not the second's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Begin { image: u64, asking: u64 },
    Chunk { image: u64, asking: u64, offset: u64, len: u32 },
}

/// A call the store wants made, and the tag its answer comes back under.
#[derive(Debug)]
pub struct Ask<O> {
    pub origin: O,
    pub call: Call,
    pub tag: Tag,
}

/// What there is to draw of a picture.
#[derive(Debug)]
pub enum Look<'a, T> {
    /// It is here.
    Held(&'a T),
    /// On its way since `since`: `got` of `size` bytes, the size unknown
    /// until the daemon has said.
    Coming { since: Instant, got: u64, size: Option<u64> },
    /// It came and cannot be shown ([`ImageStore::unusable`]), or the
    /// daemon has it and could not send it.
    Unusable,
    /// The daemon had none such when it was asked. It says which pictures
    /// there are right after saying so: a set that names this one again is
    /// its word that the picture is there, and it is asked for again.
    Gone,
    /// No shown screen has named it.
    Unknown,
}

enum State<T> {
    /// Named, and nothing asked yet.
    New,
    /// `ImageBegin` is out.
    Asked,
    /// Its pieces are being asked for: `bytes` is the whole picture with
    /// holes, `asked` how far the asking has got, `got` how many bytes came.
    Coming {
        width: u32,
        height: u32,
        format: ImageFormat,
        bytes: Vec<u8>,
        asked: u64,
        got: u64,
    },
    /// All of it came and is waiting to be taken.
    Whole(Fetched),
    /// Taken, all `size` bytes of it: the holder is making its picture.
    Taken {
        size: u64,
    },
    Held {
        picture: T,
        cost: usize,
    },
    Unusable,
    Gone,
}

struct Entry<T> {
    state: State<T>,
    session: SessionId,
    rank: Rank,
    /// When it was first named: how long it has been coming.
    since: Instant,
    /// The [`ImageStore::show`] that named it last.
    shown: u64,
    /// The telling of its session's pictures that named it last
    /// ([`Wanted::set`]).
    set: u64,
    /// The order it was first named in, among those of one rank — and,
    /// being its own, the name of this asking ([`Tag`]).
    asking: u64,
}

pub struct ImageStore<O, T> {
    entries: HashMap<(O, u64), Entry<T>>,
    /// Bytes asked of each daemon and not answered.
    flying: HashMap<O, usize>,
    /// Counts the calls of `show`; an entry whose `shown` is this is named
    /// now.
    shows: u64,
    /// The next [`Entry::asking`].
    askings: u64,
    /// What may be kept beyond what is named now, in the holder's costs.
    budget: usize,
    /// Pictures let go since [`ImageStore::take_dropped`].
    dropped: Vec<T>,
}

impl<O: Copy + Eq + Hash, T> ImageStore<O, T> {
    /// `budget` is what may be kept of pictures no shown screen names any
    /// more, in the costs [`ImageStore::hold`] is told.
    pub fn new(budget: usize) -> Self {
        Self { entries: HashMap::new(), flying: HashMap::new(), shows: 0, askings: 0, budget, dropped: Vec::new() }
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.keep_within_budget();
    }

    /// The pictures the shown screens name now — all of them, every time:
    /// what is not among them is no longer named. One on its way that
    /// nobody names any more is given up, and the call that says so is
    /// returned, to be made and its answer dropped: `ImageCancel` takes
    /// back the requests for pieces that have not gone, and lets the
    /// daemon off making what nobody waits for. One that is held stays,
    /// within the budget.
    pub fn show(&mut self, wanted: impl IntoIterator<Item = Wanted<O>>, now: Instant) -> Vec<(O, Call)> {
        self.shows += 1;
        for want in wanted {
            let asking = self.askings;
            let entry = self.entries.entry((want.origin, want.image)).or_insert_with(|| Entry {
                state: State::New,
                session: want.session,
                rank: want.rank,
                since: now,
                shown: 0,
                set: want.set,
                asking,
            });
            // Taken by the entry just made, which no showing has named yet.
            self.askings += u64::from(entry.shown == 0);
            // Named twice in one showing: the sooner of the two.
            entry.rank = if entry.shown == self.shows { entry.rank.min(want.rank) } else { want.rank };
            entry.shown = self.shows;
            // Asked through a session that still names it.
            entry.session = want.session;
            // "Gone" was true of the screen the daemon had when it was
            // asked, which this client may never have been shown — a
            // full-screen program that came and went between two of its
            // frames. Having said it, the daemon tells the set anew; one
            // that still names the picture is newer than the "gone", and
            // the picture is asked for as if named for the first time.
            // The same set again is the same answer.
            if matches!(entry.state, State::Gone) && want.set > entry.set {
                entry.state = State::New;
                entry.asking = self.askings;
                self.askings += 1;
            }
            entry.set = entry.set.max(want.set);
        }
        let shows = self.shows;
        let mut given_up = Vec::new();
        self.entries.retain(|key, entry| {
            if entry.shown == shows {
                return true;
            }
            match entry.state {
                // The holder still has its bytes, or its picture: kept
                // until it is held, and then by the budget.
                State::Taken { .. } | State::Held { .. } => true,
                State::Asked | State::Coming { .. } => {
                    given_up.push((key.0, Call::ImageCancel { session: entry.session, image: key.1 }));
                    false
                }
                // Nothing of it is anywhere but here. Forgotten with these
                // is that the daemon had none or that it could not be
                // shown: named again, it is another try.
                State::New | State::Whole(_) | State::Unusable | State::Gone => false,
            }
        });
        self.keep_within_budget();
        given_up
    }

    /// The next call to make, sooner-wanted pictures first; `None` when
    /// nothing may be asked until an answer comes. Called until `None`
    /// after anything that changes the answer: a `show`, an `answered`.
    ///
    /// Every named picture is begun at once — the call is small, and over
    /// a slow link the daemon uses the wait to get it ready — but pieces
    /// are asked of one picture at a time, the soonest wanted: half of
    /// each of four is nothing to look at.
    pub fn ask(&mut self) -> Option<Ask<O>> {
        let shows = self.shows;
        // Those named now that `wanted` something, soonest first.
        let soonest = |wanted: fn(&State<T>) -> bool, entries: &HashMap<(O, u64), Entry<T>>| {
            let mut found: Vec<((O, u64), Rank, u64)> = entries
                .iter()
                .filter(|(_, entry)| entry.shown == shows && wanted(&entry.state))
                .map(|(key, entry)| (*key, entry.rank, entry.asking))
                .collect();
            found.sort_unstable_by_key(|(_, rank, asking)| (*rank, *asking));
            found
        };
        if let Some(((origin, image), ..)) = soonest(|state| matches!(state, State::New), &self.entries).first() {
            let entry = self.entries.get_mut(&(*origin, *image))?;
            entry.state = State::Asked;
            let call = Call::ImageBegin { session: entry.session, image: *image };
            return Some(Ask { origin: *origin, call, tag: Tag::Begin { image: *image, asking: entry.asking } });
        }
        let unasked: fn(&State<T>) -> bool =
            |state| matches!(state, State::Coming { bytes, asked, .. } if *asked < bytes.len() as u64);
        // One picture at a time of each daemon: of every daemon only its
        // soonest, and of those the first whose link has room.
        let mut daemons: Vec<O> = Vec::new();
        for ((origin, image), ..) in soonest(unasked, &self.entries) {
            if daemons.contains(&origin) {
                continue;
            }
            daemons.push(origin);
            let entry = self.entries.get_mut(&(origin, image))?;
            let State::Coming { bytes, asked, .. } = &mut entry.state else { continue };
            let len = (bytes.len() as u64 - *asked).min(pace::PIECE as u64) as u32;
            let flying = self.flying.entry(origin).or_default();
            // One piece always may fly, or a link would never start.
            if *flying > 0 && *flying + len as usize > AHEAD {
                continue;
            }
            *flying += len as usize;
            let offset = *asked;
            *asked += u64::from(len);
            let call = Call::ImageChunk { session: entry.session, image, offset, len };
            return Some(Ask { origin, call, tag: Tag::Chunk { image, asking: entry.asking, offset, len } });
        }
        None
    }

    /// The daemon's answer to the call handed out under `tag`. An answer
    /// about a picture given up meanwhile changes nothing but the count of
    /// what flies.
    pub fn answered(&mut self, origin: O, tag: Tag, result: CallResult) {
        let (image, asking) = match tag {
            Tag::Begin { image, asking } => (image, asking),
            Tag::Chunk { image, asking, len, .. } => {
                if let Some(flying) = self.flying.get_mut(&origin) {
                    *flying = flying.saturating_sub(len as usize);
                }
                (image, asking)
            }
        };
        let Some(entry) = self.entries.get_mut(&(origin, image)).filter(|entry| entry.asking == asking) else {
            return;
        };
        match (tag, result, &mut entry.state) {
            (Tag::Begin { .. }, CallResult::ImageBegun { width, height, format, size }, State::Asked) => {
                // A daemon is our own build and is believed, within what a
                // picture can be: raw bytes are exactly its pixels, and
                // none weighs nothing or more than the engine keeps.
                let pixels = u64::from(width) * u64::from(height);
                let sane = size > 0
                    && size <= MOST_BYTES
                    && pixels > 0
                    && format.bytes_per_pixel().is_none_or(|each| pixels * each as u64 == size);
                entry.state = if sane {
                    State::Coming { width, height, format, bytes: vec![0; size as usize], asked: 0, got: 0 }
                } else {
                    State::Unusable
                };
            }
            (Tag::Chunk { offset, len, .. }, CallResult::ImageChunk { data }, State::Coming { bytes, got, .. }) => {
                let end = offset as usize + data.len();
                if data.len() != len as usize || end > bytes.len() {
                    entry.state = State::Unusable;
                    return;
                }
                bytes[offset as usize..end].copy_from_slice(&data);
                *got += data.len() as u64;
                if *got == bytes.len() as u64 {
                    let size = *got;
                    let State::Coming { width, height, format, bytes, .. } =
                        std::mem::replace(&mut entry.state, State::Taken { size })
                    else {
                        unreachable!("matched above")
                    };
                    entry.state = State::Whole(Fetched { width, height, format, bytes });
                }
            }
            // The engine has none such — for now, or for good: the set
            // the daemon sends next says which (`show`).
            (_, CallResult::ImageGone, State::Asked | State::Coming { .. }) => entry.state = State::Gone,
            // Anything else is not about the picture being there: it could
            // not be made ready, or the call could not be carried out.
            // Nothing says asking again would fare better.
            (_, _, State::Asked | State::Coming { .. }) => entry.state = State::Unusable,
            _ => {}
        }
    }

    /// The pictures that came whole since the last time this was asked,
    /// for the holder to make its own of — off whatever thread draws — and
    /// answer with [`ImageStore::hold`] or [`ImageStore::unusable`].
    pub fn take_fetched(&mut self) -> Vec<(O, u64, Fetched)> {
        let mut taken = Vec::new();
        for (key, entry) in &mut self.entries {
            let State::Whole(fetched) = &entry.state else { continue };
            let size = fetched.bytes.len() as u64;
            if let State::Whole(fetched) = std::mem::replace(&mut entry.state, State::Taken { size }) {
                taken.push((key.0, key.1, fetched));
            }
        }
        taken
    }

    /// What the holder made of a picture it took, and what it costs to
    /// keep, in the units of the budget. One forgotten meanwhile — its
    /// daemon's connection ended — is let go at once.
    pub fn hold(&mut self, origin: O, image: u64, picture: T, cost: usize) {
        match self.entries.get_mut(&(origin, image)) {
            Some(entry) if matches!(entry.state, State::Taken { .. }) => {
                entry.state = State::Held { picture, cost };
                self.keep_within_budget();
            }
            _ => self.dropped.push(picture),
        }
    }

    /// The holder could make nothing of what it took: not a picture after
    /// all, or one too large for it to draw.
    pub fn unusable(&mut self, origin: O, image: u64) {
        if let Some(entry) = self.entries.get_mut(&(origin, image))
            && matches!(entry.state, State::Taken { .. })
        {
            entry.state = State::Unusable;
        }
    }

    /// The holder is through with a picture it took and keeps nothing of
    /// it here — what it made went elsewhere, or there was nothing to
    /// make. The picture is forgotten, and named again it is asked for
    /// anew: the way a store that only fetches ends each asking. Not
    /// [`unusable`](Self::unusable), which stays while the picture is
    /// named so that a failure is not tried again.
    pub fn done(&mut self, origin: O, image: u64) {
        if self.entries.get(&(origin, image)).is_some_and(|entry| matches!(entry.state, State::Taken { .. })) {
            self.entries.remove(&(origin, image));
        }
    }

    /// The holder made another copy of a picture it holds — a more
    /// detailed one, of a picture drawn larger since it was reduced. The
    /// new copy takes the place of the old, which is let go; the picture
    /// was held all the while, so nothing of it left the screen. A picture
    /// not held any more has no place to take: the new copy is let go, and
    /// the answer is `false`.
    pub fn replace(&mut self, origin: O, image: u64, picture: T, cost: usize) -> bool {
        match self.entries.get_mut(&(origin, image)) {
            Some(entry) if matches!(entry.state, State::Held { .. }) => {
                if let State::Held { picture: old, .. } =
                    std::mem::replace(&mut entry.state, State::Held { picture, cost })
                {
                    self.dropped.push(old);
                }
                self.keep_within_budget();
                true
            }
            _ => {
                self.dropped.push(picture);
                false
            }
        }
    }

    pub fn get(&self, origin: O, image: u64) -> Look<'_, T> {
        let Some(entry) = self.entries.get(&(origin, image)) else { return Look::Unknown };
        let since = entry.since;
        match &entry.state {
            State::Held { picture, .. } => Look::Held(picture),
            State::New | State::Asked => Look::Coming { since, got: 0, size: None },
            State::Coming { bytes, got, .. } => Look::Coming { since, got: *got, size: Some(bytes.len() as u64) },
            // All of it is here; the holder's own work is the last of the wait.
            State::Whole(fetched) => {
                let size = fetched.bytes.len() as u64;
                Look::Coming { since, got: size, size: Some(size) }
            }
            State::Taken { size } => Look::Coming { since, got: *size, size: Some(*size) },
            State::Unusable => Look::Unusable,
            State::Gone => Look::Gone,
        }
    }

    /// Whether any picture named now is still on its way: the holder has
    /// something to draw again when the wait has lasted long enough to
    /// show.
    pub fn any_coming(&self) -> bool {
        self.entries.values().any(|entry| {
            entry.shown == self.shows
                && matches!(
                    entry.state,
                    State::New | State::Asked | State::Coming { .. } | State::Whole(_) | State::Taken { .. }
                )
        })
    }

    /// The pictures let go since the last time this was asked: whatever
    /// the holder keeps of them elsewhere — a texture in an atlas — goes
    /// with them.
    pub fn take_dropped(&mut self) -> Vec<T> {
        std::mem::take(&mut self.dropped)
    }

    /// Everything of `origin` is forgotten: its connection ended, and the
    /// keys of the next one — perhaps of another start of the daemon —
    /// are other pictures.
    pub fn forget(&mut self, origin: O) {
        self.flying.remove(&origin);
        let keys: Vec<(O, u64)> = self.entries.keys().filter(|key| key.0 == origin).copied().collect();
        for key in keys {
            if let Some(Entry { state: State::Held { picture, .. }, .. }) = self.entries.remove(&key) {
                self.dropped.push(picture);
            }
        }
    }

    /// The connection to `origin` broke: whatever of its pictures was on
    /// its way is on its way no more, and is asked for anew when a screen
    /// names it over the next connection. What is held stays — the same
    /// start of the daemon will name it by the same key; another start is
    /// for the holder to see, and to [`forget`](Self::forget).
    pub fn interrupted(&mut self, origin: O) {
        self.flying.remove(&origin);
        self.entries
            .retain(|key, entry| key.0 != origin || matches!(entry.state, State::Taken { .. } | State::Held { .. }));
    }

    /// Pictures no shown screen names are kept while they fit the budget
    /// together; past it the one named longest ago goes first.
    fn keep_within_budget(&mut self) {
        let shows = self.shows;
        let mut idle: Vec<((O, u64), u64, usize)> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.shown != shows)
            .filter_map(|(key, entry)| match entry.state {
                State::Held { cost, .. } => Some((*key, entry.shown, cost)),
                _ => None,
            })
            .collect();
        let mut kept: usize = idle.iter().map(|(_, _, cost)| cost).sum();
        if kept <= self.budget {
            return;
        }
        idle.sort_unstable_by_key(|(_, shown, _)| *shown);
        for (key, _, cost) in idle {
            if kept <= self.budget {
                break;
            }
            if let Some(Entry { state: State::Held { picture, .. }, .. }) = self.entries.remove(&key) {
                self.dropped.push(picture);
            }
            kept -= cost;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::CallError;

    type Store = ImageStore<u8, &'static str>;

    const SESSION: SessionId = SessionId(7);

    fn want(image: u64, rank: Rank) -> Wanted<u8> {
        Wanted { origin: 1, session: SESSION, image, rank, set: 1 }
    }

    fn begun(size: u64) -> CallResult {
        CallResult::ImageBegun { width: size as u32, height: 1, format: ImageFormat::Gray, size }
    }

    /// Makes every call the store wants made and returns them.
    fn asks(store: &mut Store) -> Vec<Ask<u8>> {
        std::iter::from_fn(|| store.ask()).collect()
    }

    /// Answers a piece with bytes that say where they came from.
    fn piece(store: &mut Store, ask: &Ask<u8>) {
        let Tag::Chunk { offset, len, .. } = ask.tag else { panic!("not a piece: {ask:?}") };
        let data = (offset..offset + u64::from(len)).map(|at| at as u8).collect();
        store.answered(ask.origin, ask.tag, CallResult::ImageChunk { data });
    }

    /// A picture of `size` bytes fetched whole and held as `picture`.
    fn fetch(store: &mut Store, image: u64, size: u64, picture: &'static str, cost: usize) {
        for ask in asks(store) {
            assert!(matches!(ask.tag, Tag::Begin { .. }), "{ask:?}");
            store.answered(1, ask.tag, begun(size));
        }
        loop {
            let pieces = asks(store);
            if pieces.is_empty() {
                break;
            }
            pieces.iter().for_each(|ask| piece(store, ask));
        }
        let fetched = store.take_fetched();
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0].1, image);
        store.hold(1, image, picture, cost);
    }

    #[test]
    fn a_named_picture_is_begun_fetched_in_pieces_and_held() {
        let mut store = Store::new(0);
        let now = Instant::now();
        assert!(store.show([want(5, Rank::OnView)], now).is_empty());
        assert!(matches!(store.get(1, 5), Look::Coming { got: 0, size: None, .. }));

        let begin = asks(&mut store);
        let [Ask { origin: 1, call: Call::ImageBegin { session: SESSION, image: 5 }, tag }] = begin.as_slice() else {
            panic!("{begin:?}")
        };
        let size = 2 * pace::PIECE as u64 + 10;
        store.answered(1, *tag, begun(size));

        let pieces = asks(&mut store);
        let lens: Vec<(u64, u32)> = pieces
            .iter()
            .map(|ask| match ask.call {
                Call::ImageChunk { session: SESSION, image: 5, offset, len } => (offset, len),
                _ => panic!("{ask:?}"),
            })
            .collect();
        let whole = pace::PIECE as u32;
        assert_eq!(lens, [(0, whole), (u64::from(whole), whole), (2 * u64::from(whole), 10)], "the last one short");
        // Answered out of order: each lands where it belongs.
        piece(&mut store, &pieces[1]);
        assert!(
            matches!(store.get(1, 5), Look::Coming { got, size: Some(all), .. } if got == u64::from(whole) && all == size)
        );
        piece(&mut store, &pieces[2]);
        assert!(store.take_fetched().is_empty(), "a hole yet");
        piece(&mut store, &pieces[0]);

        let fetched = store.take_fetched();
        let [(1, 5, picture)] = fetched.as_slice() else { panic!("{fetched:?}") };
        assert_eq!((picture.width, picture.format), (size as u32, ImageFormat::Gray));
        assert!(picture.bytes.iter().enumerate().all(|(at, byte)| *byte == at as u8), "every byte in its place");
        assert!(store.take_fetched().is_empty(), "handed over once");
        assert!(matches!(store.get(1, 5), Look::Coming { .. }), "until the holder has made its picture");
        store.hold(1, 5, "five", 100);
        assert!(matches!(store.get(1, 5), Look::Held(&"five")));
        assert!(asks(&mut store).is_empty(), "nothing more to ask");
        assert!(!store.any_coming());
    }

    /// What is on view is asked before what waits on the rows around, and
    /// its pieces before any of the other's; no more flies unanswered than
    /// a connection lets fly.
    #[test]
    fn what_is_on_view_comes_first_and_no_more_flies_than_a_link_carries() {
        let mut store = Store::new(0);
        store.show([want(1, Rank::Around), want(2, Rank::OnView), want(3, Rank::Around)], Instant::now());
        let begins = asks(&mut store);
        let order: Vec<u64> = begins
            .iter()
            .map(|ask| match ask.tag {
                Tag::Begin { image, .. } => image,
                _ => panic!("{ask:?}"),
            })
            .collect();
        assert_eq!(order, [2, 1, 3], "on view, then the rest in the order named");

        let big = 3 * AHEAD as u64;
        for ask in &begins {
            store.answered(1, ask.tag, begun(big));
        }
        let first = asks(&mut store);
        assert_eq!(first.len(), AHEAD / pace::PIECE);
        assert!(first.iter().all(|ask| matches!(ask.tag, Tag::Chunk { image: 2, .. })), "only the one on view");
        // One answer makes room for one more.
        piece(&mut store, &first[0]);
        assert_eq!(asks(&mut store).len(), 1);

        // The viewport moved: what was around is on view now, and the next
        // piece asked is its.
        store.show([want(1, Rank::OnView), want(2, Rank::Around), want(3, Rank::Around)], Instant::now());
        piece(&mut store, &first[1]);
        let next = asks(&mut store);
        assert!(matches!(next.as_slice(), [Ask { tag: Tag::Chunk { image: 1, offset: 0, .. }, .. }]), "{next:?}");
    }

    /// A picture the daemon said is gone is not asked for again by the
    /// same telling of the screen; a newer telling that still names it is
    /// the daemon's word that it is there — a full-screen program came and
    /// went between two frames — and it is asked for anew. Named no more,
    /// it is forgotten.
    #[test]
    fn a_picture_that_is_gone_is_asked_for_again_when_a_newer_set_names_it() {
        let mut store = Store::new(0);
        let now = Instant::now();
        store.show([want(4, Rank::OnView)], now);
        let begin = asks(&mut store);
        store.answered(1, begin[0].tag, begun(40_000));
        let pieces = asks(&mut store);
        piece(&mut store, &pieces[0]);
        store.answered(1, pieces[1].tag, CallResult::ImageGone);
        assert!(matches!(store.get(1, 4), Look::Gone));
        piece(&mut store, &pieces[2]);
        assert!(store.take_fetched().is_empty(), "a late piece does not make it whole");
        store.show([want(4, Rank::OnView)], now);
        assert!(asks(&mut store).is_empty(), "the same telling: the same answer");

        // The daemon tells the set anew, and it names the picture.
        store.show([Wanted { set: 2, ..want(4, Rank::OnView) }], now);
        let again = asks(&mut store);
        assert!(matches!(again.as_slice(), [Ask { call: Call::ImageBegin { image: 4, .. }, .. }]), "{again:?}");
        store.answered(1, again[0].tag, begun(8));
        for ask in asks(&mut store) {
            piece(&mut store, &ask);
        }
        assert_eq!(store.take_fetched().len(), 1, "whole, from the beginning");

        // Gone and named no more: forgotten.
        store.show([Wanted { set: 3, ..want(5, Rank::OnView) }], now);
        let begin = asks(&mut store);
        store.answered(1, begin[0].tag, CallResult::ImageGone);
        store.show([], now);
        assert!(matches!(store.get(1, 5), Look::Unknown));
    }

    /// A call that failed says nothing of the picture being gone: it is
    /// there and could not be had, and is not asked for again — nor
    /// mistaken for one to wait for.
    #[test]
    fn a_picture_that_could_not_be_sent_is_unusable_not_gone() {
        let mut store = Store::new(0);
        let now = Instant::now();
        store.show([want(4, Rank::OnView), want(5, Rank::OnView)], now);
        let begins = asks(&mut store);
        store.answered(1, begins[0].tag, begun(40_000));
        store.answered(1, begins[1].tag, CallResult::Error(CallError::failed("no thread to encode it on")));
        assert!(matches!(store.get(1, 5), Look::Unusable));
        let pieces = asks(&mut store);
        store.answered(1, pieces[0].tag, CallResult::Error(CallError::failed("no such bytes in the picture")));
        assert!(matches!(store.get(1, 4), Look::Unusable));
        store.show([Wanted { set: 2, ..want(4, Rank::OnView) }, Wanted { set: 2, ..want(5, Rank::OnView) }], now);
        assert!(asks(&mut store).is_empty(), "a newer set is no news about a failure");
    }

    /// A picture no screen names any more while it is on its way is given
    /// up: its unsent requests are named for dropping, late answers to the
    /// sent ones change nothing, and what flew is free for the next.
    #[test]
    fn a_picture_nobody_names_any_more_is_given_up_mid_flight() {
        let mut store = Store::new(0);
        let now = Instant::now();
        store.show([want(1, Rank::OnView)], now);
        let begin = asks(&mut store);
        store.answered(1, begin[0].tag, begun(3 * AHEAD as u64));
        let flying = asks(&mut store);
        assert_eq!(flying.len(), AHEAD / pace::PIECE);

        let cancels = store.show([want(2, Rank::OnView)], now);
        assert!(
            matches!(cancels.as_slice(), [(1, Call::ImageCancel { session: SESSION, image: 1 })]),
            "the daemon is told: {cancels:?}"
        );
        assert!(matches!(store.get(1, 1), Look::Unknown));
        let begin = asks(&mut store);
        store.answered(1, begin[0].tag, begun(pace::PIECE as u64));
        assert!(asks(&mut store).is_empty(), "the link is still full of the old one's pieces");
        // The connection answers the dropped ones itself, and the daemon
        // the ones that went.
        store.answered(1, flying[0].tag, CallResult::Error(CallError::failed("not sent")));
        let next = asks(&mut store);
        assert!(matches!(next.as_slice(), [Ask { tag: Tag::Chunk { image: 2, .. }, .. }]), "{next:?}");
        piece(&mut store, &flying[1]);
        assert!(matches!(store.get(1, 1), Look::Unknown), "a late piece brings nothing back");

        // Named again while answers to the first asking are still on their
        // way: it is asked anew, and those answers — a refusal of a
        // request never sent, a piece that did go — are not this asking's.
        store.show([want(1, Rank::OnView)], now);
        let again = asks(&mut store);
        assert!(matches!(again.as_slice(), [Ask { call: Call::ImageBegin { image: 1, .. }, .. }]), "{again:?}");
        store.answered(1, again[0].tag, begun(2 * pace::PIECE as u64));
        store.answered(1, flying[2].tag, CallResult::Error(CallError::failed("not sent")));
        piece(&mut store, &flying[3]);
        assert!(matches!(store.get(1, 1), Look::Coming { got: 0, .. }), "{:?}", store.get(1, 1));
    }

    /// Everything a shown screen names is kept, whatever it costs; what is
    /// named no more is kept within the budget, the one named longest ago
    /// going first — and what goes is handed back, to be let go of
    /// elsewhere too.
    #[test]
    fn what_is_named_is_kept_and_the_rest_within_the_budget() {
        let mut store = Store::new(250);
        let now = Instant::now();
        for (image, picture) in [(1, "one"), (2, "two"), (3, "three")] {
            store.show((1..=image).map(|image| want(image, Rank::OnView)), now);
            fetch(&mut store, image, 8, picture, 200);
        }
        assert!(store.take_dropped().is_empty(), "six hundred named: all kept");

        // One is named no more, and fits the budget alone.
        store.show([want(2, Rank::OnView), want(3, Rank::OnView)], now);
        assert!(store.take_dropped().is_empty());
        // Nor is two now, and both do not fit: the one named longer ago goes.
        store.show([want(3, Rank::OnView)], now);
        assert_eq!(store.take_dropped(), ["one"]);
        assert!(matches!(store.get(1, 2), Look::Held(&"two")), "and two is there when scrolled back to");
        store.show([want(2, Rank::OnView), want(3, Rank::OnView)], now);
        assert!(asks(&mut store).is_empty(), "nothing to ask the daemon for");

        store.set_budget(0);
        store.show([], now);
        let mut dropped = store.take_dropped();
        dropped.sort_unstable();
        assert_eq!(dropped, ["three", "two"]);
    }

    /// A holder that kept a reduced copy and made a better one puts it
    /// in the old one's place: the old is handed back, the picture is held
    /// throughout. Of a picture not held, the new copy is handed back.
    #[test]
    fn a_better_copy_takes_the_place_of_the_one_held() {
        let mut store = Store::new(1000);
        let now = Instant::now();
        store.show([want(1, Rank::OnView)], now);
        assert!(!store.replace(1, 1, "early", 10), "not held yet");
        assert_eq!(store.take_dropped(), ["early"]);
        fetch(&mut store, 1, 8, "small", 10);

        assert!(store.replace(1, 1, "large", 40));
        assert_eq!(store.take_dropped(), ["small"]);
        assert!(matches!(store.get(1, 1), Look::Held(&"large")), "{:?}", store.get(1, 1));
        assert!(asks(&mut store).is_empty(), "nothing is asked of the daemon for it");
        // What it costs now is what the budget counts.
        store.set_budget(20);
        store.show([], now);
        assert_eq!(store.take_dropped(), ["large"]);
        assert!(!store.replace(1, 2, "other", 10), "one nobody named");
        assert_eq!(store.take_dropped(), ["other"]);
    }

    /// A holder that keeps nothing here says each asking is over, and the
    /// picture is asked for anew when it is named next — which holding it
    /// at no cost never did: within any budget, it stayed held, and a held
    /// picture is not asked for. One that failed stays failed while named.
    #[test]
    fn an_asking_done_with_is_asked_anew_when_named_again() {
        let mut store = Store::new(0);
        let now = Instant::now();
        let take = |store: &mut Store| {
            for ask in asks(store) {
                store.answered(1, ask.tag, begun(8));
            }
            asks(store).iter().for_each(|ask| piece(store, ask));
            store.take_fetched().len()
        };
        store.show([want(1, Rank::OnView)], now);
        store.done(1, 1);
        assert!(matches!(store.get(1, 1), Look::Coming { .. }), "not taken yet: nothing is over");
        assert_eq!(take(&mut store), 1);
        store.done(1, 1);
        assert!(matches!(store.get(1, 1), Look::Unknown), "{:?}", store.get(1, 1));
        assert!(store.take_dropped().is_empty());

        store.show([want(1, Rank::OnView)], now);
        assert_eq!(take(&mut store), 1, "asked for and fetched a second time");
        store.unusable(1, 1);
        store.show([want(1, Rank::OnView)], now);
        assert!(asks(&mut store).is_empty(), "not tried again while it is named");
    }

    /// Keys are a daemon's own: the same number from two daemons is two
    /// pictures, and a daemon whose connection ended takes its pictures
    /// with it — the held ones handed back, one being made into a picture
    /// let go when it arrives.
    #[test]
    fn a_daemon_that_went_takes_its_pictures_with_it() {
        let mut store = Store::new(1000);
        let now = Instant::now();
        let other = Wanted { origin: 2, ..want(9, Rank::OnView) };
        store.show([want(9, Rank::OnView), other], now);
        let begins = asks(&mut store);
        assert_eq!(begins.len(), 2, "one each");
        for ask in &begins {
            store.answered(ask.origin, ask.tag, begun(4));
        }
        for ask in asks(&mut store) {
            piece(&mut store, &ask);
        }
        let fetched = store.take_fetched();
        assert_eq!(fetched.len(), 2);
        store.hold(1, 9, "here", 10);

        store.forget(1);
        assert_eq!(store.take_dropped(), ["here"]);
        assert!(matches!(store.get(1, 9), Look::Unknown));
        assert!(matches!(store.get(2, 9), Look::Coming { .. }), "the other daemon's is its own");
        store.forget(2);
        store.hold(2, 9, "late", 10);
        assert_eq!(store.take_dropped(), ["late"]);
    }

    /// A connection that broke takes what was on its way and leaves what
    /// was held: over the next one the same screen is shown from what is
    /// here, and only the rest is asked for again — not left as "gone" by
    /// the answers a closing connection gives.
    #[test]
    fn a_broken_connection_keeps_what_is_held_and_asks_the_rest_again() {
        let mut store = Store::new(0);
        let now = Instant::now();
        store.show([want(1, Rank::OnView)], now);
        fetch(&mut store, 1, 8, "one", 10);
        store.show([want(1, Rank::OnView), want(2, Rank::OnView)], now);
        let begin = asks(&mut store);
        store.answered(1, begin[0].tag, begun(3 * AHEAD as u64));
        let flying = asks(&mut store);

        store.interrupted(1);
        // What the closing connection says of the calls it could not carry.
        store.answered(1, flying[0].tag, CallResult::Error(CallError::failed("connection closed")));
        assert!(matches!(store.get(1, 1), Look::Held(&"one")));
        assert!(matches!(store.get(1, 2), Look::Unknown));

        store.show([want(1, Rank::OnView), want(2, Rank::OnView)], now);
        let again = asks(&mut store);
        assert!(matches!(again.as_slice(), [Ask { call: Call::ImageBegin { image: 2, .. }, .. }]), "{again:?}");
        store.answered(1, again[0].tag, begun(8));
        assert_eq!(asks(&mut store).len(), 1, "nothing of the old connection still counts as flying");
    }

    /// What a daemon says of a picture is believed within what a picture
    /// can be, and what the holder cannot draw is said so once.
    #[test]
    fn a_picture_that_cannot_be_one_is_unusable() {
        let mut store = Store::new(0);
        let now = Instant::now();
        store.show([want(1, Rank::OnView), want(2, Rank::OnView), want(3, Rank::OnView)], now);
        let begins = asks(&mut store);
        // Raw bytes that are not its pixels.
        let lying = CallResult::ImageBegun { width: 4, height: 4, format: ImageFormat::Rgba, size: 63 };
        store.answered(1, begins[0].tag, lying);
        store.answered(
            1,
            begins[1].tag,
            CallResult::ImageBegun { width: 4, height: 4, format: ImageFormat::Png, size: 0 },
        );
        assert!(matches!(store.get(1, 1), Look::Unusable));
        assert!(matches!(store.get(1, 2), Look::Unusable));

        // A PNG of any length, which the holder then fails to read.
        store.answered(
            1,
            begins[2].tag,
            CallResult::ImageBegun { width: 4, height: 4, format: ImageFormat::Png, size: 5 },
        );
        for ask in asks(&mut store) {
            piece(&mut store, &ask);
        }
        assert_eq!(store.take_fetched().len(), 1);
        store.unusable(1, 3);
        assert!(matches!(store.get(1, 3), Look::Unusable));
        assert!(asks(&mut store).is_empty(), "not asked for again while it is named");
    }
}
