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
//!   copy held stays until the better one takes its place
//!   ([`Pictures::better`]).
//!
//! [`Pictures`] is the rules: no lock, no socket, no clock — the time is
//! handed in, and what is to be done comes back as [`Do`]. [`Carrier`]
//! carries that out: the calls down each host's connection, the rest to the
//! interface.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use molf_client::images::{
    Fetched, ImageStore, Look, Rank, Tag, Wanted,
    place::{self, SHOWN_AFTER},
    view::View,
};
use molf_proto::{Call, CallResult, ImageFormat, Placement, SessionId};
use molf_tls::Fingerprint;
use parking_lot::Mutex;

use crate::{
    api::Listener,
    types::{PictureSnapshot, PictureWhat, ViewedPicture, ViewedWhat},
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

/// The longest side one copy has. A bitmap is drawn as one texture, and
/// 8192 is what every graphics device allows of a texture's side: a tall
/// picture — a page 1080 by 15 000 — is within [`MOST_PIXELS`] and would
/// still not be drawn.
const MOST_SIDE: u32 = 8192;

/// The parts a picture's way is told in: a frame's bar moves by a
/// thirty-second, not by every piece that came.
const STEPS: f32 = 32.0;

/// The interface's copy of a picture: whose it is, its number there, the
/// picture's own size as the daemon said it, and by how much each side
/// was reduced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Kept {
    host: Fingerprint,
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

/// Which asking an answer is of: a picture is asked for to be shown, and
/// — `better` — a second time for a more detailed copy of one that is
/// held. The two are two stores' and share no tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) better: bool,
    pub(crate) tag: Tag,
}

/// What the rules want done.
#[derive(Debug)]
pub(crate) enum Do {
    /// A call to `host`; its answer comes back as `asked`, or is nobody's.
    Call { host: Fingerprint, call: Call, asked: Option<Asked> },
    /// The interface makes its copy of `picture` from `png`, each side
    /// reduced by `reduction`.
    Decode { picture: u64, png: Vec<u8>, reduction: u32 },
    /// The interface lets its copy go: a copy of `host`'s picture, or one
    /// the rules never knew whose.
    Dropped { host: Option<Fingerprint>, picture: u64 },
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

/// What a copy the interface is making is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum For {
    /// The screens: the picture's first copy.
    Screens,
    /// The place of a coarser copy that the screens hold.
    Better,
    /// The viewer, which draws the picture larger than any screen.
    Viewer,
}

/// A copy the interface is making.
struct Decoding {
    host: Fingerprint,
    image: u64,
    kept: Kept,
    made_for: For,
}

/// The picture a person opened to look at alone (MB16): whose it is, and
/// how closely the viewer draws it now.
struct Viewer {
    host: Fingerprint,
    session: SessionId,
    image: u64,
    /// Where the picture lies in the viewer: there once the viewer's size
    /// and the picture's are both known.
    view: Option<View>,
    /// The viewer's own copy, more detailed than the screens': made when
    /// the zoom asks for it, let go when the viewer closes, when the
    /// person shows no pictures and when Android wants memory back — the
    /// screens' copy stays as coarse as the screens draw it.
    copy: Option<Kept>,
}

pub(crate) struct Pictures {
    store: ImageStore<Fingerprint, Kept>,
    /// The pictures asked for a second time: held, and drawn larger than
    /// their copy was made for. A store of its own, so that the copy held
    /// stays held — and drawn — whatever becomes of the second asking: a
    /// connection lost, a file the phone cannot decode at that size, a
    /// picture gone meanwhile. It keeps nothing: what it fetches takes the
    /// old copy's place in `store`.
    better: ImageStore<Fingerprint, ()>,
    /// The start of its daemon each host's pictures are of
    /// (`ServerHello::run`): a key means the same picture only within one.
    runs: HashMap<Fingerprint, String>,
    /// What each host's screens name now, as its thread last said.
    named: HashMap<Fingerprint, Vec<Named>>,
    /// The hosts whose daemons can be asked now: their links serve.
    asking: HashSet<Fingerprint>,
    /// The person's switch: off, nothing is asked for, drawn or kept.
    shown: bool,
    /// Android asked for memory back (`onTrimMemory`): until the app is
    /// in front again, nothing is kept but what the screens name.
    trimmed: bool,
    /// Copies the interface is making, by their numbers.
    decoding: HashMap<u64, Decoding>,
    viewer: Option<Viewer>,
    /// The viewer's size in the phone's pixels, once it has said. The
    /// phone's screen's, not one opened picture's: said before the core
    /// heard of the opening, or for the picture before, it is as true of
    /// this one.
    viewer_size: Option<(f32, f32)>,
    /// Copies nobody holds any more, to be let go with the next word to
    /// the interface.
    orphans: Vec<Kept>,
    /// The next copy's number.
    copies: u64,
}

