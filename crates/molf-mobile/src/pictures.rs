//! The pictures of the terminals the phone shows (MB15, T16, D363, D364).
//!
//! What to ask the daemons for, in which order, how much at a time and
//! what to keep is `molf_client::images::ImageStore`'s, the same rules the
//! window drives. What is the phone's own is here:
//!
//! - The pixels are Android's to keep. A picture that came whole is handed
//!   to the interface as the PNG it travelled as, with how far to reduce it
//!   while decoding; the interface answers what its bitmap weighs, or that
//!   it made none. From then on the picture is a number between the two
//!   sides ([`Kept::picture`]) — one per copy made, so that a word about a
//!   copy let go can never be taken for the copy made after it.
//! - A copy is as detailed as the phone draws it, and no more: a
//!   screenshot of a desk's display is four times the pixels of the phone's
//!   whole screen, and thirty megabytes a picture is what Android kills an
//!   app over. Drawn larger later, the picture is asked for again, and the
//!   copy held stands in until the better one is there ([`Pictures::stale`]).
//!
//! [`Pictures`] is the rules: no lock, no socket, no clock — the time is
//! handed in, and what is to be done comes back as [`Do`]. [`Carrier`]
//! carries that out: the calls down each host's connection, the rest to the
//! interface.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use molf_client::images::{
    Fetched, ImageStore, Look, Rank, Tag, Wanted,
    place::{self, SHOWN_AFTER},
};
use molf_proto::{Call, CallResult, ImageFormat, Placement, SessionId};
use molf_tls::Fingerprint;
use parking_lot::Mutex;

use crate::{
    api::Listener,
    types::{PictureSnapshot, PictureWhat},
};

/// Whether the phone shows pictures until the person says otherwise: as a
/// window does (`terminal.show_images`).
pub(crate) const SHOWN: bool = true;

/// What may be kept of pictures no shown screen names any more, in bytes
/// of bitmap: half of a window's (`terminal.images_cache_mb`). Enough for
/// the pictures of a session scrolled away from and back to; a phone has a
/// quarter of a desk's memory, and Android ends the app that takes most.
const BUDGET: usize = 64 * 1024 * 1024;

/// The most pixels one copy has: sixty-four megabytes at four bytes each.
/// Android draws no bitmap over a hundred (`RecordingCanvas`), and a copy
/// is reduced until it is under this, whatever the drawing would like.
const MOST_PIXELS: u64 = 16 * 1024 * 1024;

/// The parts a picture's way is told in: a frame's bar moves by a
/// thirty-second, not by every piece that came.
const STEPS: f32 = 32.0;

/// The interface's copy of a picture: its number there, the picture's own
/// size as the daemon said it, and by how much each side was reduced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) picture: u64,
    width: u32,
    height: u32,
    reduction: u32,
}

/// A picture a host's screen names now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Named {
    pub(crate) session: SessionId,
    pub(crate) image: u64,
    pub(crate) rank: Rank,
    /// Which telling of the session's pictures names it (`Wanted::set`).
    pub(crate) set: u64,
    /// How many of its pixels one of the phone's covers where it is drawn
    /// most closely (`place::detail`).
    pub(crate) detail: f32,
}

/// What the rules want done.
#[derive(Debug)]
pub(crate) enum Do {
    /// A call to `host`; its answer comes back under `tag`, or is nobody's.
    Call { host: Fingerprint, call: Call, tag: Option<Tag> },
    /// The interface makes its copy of `picture` from `png`, each side
    /// reduced by `reduction`.
    Decode { picture: u64, png: Vec<u8>, reduction: u32 },
    /// The interface lets its copy go.
    Dropped { picture: u64 },
    /// The session's screen draws other pictures than it did.
    Redraw { host: Fingerprint, session: SessionId },
}

/// What a frame shows of one picture, as coarsely as a person would tell
/// two frames apart.
#[derive(Debug, PartialEq)]
enum Seen {
    Nothing,
    /// On its way for long enough to say so, and the part of it that came.
    Frame(Option<f32>),
    /// It cannot be shown.
    Empty,
    Picture(Kept),
}