/// By how much each side of a picture is reduced as it is decoded: the
/// largest power of two — what Android's decoder reduces by — that leaves
/// at least a pixel of the picture to every pixel drawn, and then as much
/// more as brings the copy under [`MOST_PIXELS`] and [`MOST_SIDE`].
fn reduction(width: u32, height: u32, detail: f32) -> u32 {
    let mut by: u32 = 1;
    while by < 1 << 15 && (by * 2) as f32 <= detail {
        by *= 2;
    }
    let fits = |by: u32| {
        let (width, height) = (width.div_ceil(by), height.div_ceil(by));
        width.max(height) <= MOST_SIDE && u64::from(width) * u64::from(height) <= MOST_PIXELS
    };
    while by < 1 << 15 && !fits(by) {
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
        let mut pictures = Self {
            store: ImageStore::new(0),
            better: ImageStore::new(0),
            runs: HashMap::new(),
            named: HashMap::new(),
            asking: HashSet::new(),
            shown,
            trimmed: false,
            decoding: HashMap::new(),
            viewer: None,
            viewer_size: None,
            orphans: Vec::new(),
            copies: 0,
        };
        pictures.store.set_budget(pictures.spare());
        pictures
    }

    /// What may be kept of pictures no screen names: nothing while the
    /// person shows none or Android wants memory back.
    fn spare(&self) -> usize {
        if self.shown && !self.trimmed { BUDGET } else { 0 }
    }

    /// The person's switch moved. Off, what was on its way is cancelled
    /// and every copy is let go: pictures nobody is shown are not worth a
    /// megabyte.
    pub(crate) fn set_shown(&mut self, shown: bool, now: Instant) -> Vec<Do> {
        if self.shown == shown {
            return Vec::new();
        }
        self.shown = shown;
        self.store.set_budget(self.spare());
        if !shown {
            // With no pictures there is none to look at.
            self.close_viewer();
        }
        let mut done = Vec::new();
        // Every screen that names a picture draws it now, or no more.
        for host in self.hosts() {
            for named in self.names(host) {
                redraw(&mut done, host, named.session);
            }
        }
        done.extend(self.tell(now));
        done
    }

    /// Android asked for memory back, or — `false` — the app is in front
    /// again. Asked, the copies no screen names go at once, and so does
    /// the viewer's own: the largest there is, and outside every budget.
    /// The viewer draws the screens' copy until the app is in front, and
    /// then asks for its own again.
    pub(crate) fn trimmed(&mut self, trimmed: bool, now: Instant) -> Vec<Do> {
        self.trimmed = trimmed;
        self.store.set_budget(self.spare());
        if trimmed && let Some(viewer) = &mut self.viewer {
            self.orphans.extend(viewer.copy.take());
        }
        let mut done = Vec::new();
        self.improve(now, &mut done);
        self.go_on(&mut done);
        done
    }

    /// What `host`'s screens name now — all of it, every time — and
    /// whether its daemon can be asked for them: its link serves.
    pub(crate) fn named(&mut self, host: Fingerprint, named: Vec<Named>, serving: bool, now: Instant) -> Vec<Do> {
        if named.is_empty() {
            self.named.remove(&host);
        } else {
            self.named.insert(host, named);
        }
        if serving {
            self.asking.insert(host);
        } else {
            self.asking.remove(&host);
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
    /// again over the next one, and nothing is asked until then. Its
    /// screens go on naming their pictures: those held are on the screen
    /// still, and are kept whatever they weigh.
    pub(crate) fn interrupted(&mut self, host: Fingerprint, now: Instant) -> Vec<Do> {
        self.store.interrupted(host);
        self.better.interrupted(host);
        self.asking.remove(&host);
        self.tell(now)
    }

    /// `host` is out of the phone, and its pictures with it.
    pub(crate) fn forget(&mut self, host: Fingerprint, now: Instant) -> Vec<Do> {
        self.runs.remove(&host);
        self.named.remove(&host);
        self.asking.remove(&host);
        self.forget_pictures(host);
        self.tell(now)
    }

    fn forget_pictures(&mut self, host: Fingerprint) {
        self.store.forget(host);
        self.better.forget(host);
        // A copy being made of one of them is nobody's when it is done
        // (`decoded`): the same key may be another picture by then.
        self.decoding.retain(|_, decoding| decoding.host != host);
        // And the picture looked at is no longer the one that was opened.
        if self.viewer.as_ref().is_some_and(|viewer| viewer.host == host) {
            self.close_viewer();
        }
    }

    fn close_viewer(&mut self) {
        if let Some(viewer) = self.viewer.take() {
            self.orphans.extend(viewer.copy);
        }
    }

    /// A person opened picture `image` of a screen of `host` to look at it
    /// alone. It is named for as long as it is looked at, whatever the
    /// screen does meanwhile.
    pub(crate) fn view(&mut self, host: Fingerprint, session: SessionId, image: u64, now: Instant) -> Vec<Do> {
        self.close_viewer();
        if self.shown {
            self.viewer = Some(Viewer { host, session, image, view: None, copy: None });
        }
        self.tell(now)
    }

    /// The viewer is this large now: as it opens, and when the phone
    /// turns. Kept whether a picture is opened or not (`viewer_size`).
    pub(crate) fn view_resized(&mut self, size: (f32, f32), now: Instant) -> Vec<Do> {
        if !(size.0.is_finite() && size.1.is_finite() && size.0 > 0.0 && size.1 > 0.0) {
            return Vec::new();
        }
        self.viewer_size = Some(size);
        let Some(viewer) = &mut self.viewer else { return Vec::new() };
        if let Some(view) = &mut viewer.view {
            view.resized(size);
        }
        self.tell(now)
    }

    /// A gesture in the viewer moved its picture (`View`): drawn closer
    /// than the copy there is, the picture is asked for again, for the
    /// viewer alone.
    pub(crate) fn view_moved(&mut self, moved: impl FnOnce(&mut View), now: Instant) -> Vec<Do> {
        let Some(view) = self.viewer.as_mut().and_then(|viewer| viewer.view.as_mut()) else { return Vec::new() };
        moved(view);
        self.tell(now)
    }

    /// The picture is laid out in the viewer as soon as there is what to
    /// lay out: the viewer's size, and the picture's — known when its
    /// first copy is held.
    fn lay_out_viewed(&mut self) {
        let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.view.is_none()) else { return };
        let (Some(size), Look::Held(kept)) = (self.viewer_size, self.store.get(viewer.host, viewer.image)) else {
            return;
        };
        viewer.view = Some(View::fitted((kept.width, kept.height), size));
    }

    /// The viewer closed: its own copy goes, and what was on its way for
    /// it is given up.
    pub(crate) fn view_closed(&mut self, now: Instant) -> Vec<Do> {
        self.close_viewer();
        self.tell(now)
    }

    /// What the viewer draws, `None` while nothing is opened. The parts
    /// are in [`STEPS`]: what two of these differ in is news.
    pub(crate) fn viewed(&self) -> Option<ViewedPicture> {
        let viewer = self.viewer.as_ref()?;
        let part = |got: u64, size: Option<u64>| {
            let part = size.filter(|size| *size > 0).map_or(0.0, |size| got as f32 / size as f32);
            (part.clamp(0.0, 1.0) * STEPS).floor() / STEPS
        };
        let here = |kept: &Kept| ViewedWhat::Here { picture: kept.picture, width: kept.width, height: kept.height };
        let what = match (&viewer.copy, self.store.get(viewer.host, viewer.image)) {
            (Some(copy), _) => here(copy),
            (None, Look::Held(kept)) => here(kept),
            (None, Look::Coming { got, size, .. }) => ViewedWhat::Coming { part: size.map(|_| part(got, size)) },
            // Not asked for yet: its host is out of touch, and the picture
            // waits for the link as it does on a screen (`tell`). On its
            // way, then — not one that cannot be shown.
            (None, Look::Unknown) => ViewedWhat::Coming { part: None },
            (None, Look::Unusable | Look::Gone) => ViewedWhat::Unusable,
        };
        let finer = match self.better.get(viewer.host, viewer.image) {
            Look::Coming { got, size, .. } if self.viewer_wants().is_some() => Some(part(got, size)),
            _ => None,
        };
        let at = viewer.view.as_ref().map(|view| view.rect().into());
        Some(ViewedPicture {
            host: viewer.host.to_string(),
            session: viewer.session.0,
            image: viewer.image,
            what,
            finer,
            at,
        })
    }

    /// The host whose thread tells of the viewer.
    fn viewer_host(&self) -> Option<Fingerprint> {
        self.viewer.as_ref().map(|viewer| viewer.host)
    }

    /// The picture the viewer needs a more detailed copy of than there is,
    /// and by how much that copy is reduced: counted from the picture's
    /// size, which is known once the screens' copy is held. None while
    /// Android wants memory back: a copy for the zoom is the first thing
    /// a phone short of memory does without.
    fn viewer_wants(&self) -> Option<(Fingerprint, u64, u32)> {
        let viewer = self.viewer.as_ref().filter(|_| self.shown && !self.trimmed)?;
        let Look::Held(kept) = self.store.get(viewer.host, viewer.image) else { return None };
        let has = viewer.copy.as_ref().map_or(kept.reduction, |copy| copy.reduction);
        let wants = reduction(kept.width, kept.height, viewer.view.as_ref()?.detail());
        (wants < has).then_some((viewer.host, viewer.image, wants))
    }

    /// What `host`'s screens name, and the picture looked at if it is this
    /// host's: whoever shows a picture hears of what becomes of it.
    fn names(&self, host: Fingerprint) -> impl Iterator<Item = Named> + '_ {
        let viewed = self.viewer.as_ref().filter(|viewer| viewer.host == host).map(|viewer| Named {
            session: viewer.session,
            image: viewer.image,
            rank: Rank::OnView,
            // The telling its screen names it by, if it still does.
            set: self.set_of(host, viewer.image),
            detail: f32::INFINITY,
        });
        self.named.get(&host).into_iter().flatten().copied().chain(viewed)
    }

    fn set_of(&self, host: Fingerprint, image: u64) -> u64 {
        let named = self.named.get(&host).into_iter().flatten().filter(|named| named.image == image);
        named.map(|named| named.set).max().unwrap_or(0)
    }

    /// Every host that names something.
    fn hosts(&self) -> Vec<Fingerprint> {
        let mut hosts: Vec<Fingerprint> = self.named.keys().copied().collect();
        hosts.extend(self.viewer_host().filter(|host| !hosts.contains(host)));
        hosts
    }

    /// The daemon's answer to the call handed out as `asked`.
    pub(crate) fn answered(&mut self, host: Fingerprint, asked: Asked, result: CallResult, now: Instant) -> Vec<Do> {
        let mut done = Vec::new();
        if asked.better {
            // Nothing of it is drawn until it is there whole and decoded.
            self.better.answered(host, asked.tag, result);
            self.go_on(&mut done);
            return done;
        }
        let (Tag::Begin { image, .. } | Tag::Chunk { image, .. }) = asked.tag;
        let before = self.seen(host, image, now);
        self.store.answered(host, asked.tag, result);
        // Most pieces move nothing a person sees: the first 150 ms draw
        // nothing at all, and the bar moves by a step.
        if step(&before) != step(&self.seen(host, image, now)) {
            self.redraw_named(&mut done, host, image);
        }
        self.go_on(&mut done);
        done
    }

    /// The interface made its copy `picture`, which weighs `bytes`.
    pub(crate) fn decoded(&mut self, picture: u64, bytes: u64, now: Instant) -> Vec<Do> {
        let Some(Decoding { host, image, kept, made_for }) = self.decoding.remove(&picture) else {
            // Of a host forgotten meanwhile, or of nothing this core asked
            // for: not kept on either side.
            return vec![Do::Dropped { host: None, picture }];
        };
        let cost = usize::try_from(bytes).unwrap_or(usize::MAX);
        // A copy the store has no place for any more — the picture was
        // forgotten meanwhile — comes back among its dropped.
        match made_for {
            For::Screens => self.store.hold(host, image, kept, cost),
            For::Better => {
                self.store.replace(host, image, kept, cost);
            }
            For::Viewer => {
                // Not kept while Android wants its memory back: made for
                // a zoom, it is the largest copy there is.
                let kept_now = !self.trimmed;
                match self.viewer.as_mut().filter(|viewer| kept_now && (viewer.host, viewer.image) == (host, image)) {
                    Some(viewer) => self.orphans.extend(viewer.copy.replace(kept)),
                    // Or closed while the copy was being made.
                    None => self.orphans.push(kept),
                }
            }
        }
        let mut done = Vec::new();
        // The screen first, the old copy's end after it: a frame that
        // still names the old one finds it. The viewer's own copy is no
        // screen's: the viewer hears of it by what it draws (`Carrier`).
        if made_for != For::Viewer {
            self.redraw_named(&mut done, host, image);
        }
        if made_for != For::Screens {
            // The second asking is over, and forgotten: whoever wants a
            // better copy still — the screens after the viewer, the viewer
            // zoomed further meanwhile, the same viewer opened again —
            // has it asked for anew.
            self.better.done(host, image);
        }
        // Drawn larger while this copy was being made, it is too coarse
        // the moment it is there.
        self.improve(now, &mut done);
        self.go_on(&mut done);
        done
    }

    /// The interface could make nothing of `picture`.
    pub(crate) fn undecodable(&mut self, picture: u64) -> Vec<Do> {
        let Some(Decoding { host, image, made_for, .. }) = self.decoding.remove(&picture) else { return Vec::new() };
        let mut done = Vec::new();
        if made_for == For::Screens {
            self.store.unusable(host, image);
            self.redraw_named(&mut done, host, image);
        } else {
            // The copy held is as good as this phone makes of it: it
            // stays, and the picture is not asked for a third time while
            // it is named.
            self.better.unusable(host, image);
        }
        self.go_on(&mut done);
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
            Look::Coming { since, .. } => Some(since + SHOWN_AFTER),
            _ => None,
        };
        self.names(host).filter_map(|named| waiting(&named)).filter(|due| *due > now).min()
    }

    /// The wait [`due`](Self::due) told of is over: the screens of `host`
    /// with a frame to show draw it.
    pub(crate) fn frames_due(&self, host: Fingerprint, now: Instant) -> Vec<Do> {
        let mut done = Vec::new();
        for named in self.names(host) {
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
            Look::Coming { since, .. } if now < since + SHOWN_AFTER => Seen::Nothing,
            Look::Coming { got, size, .. } => {
                Seen::Frame(size.filter(|size| *size > 0).map(|size| got as f32 / size as f32))
            }
            Look::Unusable => Seen::Empty,
            // Gone: the next screen will not name it. Unknown: its host's
            // thread has not said it yet, and will.
            Look::Gone | Look::Unknown => Seen::Nothing,
        }
    }

    /// The closest `host`'s screens draw `image` now; `None` when none
    /// of them names it.
    fn on_screens(&self, host: Fingerprint, image: u64) -> Option<f32> {
        let named = self.named.get(&host).into_iter().flatten().filter(|named| named.image == image);
        named.map(|named| named.detail).min_by(f32::total_cmp)
    }

    /// How closely the first copy of `image` is drawn: by the screens, or
    /// — a picture no screen names, looked at in the viewer after it left
    /// its screen — by the viewer. Only the first copy: a held one is the
    /// screens', and the viewer's zoom gets a copy of its own.
    fn detail(&self, host: Fingerprint, image: u64) -> f32 {
        let viewed = self.viewer.as_ref().filter(|viewer| (viewer.host, viewer.image) == (host, image));
        let viewed = viewed.and_then(|viewer| viewer.view.as_ref()).map(View::detail);
        self.on_screens(host, image).or(viewed).unwrap_or(1.0)
    }

    /// Whether a person can point at picture `image` of `host`: it is
    /// shown here, and the store has heard of it.
    pub(crate) fn pointable(&self, host: Fingerprint, image: u64) -> bool {
        self.shown && !matches!(self.store.get(host, image), Look::Unknown | Look::Gone)
    }

    /// By how much the screens' copy of a picture should be reduced, if
    /// by less than the copy held is: the screens draw it larger than the
    /// copy was made for. The one place that says so: asked whenever what
    /// is named moves and whenever a copy arrives. The screens only — the
    /// viewer's zoom is `viewer_wants`, or a picture looked at closely
    /// after its screen scrolled away would come a second time for the
    /// screens that do not draw it.
    fn coarse(&self, host: Fingerprint, image: u64, kept: &Kept) -> Option<u32> {
        let wants = reduction(kept.width, kept.height, self.on_screens(host, image)?);
        (wants < kept.reduction).then_some(wants)
    }

    /// Whether a picture of `host` is being made into its first copy.
    fn being_made(&self, host: Fingerprint, image: u64) -> bool {
        let made =
            |decoding: &Decoding| decoding.made_for == For::Screens && (decoding.host, decoding.image) == (host, image);
        self.decoding.values().any(made)
    }

    /// Everything every host's screens name is told to the store anew — it
    /// is what the store's "named no more" means. Of a host that cannot be
    /// asked, only what is here already: held, it stays named and so
    /// kept; the rest waits for the link.
    fn tell(&mut self, now: Instant) -> Vec<Do> {
        let mut wanted: Vec<Wanted<Fingerprint>> = Vec::new();
        for host in self.hosts().into_iter().filter(|_| self.shown) {
            let here = |named: &Named| {
                self.asking.contains(&host)
                    || matches!(self.store.get(host, named.image), Look::Held(_))
                    || self.being_made(host, named.image)
            };
            wanted.extend(self.names(host).filter(here).map(|named| Wanted {
                origin: host,
                session: named.session,
                image: named.image,
                rank: named.rank,
                set: named.set,
            }));
        }
        let mut done: Vec<Do> =
            self.store.show(wanted, now).into_iter().map(|(host, call)| Do::Call { host, call, asked: None }).collect();
        self.improve(now, &mut done);
        self.go_on(&mut done);
        done
    }

    /// The pictures held more coarsely than they are drawn now — on a
    /// screen, or in the viewer — are asked for again: all of them, every
    /// time, as `tell` names the rest.
    fn improve(&mut self, now: Instant, done: &mut Vec<Do>) {
        self.lay_out_viewed();
        let mut wanted: Vec<Wanted<Fingerprint>> = Vec::new();
        let viewed = self.viewer_wants().map(|(host, image, _)| (host, image));
        for host in self.hosts().into_iter().filter(|host| self.shown && self.asking.contains(host)) {
            for named in self.names(host) {
                let coarse = match self.store.get(host, named.image) {
                    Look::Held(kept) => self.coarse(host, named.image, kept).is_some(),
                    _ => false,
                };
                if coarse || viewed == Some((host, named.image)) {
                    wanted.push(Wanted {
                        origin: host,
                        session: named.session,
                        image: named.image,
                        rank: named.rank,
                        set: named.set,
                    });
                }
            }
        }
        let given_up = self.better.show(wanted, now);
        done.extend(given_up.into_iter().map(|(host, call)| Do::Call { host, call, asked: None }));
    }

    /// The calls the stores want made, the pictures that came whole handed
    /// on to be decoded, and the copies nobody needs let go. After
    /// anything a store was told.
    fn go_on(&mut self, done: &mut Vec<Do>) {
        while let Some(ask) = self.store.ask() {
            let asked = Some(Asked { better: false, tag: ask.tag });
            done.push(Do::Call { host: ask.origin, call: ask.call, asked });
        }
        while let Some(ask) = self.better.ask() {
            let asked = Some(Asked { better: true, tag: ask.tag });
            done.push(Do::Call { host: ask.origin, call: ask.call, asked });
        }
        for (host, image, fetched) in self.store.take_fetched() {
            match usable(&fetched) {
                Ok(()) => {
                    let reduction = reduction(fetched.width, fetched.height, self.detail(host, image));
                    self.decode(done, (host, image), fetched, reduction, For::Screens)
                }
                Err(why) => {
                    tracing::warn!(host = %host.short(), image, "a picture cannot be shown: {why}");
                    self.store.unusable(host, image);
                    self.redraw_named(done, host, image);
                }
            }
        }
        for (host, image, fetched) in self.better.take_fetched() {
            let screens = match self.store.get(host, image) {
                Look::Held(kept) => self.coarse(host, image, kept),
                _ => None,
            };
            // The viewer first: it is what the person looks at now, and
            // the screens' turn comes when this asking is over.
            let viewed = self.viewer_wants().filter(|(of, one, _)| (*of, *one) == (host, image));
            match (usable(&fetched), viewed, screens) {
                (Err(why), ..) => {
                    tracing::warn!(host = %host.short(), image, "no better copy of a picture: {why}");
                    self.better.unusable(host, image);
                }
                (Ok(()), Some((.., reduction)), _) => self.decode(done, (host, image), fetched, reduction, For::Viewer),
                (Ok(()), None, Some(reduction)) => self.decode(done, (host, image), fetched, reduction, For::Better),
                // Drawn smaller again meanwhile, or held no more: there is
                // no better copy to make, and this asking is over.
                (Ok(()), None, None) => self.better.done(host, image),
            }
        }
        // It holds nothing of the interface's.
        let _ = self.better.take_dropped();
        let mut dropped = self.store.take_dropped();
        dropped.append(&mut self.orphans);
        done.extend(dropped.into_iter().map(|kept| Do::Dropped { host: Some(kept.host), picture: kept.picture }));
    }

    /// Hands a picture that came to the interface, as a copy of a number
    /// of its own.
    fn decode(
        &mut self,
        done: &mut Vec<Do>,
        (host, image): (Fingerprint, u64),
        fetched: Fetched,
        reduction: u32,
        made_for: For,
    ) {
        self.copies += 1;
        let kept = Kept { host, picture: self.copies, width: fetched.width, height: fetched.height, reduction };
        self.decoding.insert(kept.picture, Decoding { host, image, kept, made_for });
        done.push(Do::Decode { picture: kept.picture, png: fetched.bytes, reduction });
    }

    fn redraw_named(&self, done: &mut Vec<Do>, host: Fingerprint, image: u64) {
        for named in self.names(host).filter(|named| named.image == image) {
            redraw(done, host, named.session);
        }
    }
}