pub(crate) struct Pictures {
    store: ImageStore<Fingerprint, Kept>,
    /// The start of its daemon each host's pictures are of
    /// (`ServerHello::run`): a key means the same picture only within one.
    runs: HashMap<Fingerprint, String>,
    /// What each host's screens name now, as its thread last said.
    named: HashMap<Fingerprint, Vec<Named>>,
    /// The person's switch: off, nothing is asked for, kept or drawn.
    shown: bool,
    /// Copies the interface is making, by their numbers.
    decoding: HashMap<u64, (Fingerprint, u64, Kept)>,
    /// Copies less detailed than is drawn now, kept for the eye until the
    /// picture has come again.
    stale: HashMap<(Fingerprint, u64), Kept>,
    /// The next copy's number.
    copies: u64,
}

/// By how much each side of a picture is reduced as it is decoded: the
/// largest power of two — what Android's decoder reduces by — that leaves
/// at least a pixel of the picture to every pixel drawn, and then as much
/// more as brings the copy under [`MOST_PIXELS`].
fn reduction(width: u32, height: u32, detail: f32) -> u32 {
    let mut by: u32 = 1;
    while by < 1 << 15 && (by * 2) as f32 <= detail {
        by *= 2;
    }
    while by < 1 << 15 && u64::from(width.div_ceil(by)) * u64::from(height.div_ceil(by)) > MOST_PIXELS {
        by *= 2;
    }
    by
}

/// The size a PNG says it is, in its first chunk.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    // The chunk's length, its name, and the two sizes it begins with.
    let chunk = bytes.strip_prefix(&SIGNATURE)?;
    if chunk.get(4..8)? != b"IHDR" {
        return None;
    }
    let side = |at: usize| Some(u32::from_be_bytes(chunk.get(at..at + 4)?.try_into().ok()?));
    Some((side(8)?, side(12)?))
}

impl Pictures {
    pub(crate) fn new(shown: bool) -> Self {
        Self {
            store: ImageStore::new(BUDGET),
            runs: HashMap::new(),
            named: HashMap::new(),
            shown,
            decoding: HashMap::new(),
            stale: HashMap::new(),
            copies: 0,
        }
    }

    /// The person's switch moved.
    pub(crate) fn set_shown(&mut self, shown: bool, now: Instant) -> Vec<Do> {
        if self.shown == shown {
            return Vec::new();
        }
        self.shown = shown;
        let mut done = self.tell(now);
        // Every screen that names a picture draws it now, or no more.
        for (host, named) in &self.named {
            for named in named {
                redraw(&mut done, *host, named.session);
            }
        }
        done
    }

    /// What `host`'s screens name now — all of it, every time.
    pub(crate) fn named(&mut self, host: Fingerprint, named: Vec<Named>, now: Instant) -> Vec<Do> {
        if named.is_empty() {
            self.named.remove(&host);
        } else {
            self.named.insert(host, named);
        }
        self.tell(now)
    }

    /// `host` is connected, to the start of its daemon that calls itself
    /// `run`: another start than the pictures held are of means other
    /// pictures under the same keys.
    pub(crate) fn connected(&mut self, host: Fingerprint, run: &str, now: Instant) -> Vec<Do> {
        if self.runs.get(&host).is_some_and(|held| held != run) {
            self.forget_pictures(host);
        }
        self.runs.insert(host, run.to_string());
        self.tell(now)
    }

    /// The connection to `host` is gone: what was on its way is asked for
    /// again over the next one, and its screens name nothing until then;
    /// what is held is drawn meanwhile.
    pub(crate) fn interrupted(&mut self, host: Fingerprint, now: Instant) -> Vec<Do> {
        self.store.interrupted(host);
        self.named.remove(&host);
        self.tell(now)
    }

    /// `host` is out of the phone, and its pictures with it.
    pub(crate) fn forget(&mut self, host: Fingerprint, now: Instant) -> Vec<Do> {
        self.runs.remove(&host);
        self.named.remove(&host);
        self.forget_pictures(host);
        self.tell(now)
    }

    fn forget_pictures(&mut self, host: Fingerprint) {
        self.store.forget(host);
        // A copy being made of one of them is nobody's when it is done
        // (`decoded`): the same key may be another picture by then.
        self.decoding.retain(|_, (of, ..)| *of != host);
    }