/// Whether the interface can make a copy of a picture that came, and why
/// not.
fn usable(fetched: &Fetched) -> Result<(), &'static str> {
    // A daemon sends PNG to every client that is not on its own machine
    // (`molf-server`, `Connection::afar`), which a phone never is; the
    // engine's raw pixels would want a decoder of ours here.
    if fetched.format != ImageFormat::Png {
        return Err("not a PNG");
    }
    // Android allocates by the file's own word on its size, and the
    // reduction is counted from the daemon's: they have to agree.
    if png_size(&fetched.bytes) != Some((fetched.width, fetched.height)) {
        return Err("a PNG of another size than was said");
    }
    Ok(())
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
pub(crate) type Caller = Box<dyn Fn(Call, Option<Asked>) + Send>;

/// What a host's thread tells the interface of its pictures.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Tell {
    /// `screen_changed` of this session.
    Redraw(SessionId),
    /// `picture_dropped` of this copy.
    Dropped(u64),
    /// `picture_view_changed`: the viewer draws something else.
    Viewed,
}

/// Hands a word for the interface to a host's thread; `false` when the
/// thread is no more.
pub(crate) type Teller = Box<dyn Fn(Tell) -> bool + Send>;

struct Held {
    pictures: Pictures,
    callers: HashMap<Fingerprint, Caller>,
    threads: HashMap<Fingerprint, Teller>,
}