    /// The daemon's answer to the call handed out under `tag`.
    pub(crate) fn answered(&mut self, host: Fingerprint, tag: Tag, result: CallResult, now: Instant) -> Vec<Do> {
        let (Tag::Begin { image, .. } | Tag::Chunk { image, .. }) = tag;
        let before = self.seen(host, image, now);
        self.store.answered(host, tag, result);
        let mut done = Vec::new();
        self.go_on(&mut done);
        // Most pieces move nothing a person sees: the first 150 ms draw
        // nothing at all, and the bar moves by a step.
        if step(&before) != step(&self.seen(host, image, now)) {
            self.redraw_named(&mut done, host, image);
        }
        done
    }

    /// The interface made its copy `picture`, which weighs `bytes`.
    pub(crate) fn decoded(&mut self, picture: u64, bytes: u64) -> Vec<Do> {
        let Some((host, image, kept)) = self.decoding.remove(&picture) else {
            // Of a host forgotten meanwhile, or of nothing this core asked
            // for: not kept on either side.
            return vec![Do::Dropped { picture }];
        };
        // One the store forgot meanwhile comes back among its dropped.
        self.store.hold(host, image, kept, usize::try_from(bytes).unwrap_or(usize::MAX));
        let mut done = Vec::new();
        self.go_on(&mut done);
        self.redraw_named(&mut done, host, image);
        done
    }

    /// The interface could make nothing of `picture`.
    pub(crate) fn undecodable(&mut self, picture: u64) -> Vec<Do> {
        let Some((host, image, _)) = self.decoding.remove(&picture) else { return Vec::new() };
        self.store.unusable(host, image);
        let mut done = Vec::new();
        self.go_on(&mut done);
        self.redraw_named(&mut done, host, image);
        done
    }

    /// When the first picture of `host` still on its way is due its frame,
    /// if any is: nothing else would draw its screen again while the
    /// daemon is silent.
    pub(crate) fn due(&self, host: Fingerprint, now: Instant) -> Option<Instant> {
        if !self.shown {
            return None;
        }
        let waiting = |named: &Named| match self.store.get(host, named.image) {
            Look::Coming { since, .. } if !self.stale.contains_key(&(host, named.image)) => Some(since + SHOWN_AFTER),
            _ => None,
        };
        self.named.get(&host)?.iter().filter_map(waiting).filter(|due| *due > now).min()
    }

    /// The wait [`due`](Self::due) told of is over: the screens of `host`
    /// with a frame to show draw it.
    pub(crate) fn frames_due(&self, host: Fingerprint, now: Instant) -> Vec<Do> {
        let mut done = Vec::new();
        for named in self.named.get(&host).into_iter().flatten() {
            if matches!(self.seen(host, named.image, now), Seen::Frame(_)) {
                redraw(&mut done, host, named.session);
            }
        }
        done
    }

    /// What a frame draws of `placements`, the pictures of a screen of
    /// `host`: in the phone's pixels, from the top of absolute row `top`,
    /// on a grid of cells `cell` wide and high.
    pub(crate) fn drawn(
        &self,
        host: Fingerprint,
        placements: &[Placement],
        top: u64,
        cell: (f32, f32),
        now: Instant,
    ) -> Vec<PictureSnapshot> {
        let drawn = |placement: &Placement| {
            let at = place::place(placement, top, cell);
            let what = match self.seen(host, placement.image, now) {
                Seen::Picture(kept) => PictureWhat::Here {
                    picture: kept.picture,
                    shown: at.shown.into(),
                    // Where all of it would lie: the same whatever was kept
                    // of its pixels, so the interface needs neither the
                    // picture's size nor its reduction.
                    whole: place::whole(at.shown, placement.source, (kept.width, kept.height), 0)?.into(),
                },
                Seen::Frame(part) => PictureWhat::Coming { part },
                Seen::Empty => PictureWhat::Unusable,
                Seen::Nothing => return None,
            };
            Some(PictureSnapshot { layer: place::layer(placement.z).into(), cells: at.cells.into(), what })
        };
        placements.iter().filter_map(drawn).collect()
    }

    fn seen(&self, host: Fingerprint, image: u64, now: Instant) -> Seen {
        if !self.shown {
            return Seen::Nothing;
        }
        match self.store.get(host, image) {
            Look::Held(kept) => Seen::Picture(*kept),
            Look::Coming { since, got, size } => match self.stale.get(&(host, image)) {
                Some(kept) => Seen::Picture(*kept),
                None if now < since + SHOWN_AFTER => Seen::Nothing,
                None => Seen::Frame(size.filter(|size| *size > 0).map(|size| got as f32 / size as f32)),
            },
            Look::Unusable => Seen::Empty,
            // Gone: the next screen will not name it. Unknown: its host's
            // thread has not said it yet, and will.
            Look::Gone | Look::Unknown => Seen::Nothing,
        }
    }