/// The rules under their lock, and what carries out their word.
///
/// The lock is a leaf: nothing else of the core is taken under it, and it
/// may be taken under a host's model (`HostLink::screen`). Calls are made
/// under it — in the order the stores decided them, so that a picture given
/// up and named again is cancelled before it is begun anew — which is safe
/// because a caller only queues: the answer goes to the host's thread as a
/// message.
///
/// That a screen draws other pictures is said by the host's own thread,
/// which says every other change of that screen too: the interface takes
/// a snapshot when told, and told from two threads it could keep the older
/// of two. A copy let go is said there as well, after the screen that
/// stopped naming it. A file to decode is handed over from here, once the
/// lock is let go: megabytes, and in no order with anything.
pub(crate) struct Carrier {
    held: Mutex<Held>,
    listener: std::sync::Arc<dyn Listener>,
}

impl Carrier {
    pub(crate) fn new(shown: bool, listener: std::sync::Arc<dyn Listener>) -> Self {
        let held = Held { pictures: Pictures::new(shown), callers: HashMap::new(), threads: HashMap::new() };
        Self { held: Mutex::new(held), listener }
    }

    /// Something happened: the rules are told, with the time, and what
    /// they answer is done.
    pub(crate) fn act(&self, happened: impl FnOnce(&mut Pictures, Instant) -> Vec<Do>) {
        self.carry(|held, now| happened(&mut held.pictures, now));
    }