    /// The closest `host`'s screens draw `image` now.
    fn detail(&self, host: Fingerprint, image: u64) -> f32 {
        let named = self.named.get(&host).into_iter().flatten().filter(|named| named.image == image);
        named.map(|named| named.detail).min_by(f32::total_cmp).unwrap_or(1.0)
    }

    /// Everything every host's screens name is told to the store anew — it
    /// is what the store's "named no more" means — and a copy too coarse
    /// for how its picture is drawn now is given up for a better one.
    fn tell(&mut self, now: Instant) -> Vec<Do> {
        let mut wanted: Vec<Wanted<Fingerprint>> = Vec::new();
        for (host, named) in self.named.iter().filter(|_| self.shown) {
            wanted.extend(named.iter().map(|named| Wanted {
                origin: *host,
                session: named.session,
                image: named.image,
                rank: named.rank,
                set: named.set,
            }));
        }
        let coarse: Vec<(Fingerprint, u64, Kept)> = wanted
            .iter()
            .filter_map(|wanted| match self.store.get(wanted.origin, wanted.image) {
                Look::Held(kept) => Some((wanted.origin, wanted.image, *kept)),
                _ => None,
            })
            .filter(|(host, image, kept)| {
                reduction(kept.width, kept.height, self.detail(*host, *image)) < kept.reduction
            })
            .collect();
        let mut done: Vec<Do> =
            self.store.show(wanted, now).into_iter().map(|(host, call)| Do::Call { host, call, tag: None }).collect();
        for (host, image, kept) in coarse {
            self.stale.insert((host, image), kept);
            self.store.renew(host, image);
        }
        self.go_on(&mut done);
        done
    }

    /// The calls the store wants made, the pictures that came whole handed
    /// on to be decoded, and the copies nobody needs let go. After
    /// anything the store was told.
    fn go_on(&mut self, done: &mut Vec<Do>) {
        while let Some(ask) = self.store.ask() {
            done.push(Do::Call { host: ask.origin, call: ask.call, tag: Some(ask.tag) });
        }
        for (host, image, fetched) in self.store.take_fetched() {
            match self.copy_of(host, image, &fetched) {
                Ok(kept) => {
                    self.decoding.insert(kept.picture, (host, image, kept));
                    done.push(Do::Decode { picture: kept.picture, png: fetched.bytes, reduction: kept.reduction });
                }
                Err(why) => {
                    tracing::warn!(host = %host.short(), image, "a picture cannot be shown: {why}");
                    self.store.unusable(host, image);
                    self.redraw_named(done, host, image);
                }
            }
        }
        // A coarse copy stands in only while its picture is on its way
        // again: there, gone, unusable or named no more, it has no place.
        let over: Vec<(Fingerprint, u64)> = self
            .stale
            .keys()
            .filter(|(host, image)| !matches!(self.store.get(*host, *image), Look::Coming { .. }))
            .copied()
            .collect();
        let mut dropped = self.store.take_dropped();
        dropped.extend(over.iter().filter_map(|key| self.stale.remove(key)));
        // The store lets a copy go the moment it is renewed; the interface
        // hears of it when the copy stops standing in.
        dropped.retain(|kept| !self.stale.values().any(|stale| stale.picture == kept.picture));
        done.extend(dropped.into_iter().map(|kept| Do::Dropped { picture: kept.picture }));
    }

    /// The copy to make of a picture that came: numbered, and reduced to
    /// what is drawn of it.
    fn copy_of(&mut self, host: Fingerprint, image: u64, fetched: &Fetched) -> Result<Kept, &'static str> {
        // A daemon sends PNG to every client that is not on its own
        // machine (`molf-server`, `Connection::afar`), which a phone never
        // is; the engine's raw pixels would want a decoder of ours here.
        if fetched.format != ImageFormat::Png {
            return Err("not a PNG");
        }
        // Android allocates by the file's own word on its size, and the
        // reduction is counted from the daemon's: they have to agree.
        if png_size(&fetched.bytes) != Some((fetched.width, fetched.height)) {
            return Err("a PNG of another size than was said");
        }
        self.copies += 1;
        Ok(Kept {
            picture: self.copies,
            width: fetched.width,
            height: fetched.height,
            reduction: reduction(fetched.width, fetched.height, self.detail(host, image)),
        })
    }

    fn redraw_named(&self, done: &mut Vec<Do>, host: Fingerprint, image: u64) {
        for named in self.named.get(&host).into_iter().flatten().filter(|named| named.image == image) {
            redraw(done, host, named.session);
        }
    }
}

/// A screen is drawn again once, however many of its pictures moved.
fn redraw(done: &mut Vec<Do>, host: Fingerprint, session: SessionId) {
    let told = |done: &Do| matches!(done, Do::Redraw { host: of, session: one } if (*of, *one) == (host, session));
    if !done.iter().any(told) {
        done.push(Do::Redraw { host, session });
    }
}

/// [`Seen`] as far as it is news: the bar's part in [`STEPS`].
fn step(seen: &Seen) -> (u8, u64) {
    match seen {
        Seen::Nothing => (0, 0),
        Seen::Frame(None) => (1, 0),
        Seen::Frame(Some(part)) => (2, (part.clamp(0.0, 1.0) * STEPS) as u64),
        Seen::Empty => (3, 0),
        Seen::Picture(kept) => (4, kept.picture),
    }
}

/// How a call reaches a host's daemon: made by the host's thread for the
/// connection it has, and answered to that thread.
pub(crate) type Caller = Box<dyn Fn(Call, Option<Tag>) + Send>;

/// The rules under their lock, and what carries out their word.
///
/// The lock is a leaf: nothing else of the core is taken under it, and it
/// may be taken under a host's model (`HostLink::screen`). Calls are made
/// under it — in the order the store decided them, so that a picture given
/// up and named again is cancelled before it is begun anew — which is safe
/// because a caller only queues: the answer goes to the host's thread as a
/// message. The interface is told after the lock is let go.
pub(crate) struct Carrier {
    held: Mutex<(Pictures, HashMap<Fingerprint, Caller>)>,
    listener: std::sync::Arc<dyn Listener>,
}

impl Carrier {
    pub(crate) fn new(shown: bool, listener: std::sync::Arc<dyn Listener>) -> Self {
        Self { held: Mutex::new((Pictures::new(shown), HashMap::new())), listener }
    }

    /// Something happened: the rules are told, with the time, and what
    /// they answer is done.
    pub(crate) fn act(&self, happened: impl FnOnce(&mut Pictures, Instant) -> Vec<Do>) {
        let told: Vec<Do> = {
            let mut held = self.held.lock();
            let (pictures, callers) = &mut *held;
            let mut told = Vec::new();
            for done in happened(pictures, Instant::now()) {
                match done {
                    Do::Call { host, call, tag } => {
                        // No connection: the host's thread says so next
                        // (`interrupted`), and the call is asked anew then.
                        if let Some(caller) = callers.get(&host) {
                            caller(call, tag);
                        }
                    }
                    other => told.push(other),
                }
            }
            told
        };
        for done in told {
            match done {
                Do::Decode { picture, png, reduction } => self.listener.picture_arrived(picture, png, reduction),
                Do::Dropped { picture } => self.listener.picture_dropped(picture),
                Do::Redraw { host, session } => self.listener.screen_changed(host.to_string(), session.0),
                Do::Call { .. } => {}
            }
        }
    }

    pub(crate) fn read<T>(&self, read: impl FnOnce(&Pictures, Instant) -> T) -> T {
        read(&self.held.lock().0, Instant::now())
    }

    /// `host` has a connection, to the start `run` of its daemon, and
    /// `caller` makes calls over it.
    pub(crate) fn connected(&self, host: Fingerprint, run: &str, caller: Caller) {
        self.held.lock().1.insert(host, caller);
        self.act(|pictures, now| pictures.connected(host, run, now));
    }

    /// The connection of `host` is gone.
    pub(crate) fn interrupted(&self, host: Fingerprint) {
        self.held.lock().1.remove(&host);
        self.act(|pictures, now| pictures.interrupted(host, now));
    }