    /// A gesture in the viewer, and what the viewer draws after it — read
    /// under the lock the gesture moved it under: read under another, the
    /// answer could be of a viewer closed and opened on another picture in
    /// between.
    pub(crate) fn gesture(&self, moved: impl FnOnce(&mut Pictures, Instant) -> Vec<Do>) -> Option<ViewedPicture> {
        let mut viewed = None;
        self.carry(|held, now| {
            let done = moved(&mut held.pictures, now);
            viewed = held.pictures.viewed();
            done
        });
        viewed
    }

    /// One lock for what happened and for what follows from it.
    fn carry(&self, happened: impl FnOnce(&mut Held, Instant) -> Vec<Do>) {
        let mut viewed = false;
        let told: Vec<Do> = {
            let mut held = self.held.lock();
            let mut told = Vec::new();
            // Where the picture lies is the gesture's own answer, not news.
            let drawn = |pictures: &Pictures| pictures.viewed().map(|viewed| ViewedPicture { at: None, ..viewed });
            let before = (drawn(&held.pictures), held.pictures.viewer_host());
            let done = happened(&mut held, Instant::now());
            let after = (drawn(&held.pictures), held.pictures.viewer_host());
            // What the viewer draws moved, whatever moved it. Said first:
            // the copy it drew until now is let go after it.
            if before.0 != after.0 {
                let thread = after.1.or(before.1).and_then(|host| held.threads.get(&host));
                viewed = !thread.is_some_and(|thread| thread(Tell::Viewed));
            }
            for done in done {
                match done {
                    Do::Call { host, call, asked } => {
                        // No connection: the host's thread says so next
                        // (`interrupted`), and the call is asked anew then.
                        if let Some(caller) = held.callers.get(&host) {
                            caller(call, asked);
                        }
                    }
                    // A host without a thread shows no screen.
                    Do::Redraw { host, session } => {
                        if let Some(thread) = held.threads.get(&host) {
                            thread(Tell::Redraw(session));
                        }
                    }
                    Do::Dropped { host, picture } => {
                        let through = host.and_then(|host| held.threads.get(&host));
                        // Nobody to say it in order: said from here, for
                        // the copy is to be freed either way.
                        if !through.is_some_and(|thread| thread(Tell::Dropped(picture))) {
                            told.push(Do::Dropped { host, picture });
                        }
                    }
                    decode @ Do::Decode { .. } => told.push(decode),
                }
            }
            told
        };
        // No thread to say it in order: its host is gone, and so is what
        // there was to be out of order with.
        if viewed {
            self.listener.picture_view_changed();
        }
        for done in told {
            match done {
                Do::Decode { picture, png, reduction } => self.listener.picture_arrived(picture, png, reduction),
                Do::Dropped { picture, .. } => self.listener.picture_dropped(picture),
                Do::Call { .. } | Do::Redraw { .. } => {}
            }
        }
    }

    pub(crate) fn read<T>(&self, read: impl FnOnce(&Pictures, Instant) -> T) -> T {
        read(&self.held.lock().pictures, Instant::now())
    }

    /// The thread of `host` runs, and tells the interface through `teller`.
    pub(crate) fn started(&self, host: Fingerprint, teller: Teller) {
        self.held.lock().threads.insert(host, teller);
    }

    /// The thread of `host` ends, its connection with it. What it was
    /// still to tell is its own to say before it goes (`Worker::run`).
    pub(crate) fn ended(&self, host: Fingerprint) {
        self.carry(|held, now| {
            held.callers.remove(&host);
            held.threads.remove(&host);
            held.pictures.interrupted(host, now)
        });
    }

    /// `host` has a connection, to the start `run` of its daemon, and
    /// `caller` makes calls over it.
    pub(crate) fn connected(&self, host: Fingerprint, run: &str, caller: Caller) {
        self.carry(|held, now| {
            held.callers.insert(host, caller);
            held.pictures.connected(host, run, now)
        });
    }

    /// The connection of `host` is gone.
    pub(crate) fn interrupted(&self, host: Fingerprint) {
        self.carry(|held, now| {
            held.callers.remove(&host);
            held.pictures.interrupted(host, now)
        });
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
    use crate::types::{PictureLayer, PictureRect, ViewedPicture, ViewedWhat};

    const HOST: Fingerprint = Fingerprint([7; 32]);
    const SESSION: SessionId = SessionId(3);

    fn named(image: u64, detail: f32) -> Named {
        Named { session: SESSION, image, rank: Rank::OnView, set: 1, detail }
    }

    /// What was to be done, in words: a call by its kind and picture —
    /// "again" when it is for a better copy — and a copy by its number.
    fn words(done: &[Do]) -> Vec<String> {
        let word = |done: &Do| match done {
            Do::Call { call, asked: Some(asked), .. } => {
                let again = if asked.better { " again" } else { "" };
                match call {
                    Call::ImageBegin { image, .. } => format!("begin {image}{again}"),
                    Call::ImageChunk { image, .. } => format!("piece of {image}{again}"),
                    other => panic!("not a call about a picture: {other:?}"),
                }
            }
            Do::Call { call: Call::ImageCancel { image, .. }, asked: None, .. } => format!("cancel {image}"),
            Do::Call { call, .. } => panic!("not a call about a picture: {call:?}"),
            Do::Decode { picture, reduction, .. } => format!("decode {picture} by {reduction}"),
            Do::Dropped { picture, .. } => format!("dropped {picture}"),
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
                let Do::Call { host, call, asked: Some(asked) } = one else {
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
                next.extend(pictures.answered(host, asked, result, now));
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

    /// The copy drawn where picture five stands, long after it was named.
    fn here(pictures: &Pictures, now: Instant) -> Option<u64> {
        match pictures.drawn(HOST, &[placement(5, (80, 80))], 9, CELL, now + SHOWN_AFTER)[..] {
            [PictureSnapshot { what: PictureWhat::Here { picture, .. }, .. }] => Some(picture),
            _ => None,
        }
    }

    /// A picture goes from named to drawn: asked of the daemon, handed to
    /// the interface as the PNG it came as, and — once the interface says
    /// its copy is there — drawn where the placement stands, the screen
    /// told to draw again.
    #[test]
    fn a_named_picture_is_fetched_decoded_by_the_interface_and_drawn() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 2.0)], true, now);
        assert_eq!(words(&done), ["begin 5"]);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        // Two of its pixels to one drawn: every other pixel is enough.
        assert!(matches!(&rest[..], [Do::Decode { picture: 1, png, reduction: 2 }] if *png == file), "{rest:?}");
        let at = [placement(5, (80, 80))];
        assert_eq!(pictures.drawn(HOST, &at, 9, CELL, now), [], "nothing for the first moments of the wait");

        let done = pictures.decoded(1, 6400, now);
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

        let done = pictures.named(HOST, vec![named(5, 1.0)], true, start);
        assert_eq!(pictures.due(HOST, start), Some(start + SHOWN_AFTER));
        let [Do::Call { asked: Some(begin), .. }] = done[..] else { panic!("{done:?}") };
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
            let Do::Call { call: Call::ImageChunk { offset, len, .. }, asked: Some(asked), .. } = call else {
                panic!("{call:?}")
            };
            let data = file[*offset as usize..][..*len as usize].to_vec();
            pictures.answered(HOST, *asked, CallResult::ImageChunk { data }, later)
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
        let done = pictures.named(HOST, vec![named(5, 1.0)], true, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 1"]);
        assert_eq!(words(&pictures.undecodable(1)), ["redraw"]);

        // The daemon said ninety across; the file says eighty.
        let done = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], true, now);
        let rest = serve(&mut pictures, done, (90, 80), &file, now);
        assert_eq!(words(&rest), ["redraw"], "nothing handed over to decode");
        let whats: Vec<PictureWhat> = pictures.drawn(HOST, &at, 9, CELL, now).into_iter().map(|p| p.what).collect();
        assert_eq!(whats, [PictureWhat::Unusable, PictureWhat::Unusable]);
    }

    /// A copy is as detailed as its picture is drawn, in halvings, and
    /// never past what Android draws: neither in pixels nor along a side.
    #[test]
    fn a_copy_is_reduced_to_what_is_drawn_and_to_what_a_phone_can_hold() {
        assert_eq!(reduction(800, 600, 1.0), 1);
        assert_eq!(reduction(800, 600, 0.3), 1, "drawn larger than it is: all of it");
        assert_eq!(reduction(800, 600, 1.9), 1, "not two to one yet");
        assert_eq!(reduction(3840, 2160, 3.7), 2);
        assert_eq!(reduction(3840, 2160, 4.0), 4);
        // Six thousand a side is thirty-six million pixels: half each way
        // brings it to nine, whatever is drawn.
        assert_eq!(reduction(6000, 6000, 1.0), 2);
        assert_eq!(reduction(16000, 16000, 1.0), 4);
        assert_eq!(reduction(4096, 4096, 1.0), 1, "sixteen million exactly is within");
        // A long page: few pixels, and a side no texture has.
        assert_eq!(reduction(1080, 15000, 1.0), 2);
        assert_eq!(reduction(8192, 100, 1.0), 1);
        assert_eq!(reduction(8193, 100, 1.0), 2);
    }

    /// Drawn larger than its copy was made for, a picture is asked for
    /// again; the copy held is drawn until the better one is there, and
    /// only then — after the screen is told — is it let go.
    #[test]
    fn a_picture_drawn_larger_comes_again_and_the_old_copy_stays_until_then() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 4.0)], true, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 4"]);
        pictures.decoded(1, 400, now);

        // Drawn smaller still: what is held is more than enough.
        assert!(pictures.named(HOST, vec![named(5, 8.0)], true, now).is_empty());
        // Drawn at two to one: a quarter of the pixels is too few.
        let done = pictures.named(HOST, vec![named(5, 2.0)], true, now);
        assert_eq!(words(&done), ["begin 5 again"]);
        assert_eq!(here(&pictures, now), Some(1), "the coarse copy, not a frame");
        assert_eq!(pictures.due(HOST, now), None, "and so no frame to wait for");

        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 2 by 2"]);
        assert_eq!(here(&pictures, now), Some(1));
        assert_eq!(words(&pictures.decoded(2, 1600, now)), ["redraw", "dropped 1"]);
        assert_eq!(here(&pictures, now), Some(2));
        assert!(pictures.named(HOST, vec![named(5, 2.0)], true, now).is_empty(), "and that is the end of it");
    }

    /// A picture drawn larger while its first copy is still being made is
    /// too coarse the moment the copy is there: asked for again then.
    #[test]
    fn drawn_larger_while_its_copy_is_made_it_is_asked_for_again_when_the_copy_is_there() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 4.0)], true, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 4"]);
        // The interface is still decoding; the program draws it larger.
        assert!(pictures.named(HOST, vec![named(5, 1.0)], true, now).is_empty(), "nothing to do yet");
        assert_eq!(words(&pictures.decoded(1, 400, now)), ["redraw", "begin 5 again"]);
    }

    /// Whatever becomes of the asking for a better copy — the phone cannot
    /// decode it at that size, the connection breaks, the picture is gone
    /// at the daemon — the copy held stays on the screen, and a failure is
    /// not tried again while the picture is named.
    #[test]
    fn a_better_copy_that_never_comes_leaves_the_one_held() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 4.0)], true, now);
        serve(&mut pictures, done, (80, 80), &file, now);
        pictures.decoded(1, 400, now);

        // No memory for the larger bitmap.
        let done = pictures.named(HOST, vec![named(5, 1.0)], true, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 2 by 1"]);
        assert!(pictures.undecodable(2).is_empty(), "nothing changes on the screen");
        assert_eq!(here(&pictures, now), Some(1));
        assert!(pictures.named(HOST, vec![named(5, 1.0)], true, now).is_empty(), "not asked a third time");

        // Named anew — scrolled away and back — it is another try; this
        // time the connection breaks under it.
        pictures.named(HOST, Vec::new(), true, now);
        let done = pictures.named(HOST, vec![named(5, 1.0)], true, now);
        assert_eq!(words(&done), ["begin 5 again"]);
        assert!(pictures.interrupted(HOST, now).is_empty());
        assert_eq!(here(&pictures, now), Some(1));
        // And over the next connection the daemon has it no more.
        let done = pictures.named(HOST, vec![named(5, 1.0)], true, now);
        let [Do::Call { asked: Some(begin), .. }] = done[..] else { panic!("{done:?}") };
        assert!(begin.better);
        assert!(pictures.answered(HOST, begin, CallResult::ImageGone, now).is_empty());
        assert_eq!(here(&pictures, now), Some(1));
    }

    /// A picture opened in the viewer is drawn from the copy the screens
    /// hold; zoomed closer than that copy, it is asked for again and the
    /// finer copy is the viewer's own — the screens keep theirs — and goes
    /// when the viewer closes.
    #[test]
    fn the_viewer_gets_a_finer_copy_of_its_own_and_lets_it_go_when_closed() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 4.0)], true, now);
        serve(&mut pictures, done, (80, 80), &file, now);
        pictures.decoded(1, 400, now);
        assert_eq!(pictures.viewed(), None);

        assert!(pictures.view(HOST, SESSION, 5, now).is_empty(), "nothing to ask: it is here");
        let drawn = |picture| ViewedWhat::Here { picture, width: 80, height: 80 };
        let at = |x: f32, y: f32, side: f32| Some(PictureRect { x, y, width: side, height: side });
        let viewing = |what, finer, at| {
            Some(ViewedPicture { host: HOST.to_string(), session: SESSION.0, image: 5, what, finer, at })
        };
        assert_eq!(pictures.viewed(), viewing(drawn(1), None, None));
        // Fitted to a viewer of twenty pixels a side it is no closer than
        // on its cells.
        assert!(pictures.view_resized((20.0, 20.0), now).is_empty());
        assert_eq!(pictures.viewed().and_then(|viewed| viewed.at), at(0.0, 0.0, 20.0));
        // Pinched to a pixel a pixel, around the middle.
        let done = pictures.view_moved(|view| view.zoomed(4.0, (10.0, 10.0)), now);
        assert_eq!(words(&done), ["begin 5 again"]);
        let zoomed = at(-30.0, -30.0, 80.0);
        assert_eq!(pictures.viewed(), viewing(drawn(1), Some(0.0), zoomed));
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 2 by 1"]);
        assert!(pictures.decoded(2, 25_600, now).is_empty(), "no screen draws anything else for it");
        assert_eq!(pictures.viewed(), viewing(drawn(2), None, zoomed));
        assert_eq!(here(&pictures, now), Some(1), "the screen draws its own copy still");

        assert_eq!(words(&pictures.view_closed(now)), ["dropped 2"]);
        assert_eq!(pictures.viewed(), None);
        assert_eq!(here(&pictures, now), Some(1));

        // Opened and zoomed again, it is asked for again: the asking
        // before is over, not remembered as an answer.
        pictures.view(HOST, SESSION, 5, now);
        assert_eq!(
            pictures.viewed().and_then(|viewed| viewed.at),
            at(0.0, 0.0, 20.0),
            "the viewer's size is the phone's"
        );
        let done = pictures.view_moved(|view| view.zoomed(4.0, (10.0, 10.0)), now);
        assert_eq!(words(&done), ["begin 5 again"]);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 3 by 1"]);
        pictures.decoded(3, 25_600, now);
        assert_eq!(pictures.viewed(), viewing(drawn(3), None, zoomed));
    }

    /// Every time a picture is drawn larger than its copy it comes again,
    /// not only the first: eight to one, four, one.
    #[test]
    fn a_picture_drawn_larger_and_larger_comes_again_each_time() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 8.0)], true, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 8"]);
        pictures.decoded(1, 100, now);
        for (copy, detail) in [(2, 4.0), (3, 1.0)] {
            let done = pictures.named(HOST, vec![named(5, detail)], true, now);
            assert_eq!(words(&done), ["begin 5 again"], "drawn at {detail} to one");
            let rest = serve(&mut pictures, done, (80, 80), &file, now);
            assert_eq!(words(&rest), [format!("decode {copy} by {detail}")]);
            assert_eq!(
                words(&pictures.decoded(copy, 1600, now)),
                ["redraw".to_string(), format!("dropped {}", copy - 1)]
            );
            assert_eq!(here(&pictures, now), Some(copy));
        }
        assert!(pictures.named(HOST, vec![named(5, 1.0)], true, now).is_empty());
    }

    /// The viewer's zoom is the viewer's copy alone: with its screen
    /// scrolled away, the picture does not come a second time for the
    /// screens that do not draw it.
    #[test]
    fn a_zoom_in_the_viewer_makes_no_second_copy_for_a_screen_scrolled_away() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 4.0)], true, now);
        serve(&mut pictures, done, (80, 80), &file, now);
        pictures.decoded(1, 400, now);
        pictures.view_resized((20.0, 20.0), now);
        pictures.view(HOST, SESSION, 5, now);
        assert!(pictures.named(HOST, Vec::new(), true, now).is_empty());

        let done = pictures.view_moved(|view| view.zoomed(4.0, (10.0, 10.0)), now);
        assert_eq!(words(&done), ["begin 5 again"]);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 2 by 1"]);
        assert!(pictures.decoded(2, 25_600, now).is_empty(), "and nothing more is asked");
        // Closed, the screens' copy is the one made for the screens.
        assert_eq!(words(&pictures.view_closed(now)), ["dropped 2"]);
        assert!(pictures.named(HOST, vec![named(5, 4.0)], true, now).is_empty());
        assert_eq!(here(&pictures, now), Some(1));
    }

    /// The viewer's own copy is the largest there is and in no budget:
    /// Android asking for memory takes it and nothing is asked in its
    /// place until the app is in front; the switch off takes the viewer
    /// with it.
    #[test]
    fn the_viewers_copy_goes_when_memory_is_asked_for_and_with_the_switch() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 4.0)], true, now);
        serve(&mut pictures, done, (80, 80), &file, now);
        pictures.decoded(1, 400, now);
        pictures.view(HOST, SESSION, 5, now);
        pictures.view_resized((20.0, 20.0), now);
        let zoom = |pictures: &mut Pictures, copy: u64| {
            let done = pictures.view_moved(|view| view.zoomed(4.0, (10.0, 10.0)), now);
            let rest = serve(pictures, done, (80, 80), &file, now);
            assert_eq!(words(&rest), [format!("decode {copy} by 1")]);
        };
        let what = |pictures: &Pictures| pictures.viewed().map(|viewed| viewed.what);
        let drawn = |picture| Some(ViewedWhat::Here { picture, width: 80, height: 80 });
        zoom(&mut pictures, 2);
        pictures.decoded(2, 25_600, now);

        assert_eq!(words(&pictures.trimmed(true, now)), ["dropped 2"]);
        assert_eq!(what(&pictures), drawn(1), "the screens' copy meanwhile");
        assert!(pictures.view_moved(|view| view.panned((1.0, 0.0)), now).is_empty(), "nothing asked while short");
        // In front again, the zoom it is at is asked for.
        let done = pictures.trimmed(false, now);
        assert_eq!(words(&done), ["begin 5 again"]);
        // Asked for memory while that copy is being made: not kept.
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 3 by 1"]);
        pictures.trimmed(true, now);
        assert_eq!(words(&pictures.decoded(3, 25_600, now)), ["dropped 3"]);
        let done = pictures.trimmed(false, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 4 by 1"]);
        pictures.decoded(4, 25_600, now);
        assert_eq!(what(&pictures), drawn(4));

        assert_eq!(words(&pictures.set_shown(false, now)), ["redraw", "dropped 1", "dropped 4"]);
        assert_eq!(pictures.viewed(), None, "no pictures, none to look at");
        pictures.view(HOST, SESSION, 5, now);
        assert_eq!(pictures.viewed(), None);
    }

    /// A picture opened while its host is out of touch waits for the
    /// link, as on a screen: on its way, not one that cannot be shown.
    #[test]
    fn a_picture_opened_out_of_touch_is_on_its_way() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let done = pictures.named(HOST, vec![named(5, 1.0)], true, now);
        assert_eq!(words(&done), ["begin 5"]);
        pictures.view(HOST, SESSION, 5, now);
        pictures.interrupted(HOST, now);
        pictures.named(HOST, vec![named(5, 1.0)], false, now);
        assert_eq!(pictures.viewed().map(|viewed| viewed.what), Some(ViewedWhat::Coming { part: None }));
        assert_eq!(words(&pictures.named(HOST, vec![named(5, 1.0)], true, now)), ["begin 5"]);
    }

    /// What is looked at is named for as long as it is: the screen may
    /// scroll it away and Android ask for memory, and it stays. A picture
    /// opened while still on its way shows how much of it came.
    #[test]
    fn a_picture_looked_at_is_kept_whatever_its_screen_does() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 1.0)], true, now);
        assert!(pictures.view(HOST, SESSION, 5, now).is_empty());
        assert_eq!(pictures.viewed().map(|viewed| viewed.what), Some(ViewedWhat::Coming { part: None }));
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 1"]);
        assert_eq!(pictures.viewed().map(|viewed| viewed.what), Some(ViewedWhat::Coming { part: Some(1.0) }));
        pictures.decoded(1, 25_600, now);
        let drawn = Some(ViewedWhat::Here { picture: 1, width: 80, height: 80 });
        assert_eq!(pictures.viewed().map(|viewed| viewed.what), drawn);

        assert!(pictures.named(HOST, Vec::new(), true, now).is_empty());
        assert!(pictures.trimmed(true, now).is_empty(), "named by the viewer");
        assert_eq!(pictures.viewed().map(|viewed| viewed.what), drawn);
        assert_eq!(words(&pictures.view_closed(now)), ["dropped 1"], "and by nobody now");
    }

    /// The switch off: what was on its way is cancelled, every copy is let
    /// go, and nothing is asked for or drawn. On again, the pictures named
    /// are asked for anew.
    #[test]
    fn the_switch_off_asks_for_nothing_draws_nothing_and_keeps_nothing() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let at = [placement(5, (80, 80)), placement(6, (80, 80))];
        let done = pictures.named(HOST, vec![named(5, 1.0)], true, now);
        serve(&mut pictures, done, (80, 80), &file, now);
        pictures.decoded(1, 25_600, now);
        let begun = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], true, now);
        assert_eq!(words(&begun), ["begin 6"]);

        assert_eq!(words(&pictures.set_shown(false, now)), ["redraw", "cancel 6", "dropped 1"]);
        assert_eq!(pictures.drawn(HOST, &at, 9, CELL, now), []);
        assert_eq!(pictures.due(HOST, now), None);

        let mut again = words(&pictures.set_shown(true, now));
        again.sort_unstable();
        assert_eq!(again, ["begin 5", "begin 6", "redraw"]);
    }

    /// A host out of touch names its pictures still: those held are on
    /// the screen, and stay whatever they weigh — the budget is for what
    /// no screen names. Nothing is asked until its link serves again.
    #[test]
    fn a_host_out_of_touch_keeps_the_pictures_on_its_screen() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], true, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        assert_eq!(words(&rest), ["decode 1 by 1", "decode 2 by 1"]);
        // Each of them weighs most of what may be kept unnamed.
        pictures.decoded(1, 40 << 20, now);
        pictures.decoded(2, 40 << 20, now);

        assert!(pictures.interrupted(HOST, now).is_empty(), "nothing is let go");
        // The host's thread says the same pictures, and that it cannot ask.
        let named_now = vec![named(5, 1.0), named(6, 1.0), named(7, 1.0)];
        assert!(pictures.named(HOST, named_now.clone(), false, now).is_empty(), "seven waits for the link");
        assert_eq!(here(&pictures, now), Some(1));
        assert_eq!(words(&pictures.named(HOST, named_now, true, now)), ["begin 7"]);
    }

    /// Android wants memory back: the copies no screen names go at once,
    /// those named stay; in front again, the phone keeps some as before.
    #[test]
    fn asked_for_memory_the_phone_keeps_only_what_its_screens_name() {
        let mut pictures = Pictures::new(true);
        let now = Instant::now();
        let file = png(80, 80, 100);
        let done = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], true, now);
        serve(&mut pictures, done, (80, 80), &file, now);
        pictures.decoded(1, 1000, now);
        pictures.decoded(2, 1000, now);
        // Six is scrolled out of what the phone holds.
        assert!(pictures.named(HOST, vec![named(5, 1.0)], true, now).is_empty(), "kept: it may come back");

        assert_eq!(words(&pictures.trimmed(true, now)), ["dropped 2"]);
        assert_eq!(here(&pictures, now), Some(1));
        assert!(pictures.trimmed(false, now).is_empty());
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
        let done = pictures.named(HOST, vec![named(5, 1.0), named(6, 1.0)], true, now);
        let rest = serve(&mut pictures, done, (80, 80), &file, now);
        let [Do::Decode { picture: first, .. }, Do::Decode { picture: second, .. }] = rest[..] else {
            panic!("{rest:?}")
        };
        pictures.decoded(first, 25_600, now);

        assert!(pictures.interrupted(HOST, now).is_empty());
        assert!(pictures.connected(HOST, "first", now).is_empty(), "the same daemon: what is held stays");
        assert!(pictures.interrupted(HOST, now).is_empty());
        assert_eq!(words(&pictures.connected(HOST, "second", now)), [format!("dropped {first}")]);
        assert_eq!(words(&pictures.decoded(second, 25_600, now)), [format!("dropped {second}")]);
    }

    #[test]
    fn a_png_says_its_size_in_its_first_chunk() {
        assert_eq!(png_size(&png(640, 480, 0)), Some((640, 480)));
        assert_eq!(png_size(b"GIF89a"), None);
        assert_eq!(png_size(&png(640, 480, 0)[..20]), None, "cut short");
    }
}