    /// How long until a screen of `host` is due a frame nothing else would
    /// draw.
    pub(crate) fn due_in(&self, host: Fingerprint) -> Option<Duration> {
        self.read(|pictures, now| pictures.due(host, now).map(|due| due.saturating_duration_since(now)))
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::CellPixels;

    use super::*;
    use crate::types::{PictureLayer, PictureRect};

    const HOST: Fingerprint = Fingerprint([7; 32]);
    const SESSION: SessionId = SessionId(3);

    fn named(image: u64, detail: f32) -> Named {
        Named { session: SESSION, image, rank: Rank::OnView, set: 1, detail }
    }

    /// What was to be done, in words: a call by its kind and picture, a
    /// copy by its number.
    fn words(done: &[Do]) -> Vec<String> {
        let word = |done: &Do| match done {
            Do::Call { call: Call::ImageBegin { image, .. }, tag: Some(_), .. } => format!("begin {image}"),
            Do::Call { call: Call::ImageChunk { image, .. }, tag: Some(_), .. } => format!("piece of {image}"),
            Do::Call { call: Call::ImageCancel { image, .. }, tag: None, .. } => format!("cancel {image}"),
            Do::Call { call, .. } => panic!("not a call about a picture: {call:?}"),
            Do::Decode { picture, reduction, .. } => format!("decode {picture} by {reduction}"),
            Do::Dropped { picture } => format!("dropped {picture}"),
            Do::Redraw { .. } => "redraw".to_string(),
        };
        done.iter().map(word).collect()
    }

    /// The least a PNG is for these rules: its signature and the start of
    /// its first chunk, which says the size.
    fn png(width: u32, height: u32, more: usize) -> Vec<u8> {
        let mut bytes = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend(std::iter::repeat_n(0, more));
        bytes
    }

    /// Answers every call asked in `done` as a daemon that has `file` for
    /// the picture, `width` by `height`, would — and the calls those
    /// answers bring, until none is left. What else was to be done comes
    /// back.
    fn serve(
        pictures: &mut Pictures,
        mut done: Vec<Do>,
        (width, height): (u32, u32),
        file: &[u8],
        now: Instant,
    ) -> Vec<Do> {
        let mut rest = Vec::new();
        while !done.is_empty() {
            let mut next = Vec::new();
            for one in done {
                let Do::Call { host, call, tag: Some(tag) } = one else {
                    rest.push(one);
                    continue;
                };
                let result = match call {
                    Call::ImageBegin { .. } => {
                        CallResult::ImageBegun { width, height, format: ImageFormat::Png, size: file.len() as u64 }
                    }
                    Call::ImageChunk { offset, len, .. } => {
                        CallResult::ImageChunk { data: file[offset as usize..][..len as usize].to_vec() }
                    }
                    other => panic!("not a call about a picture: {other:?}"),
                };
                next.extend(pictures.answered(host, tag, result, now));
            }
            done = next;
        }
        rest
    }

    /// A placement of four cells by two that shows all of a picture
    /// `width` by `height`, counted in the phone's own cell.
    fn placement(image: u64, (width, height): (u32, u32)) -> Placement {
        Placement {
            image,
            row: 10,
            col: 1,
            cols: 4,
            rows: 2,
            offset: (0, 0),
            size: (40, 40),
            source: (0, 0, width, height),
            z: -1,
            cell: CellPixels(10, 20),
        }
    }

    const CELL: (f32, f32) = (10.0, 20.0);

    /// A picture goes from named to drawn: asked of the daemon, handed to
    /// the interface as the PNG it came as, and — once the interface says
    /// its copy is there — drawn where the placement stands, the screen
    /// told to draw again.
    #[test]
    fn a_named_picture_is_fetched_decoded_by_the_interface_and_drawn() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 2.0)], now);
        assert_eq!(words(&done), ["begin 5"]);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        // Two of its pixels to one drawn: every other pixel is enough.
        assert!(matches!(&rest[..], [Do::Decode { picture: 1, png, reduction: 2 }] if *png == file), "{rest:?}");
        let at = [placement(5, (80, 80))];
        assert_eq!(pictures.drawn(HOST, &at, 9, CELL, now), [], "nothing for the first moments of the wait");

        let done = pictures.decoded(1, 6400);
        assert!(matches!(done[..], [Do::Redraw { host: HOST, session: SESSION }]), "{done:?}");
        let cells = PictureRect { x: 10.0, y: 20.0, width: 40.0, height: 40.0 };
        assert_eq!(
            pictures.drawn(HOST, &at, 9, CELL, now),
            [PictureSnapshot {
                layer: PictureLayer::BelowText,
                cells,
                what: PictureWhat::Here { picture: 1, shown: cells, whole: cells },
            }]
        );
    }

    /// While a picture is on its way nothing is drawn for 150 ms, then a
    /// frame with the part that came; the screen is told when the frame is
    /// due and when the bar moves a step, not for every piece.
    #[test]
    fn a_picture_on_its_way_gets_its_frame_when_due_and_its_bar_by_steps() {
        let mut pictures = Pictures::new(true);
        let start = Instant::now();
        // Sixty-four pieces: two to a step of the bar.
        let size = 64 * molf_proto::pace::PIECE;
        let file = png(80, 80, size - 24);
        let at = [placement(5, (80, 80))];

        let done = pictures.named(HOST, vec![named(5, 1.0)], start);
        assert_eq!(pictures.due(HOST, start), Some(start + SHOWN_AFTER));
        let [Do::Call { tag: Some(begin), .. }] = done[..] else { panic!("{done:?}") };
        let begun = CallResult::ImageBegun { width: 80, height: 80, format: ImageFormat::Png, size: size as u64 };
        let asked = pictures.answered(HOST, begin, begun, start);
        assert!(
            asked.iter().all(|done| matches!(done, Do::Call { .. })),
            "no frame yet, so nothing to draw: {asked:?}"
        );

        let later = start + SHOWN_AFTER;
        assert_eq!(pictures.due(HOST, later), None, "due now, not later");
        assert_eq!(words(&pictures.frames_due(HOST, later)), ["redraw"]);
        let frame = |pictures: &Pictures| -> Vec<PictureWhat> {
            pictures.drawn(HOST, &at, 9, CELL, later).into_iter().map(|picture| picture.what).collect()
        };
        assert_eq!(frame(&pictures), [PictureWhat::Coming { part: Some(0.0) }]);

        // The pieces come one by one: the screen draws again at every
        // second one.
        let piece = |pictures: &mut Pictures, call: &Do| {
            let Do::Call { call: Call::ImageChunk { offset, len, .. }, tag: Some(tag), .. } = call else {
                panic!("{call:?}")
            };
            let data = file[*offset as usize..][..*len as usize].to_vec();
            pictures.answered(HOST, *tag, CallResult::ImageChunk { data }, later)
        };
        let first = piece(&mut pictures, &asked[0]);
        assert!(!words(&first).contains(&"redraw".to_string()), "{first:?}");
        let second = piece(&mut pictures, &asked[1]);
        assert!(words(&second).contains(&"redraw".to_string()), "{second:?}");
        assert_eq!(frame(&pictures), [PictureWhat::Coming { part: Some(2.0 / 64.0) }]);
    }

    /// What the interface cannot make a bitmap of, and what is no PNG of
    /// the size the daemon said, stands as an empty frame.
    #[test]
    fn what_cannot_be_decoded_is_an_empty_frame() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let at = [placement(5, (80, 80)), placement(6, (80, 80))];
        let file = png(80, 80, 0);
        let done = pictures.named(HOST, vec![named(5, 1.0)], now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 1"]);
        assert_eq!(words(&pictures.undecodable(1)), ["redraw"]);

        // The daemon said ninety across; the file says eighty.
        let done = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], now);
        let rest = serve(&mut pictures, done, (90, 80), &file, now);
        assert_eq!(words(&rest), ["redraw"], "nothing handed over to decode");
        let whats: Vec<PictureWhat> = pictures.drawn(HOST, &at, 9, CELL, now).into_iter().map(|p| p.what).collect();
        assert_eq!(whats, [PictureWhat::Unusable, PictureWhat::Unusable]);
    }

    /// A copy is as detailed as its picture is drawn, in halvings, and
    /// never past what Android draws.
    #[test]
    fn a_copy_is_reduced_to_what_is_drawn_and_to_what_a_phone_can_hold() {
        assert_eq!(reduction(800, 600, 1.0), 1);
        assert_eq!(reduction(800, 600, 0.3), 1, "drawn larger than it is: all of it");
        assert_eq!(reduction(800, 600, 1.9), 1, "not two to one yet");
        assert_eq!(reduction(3840, 2160, 3.7), 2);
        assert_eq!(reduction(3840, 2160, 4.0), 4);
        // Eight thousand a side is sixty-four million pixels: a quarter
        // each way brings it to four, whatever is drawn.
        assert_eq!(reduction(8000, 8000, 1.0), 2);
        assert_eq!(reduction(16000, 16000, 1.0), 4);
        assert_eq!(reduction(4096, 4096, 1.0), 1, "sixteen million exactly is within");
    }

    /// Drawn larger than its copy was made for, a picture is asked for
    /// again; the copy held stands in until the better one is there, and
    /// only then is the interface told to let it go.
    #[test]
    fn a_picture_drawn_larger_comes_again_and_the_old_copy_stands_in() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let at = [placement(5, (80, 80))];
        let done = pictures.named(HOST, vec![named(5, 4.0)], now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 4"]);
        pictures.decoded(1, 400);

        // Drawn smaller still: what is held is more than enough.
        assert!(pictures.named(HOST, vec![named(5, 8.0)], now).is_empty());
        // Drawn at two to one: a quarter of the pixels is too few.
        let done = pictures.named(HOST, vec![named(5, 2.0)], now);
        assert_eq!(words(&done), ["begin 5"]);
        let here = |pictures: &Pictures| match pictures.drawn(HOST, &at, 9, CELL, now + SHOWN_AFTER)[..] {
            [PictureSnapshot { what: PictureWhat::Here { picture, .. }, .. }] => picture,
            ref other => panic!("{other:?}"),
        };
        assert_eq!(here(&pictures), 1, "the coarse copy, not a frame");
        assert_eq!(pictures.due(HOST, now), None, "and so no frame to wait for");

        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 2 by 2"]);
        assert_eq!(here(&pictures), 1);
        assert_eq!(words(&pictures.decoded(2, 1600)), ["dropped 1", "redraw"]);
        assert_eq!(here(&pictures), 2);
    }

    /// The switch off: what was on its way is cancelled, what was held is
    /// kept within the budget but not drawn, and nothing is asked for.
    /// On again, the pictures named are there or asked for.
    #[test]
    fn the_switch_off_asks_for_nothing_and_draws_nothing() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let at = [placement(5, (80, 80)), placement(6, (80, 80))];
        let done = pictures.named(HOST, vec![named(5, 1.0)], now);
        serve(&mut pictures, done, (80, 80), &file, now);
        pictures.decoded(1, 25_600);
        let begun = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], now);
        assert_eq!(words(&begun), ["begin 6"]);

        assert_eq!(words(&pictures.set_shown(false, now)), ["cancel 6", "redraw"]);
        assert_eq!(pictures.drawn(HOST, &at, 9, CELL, now), []);
        assert_eq!(pictures.due(HOST, now), None);

        assert_eq!(words(&pictures.set_shown(true, now)), ["begin 6", "redraw"], "the one held needs no asking");
        assert!(matches!(
            pictures.drawn(HOST, &at, 9, CELL, now)[..],
            [PictureSnapshot { what: PictureWhat::Here { picture: 1, .. }, .. }]
        ));
    }

    /// Another start of the daemon means other pictures under the same
    /// keys: the copies held go, and one still being made is nobody's when
    /// it is done. The same start keeps them.
    #[test]
    fn another_start_of_the_daemon_takes_its_pictures_away() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        assert!(pictures.connected(HOST, "first", now).is_empty());
        let done = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        let [Do::Decode { picture: first, .. }, Do::Decode { picture: second, .. }] = rest[..] else {
            panic!("{rest:?}")
        };
        pictures.decoded(first, 25_600);

        assert!(pictures.interrupted(HOST, now).is_empty());
        assert!(pictures.connected(HOST, "first", now).is_empty(), "the same daemon: what is held stays");
        assert!(pictures.interrupted(HOST, now).is_empty());
        assert_eq!(words(&pictures.connected(HOST, "second", now)), [format!("dropped {first}")]);
        assert_eq!(words(&pictures.decoded(second, 25_600)), [format!("dropped {second}")]);
    }

    #[test]
    fn a_png_says_its_size_in_its_first_chunk() {
        assert_eq!(png_size(&png(640, 480, 0)), Some((640, 480)));
        assert_eq!(png_size(b"GIF89a"), None);
        assert_eq!(png_size(&png(640, 480, 0)[..20]), None, "cut short");
    }
}
