//! The pictures of a session as PNG, for the clients that are not on the
//! daemon's machine: made once a picture, whoever asks and however
//! many, and kept while the screen still has the picture.
//!
//! A client here is sent the engine's own bytes and none of this is used.
//! Over `ssh` or to a phone a screenshot would be megabytes of raw pixels;
//! PNG with its fastest compression makes it several times smaller for
//! tens of milliseconds of work — done on one of a few threads the daemon
//! keeps for it ([`Encoders`]), since the connection that asked has
//! keystrokes to carry meanwhile, and outside the engine's lock, which is
//! held only to copy the pixels out.
//!
//! A PNG kept here is a convenience and never a fact about the picture:
//! whether a picture is gone is the engine's to say ([`Missing`]).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
};

use molf_session::{ImageInfo, PixelFormat};

/// A picture as a PNG file, and what it is a picture of.
pub struct Png {
    pub info: ImageInfo,
    pub bytes: Vec<u8>,
}

/// Why there is nothing to send of a picture. The two are told apart all
/// the way to the client, because it does different things about them: a
/// picture that is gone it stops waiting for until the screen names it
/// anew, and one that could not be made ready is there and cannot be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The screen on view has no such picture: the engine said so. Nothing
    /// else is ever "gone" — not a PNG that is not kept, not one that
    /// could not be made.
    Gone,
    /// The picture is there, and this is why it cannot be sent.
    Failed(&'static str),
}

/// Told the PNG, or why there is none.
type Waiter = Box<dyn FnOnce(Result<Arc<Png>, Missing>) + Send>;

enum Made {
    /// A thread is at it, or will be; these wait for it, each for the
    /// client it is named with. With nobody left waiting the making is
    /// off: its turn in the queue comes to nothing.
    Making(Vec<(u64, Waiter)>),
    Done(Arc<Png>),
}

/// How many pictures are encoded at once in the whole daemon. A screenful
/// of thumbnails names hundreds of pictures in one breath, and a thread
/// each was hundreds of threads; two keep one large picture from holding
/// up every small one behind it, and leave the cores to the terminals.
const WORKERS: usize = 2;

type Job = Box<dyn FnOnce() + Send>;

/// The daemon's few threads that encode pictures, started with the first
/// picture asked for and fed from one queue. A job waiting in it holds no
/// pixels: it reads them when its turn comes.
#[derive(Default)]
pub struct Encoders {
    queue: Mutex<Option<Sender<Job>>>,
}

impl Encoders {
    /// Queues `job`. An error when not one thread could be started to run
    /// it: the job is handed back, for its owner to say so.
    fn run(&self, job: Job) -> Result<(), Job> {
        let mut queue = self.queue.lock().unwrap();
        if queue.is_none() {
            let (jobs, taken) = channel::<Job>();
            let taken = Arc::new(Mutex::new(taken));
            let started = (0..WORKERS)
                .filter(|_| {
                    let taken = taken.clone();
                    let spawned = std::thread::Builder::new().name("encode-png".into()).spawn(move || work(&taken));
                    spawned.inspect_err(|error| tracing::warn!("no thread to encode pictures on: {error}")).is_ok()
                })
                .count();
            if started == 0 {
                return Err(job);
            }
            *queue = Some(jobs);
        }
        // The workers live as long as the sender does, so a send that
        // fails has no worker left to take it.
        queue.as_ref().expect("set above").send(job).map_err(|unsent| unsent.0)
    }
}

/// One worker: jobs off the queue until the daemon lets go of it. The lock
/// is held to take a job, never to run one.
fn work(taken: &Mutex<Receiver<Job>>) {
    loop {
        let job = taken.lock().unwrap().recv();
        match job {
            // A job answers for its own panics; this is for what it calls
            // once it has — a waiter's code — so that the thread, one of
            // few, outlives it. `contained`, since in the daemon a bare
            // `catch_unwind` is never reached (`abort_on_panic`).
            Ok(job) => drop(molf_session::contained(job)),
            Err(_) => return,
        }
    }
}

/// One session's pictures as PNG, by the picture's key.
#[derive(Default)]
pub struct Encoded {
    made: Mutex<HashMap<u64, Made>>,
}

impl Encoded {
    /// The PNG of picture `key`, to `then`, for client `who` — now, when it
    /// is kept, or when it has been made. `pixels` reads the picture out of the engine —
    /// `None` when the engine has none such — and is called for the first
    /// to ask only, on the thread that encodes: whoever asks while it is
    /// being made waits for the same one. Asked for again after it was
    /// dropped ([`Encoded::keep`]), it is made again: that the PNG is not
    /// here says nothing of the picture.
    pub fn get(
        self: &Arc<Self>,
        (key, who): (u64, u64),
        encoders: &Encoders,
        pixels: impl FnOnce() -> Option<(ImageInfo, Vec<u8>)> + Send + 'static,
        then: impl FnOnce(Result<Arc<Png>, Missing>) + Send + 'static,
    ) {
        {
            let mut made = self.made.lock().unwrap();
            match made.get_mut(&key) {
                Some(Made::Done(png)) => {
                    let png = png.clone();
                    drop(made);
                    return then(Ok(png));
                }
                Some(Made::Making(waiters)) => return waiters.push((who, Box::new(then))),
                // Taken in the one lock that asked whether anybody had:
                // two who ask at once make one.
                None => made.insert(key, Made::Making(vec![(who, Box::new(then))])),
            };
        }
        let store = self.clone();
        let job: Job = Box::new(move || {
            // Its turn has come. Everyone who asked may have given it up
            // meanwhile (`abandon`), and then there is nothing to make —
            // or it was made by an earlier turn, asked for twice.
            if !matches!(store.made.lock().unwrap().get(&key), Some(Made::Making(_))) {
                return;
            }
            let make = move || {
                let (info, pixels) = pixels().ok_or(Missing::Gone)?;
                let started = std::time::Instant::now();
                let png = encode(info, &pixels);
                tracing::debug!(
                    picture = key,
                    pixels = pixels.len(),
                    png = png.as_ref().map_or(0, |png| png.len()),
                    elapsed = ?started.elapsed(),
                    "picture encoded"
                );
                png.map(|bytes| Arc::new(Png { info, bytes })).ok_or(Missing::Failed("not encoded"))
            };
            // Whoever waits is answered whatever becomes of the making: a
            // panic in it — the encoder's, on pixels a program chose —
            // left the picture "being made" for ever, and everyone who
            // asked for it without an answer. `contained` is what lets the
            // daemon, which ends on any other panic, get as far as the
            // answer.
            let made = molf_session::contained(make).unwrap_or_else(|| {
                tracing::error!(picture = key, "encoding a picture panicked");
                Err(Missing::Failed("the encoder failed"))
            });
            store.finish(key, made);
        });
        if encoders.run(job).is_err() {
            self.finish(key, Err(Missing::Failed("no thread to encode it on")));
        }
    }

    /// The making of `key` is over: whoever waited is told, and a PNG that
    /// came of it is kept.
    fn finish(&self, key: u64, png: Result<Arc<Png>, Missing>) {
        let waiters = {
            let mut made = self.made.lock().unwrap();
            let Some(Made::Making(_)) = made.get(&key) else { return };
            let waiters = match &png {
                Ok(png) => made.insert(key, Made::Done(png.clone())),
                Err(_) => made.remove(&key),
            };
            match waiters {
                Some(Made::Making(waiters)) => waiters,
                _ => Vec::new(),
            }
        };
        // Not under the lock: a waiter queues an answer, and may be
        // anybody's code.
        for (_, waiter) in waiters {
            waiter(png.clone());
        }
    }

    /// Client `who` no longer wants picture `key` — or, with no key, any
    /// picture: it cancelled, or its connection ended. Whatever it waited
    /// for is answered "failed", and a picture nobody else waits for is
    /// not made when its turn comes: a screenful of thumbnails scrolled
    /// past is not encoded ahead of the one stopped at. One being made at
    /// this moment is finished, and with nobody to give it to, not kept.
    pub fn abandon(&self, key: Option<u64>, who: u64) {
        let mut left = Vec::new();
        {
            let mut made = self.made.lock().unwrap();
            made.retain(|picture, made| {
                let Made::Making(waiters) = made else { return true };
                if key.is_some_and(|key| key != *picture) {
                    return true;
                }
                let (theirs, others): (Vec<_>, Vec<_>) =
                    std::mem::take(waiters).into_iter().partition(|(waiter, _)| *waiter == who);
                left.extend(theirs);
                *waiters = others;
                !waiters.is_empty()
            });
        }
        for (_, waiter) in left {
            waiter(Err(Missing::Failed("no longer asked for")));
        }
    }

    /// The screen has these pictures now: the PNG of any other is dropped.
    /// Only what is made — one being made is left to finish and is dropped
    /// by a later call, since the list may be older than the asking that
    /// began it, and its waiters are owed the engine's word, not this
    /// list's. A picture that comes back — the other screen's, when a
    /// full-screen program leaves — is made again if anybody asks.
    pub fn keep(&self, live: &[u64]) {
        let mut made = self.made.lock().unwrap();
        made.retain(|key, made| matches!(made, Made::Making(_)) || live.contains(key));
    }
}

/// PNG of the pixels as the engine keeps them, in the same layout: nothing
/// is converted, only packed. `None` when the encoder refuses — pixels
/// that are not `info`'s, which the engine does not hand out.
fn encode(info: ImageInfo, pixels: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, info.width, info.height);
    encoder.set_color(match info.format {
        PixelFormat::Rgb => png::ColorType::Rgb,
        PixelFormat::Rgba => png::ColorType::Rgba,
        PixelFormat::Gray => png::ColorType::Grayscale,
        PixelFormat::GrayAlpha => png::ColorType::GrayscaleAlpha,
    });
    encoder.set_depth(png::BitDepth::Eight);
    // The link is what is slow, not this machine — but the person waits
    // for both, and the fast mode already takes a screenshot down several
    // times.
    encoder.set_compression(png::Compression::Fast);
    let written = encoder.write_header().and_then(|mut writer| writer.write_image_data(pixels));
    match written {
        Ok(()) => Some(out),
        Err(error) => {
            tracing::warn!(width = info.width, height = info.height, "a picture could not be encoded: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    const INFO: ImageInfo = ImageInfo { width: 2, height: 2, format: PixelFormat::Rgba };

    fn pixels() -> Vec<u8> {
        (0..16).collect()
    }

    type Answer = Receiver<Result<Arc<Png>, Missing>>;

    /// The client that asks, where it does not matter which.
    const ME: u64 = 1;

    /// Asks for the PNG of `key`, of an engine that has the picture or has
    /// not; the answer comes through the channel.
    fn ask(store: &Arc<Encoded>, encoders: &Encoders, key: u64, there: bool) -> Answer {
        let (said, hears) = channel();
        store.get((key, ME), encoders, move || there.then(|| (INFO, pixels())), move |png| drop(said.send(png)));
        hears
    }

    fn decode(png: &[u8]) -> (png::ColorType, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut out = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut out).unwrap();
        (frame.color_type, out)
    }

    #[test]
    fn a_picture_is_encoded_once_and_kept() {
        let (store, encoders) = (Arc::new(Encoded::default()), Encoders::default());
        let png = ask(&store, &encoders, 7, true).recv().unwrap().expect("a png");
        assert_eq!(decode(&png.bytes), (png::ColorType::Rgba, pixels()), "the same pixels, packed");
        // Asked again: the same one, and the engine is not read.
        let again = ask(&store, &encoders, 7, false).recv().unwrap().expect("kept");
        assert!(Arc::ptr_eq(&png, &again));
    }

    #[test]
    fn every_layout_the_engine_keeps_is_packed_as_it_is() {
        for (format, color, each) in [
            (PixelFormat::Rgb, png::ColorType::Rgb, 3),
            (PixelFormat::Gray, png::ColorType::Grayscale, 1),
            (PixelFormat::GrayAlpha, png::ColorType::GrayscaleAlpha, 2),
        ] {
            let pixels: Vec<u8> = (0..4 * each).collect();
            let png = encode(ImageInfo { width: 2, height: 2, format }, &pixels).unwrap();
            assert_eq!(decode(&png), (color, pixels));
        }
        assert!(encode(INFO, &[1, 2, 3]).is_none(), "not this picture's pixels");
    }

    /// A PNG the screen no longer has is dropped — and that is all it
    /// means: asked for while the engine has the picture, it is made again.
    /// Only the engine's own "no" is "gone", and it is not remembered.
    #[test]
    fn a_dropped_png_is_made_again_and_only_the_engine_says_gone() {
        let (store, encoders) = (Arc::new(Encoded::default()), Encoders::default());
        let first = ask(&store, &encoders, 1, true).recv().unwrap().expect("a png");
        // A full-screen program came and went: for a frame the screen had
        // no such picture.
        store.keep(&[]);
        let again = ask(&store, &encoders, 1, true).recv().unwrap().expect("made again, not gone");
        assert_eq!(again.bytes, first.bytes, "the same bytes: a client half way through goes on");

        assert_eq!(ask(&store, &encoders, 5, false).recv().unwrap().err(), Some(Missing::Gone));
        assert!(ask(&store, &encoders, 5, true).recv().unwrap().is_ok());
    }

    /// A list of the screen's pictures taken before a picture was asked
    /// for must not cancel its making: whoever waits is answered by the
    /// engine, which has it.
    #[test]
    fn a_picture_being_made_is_not_dropped_by_an_older_list() {
        let (store, encoders) = (Arc::new(Encoded::default()), Encoders::default());
        let (go, wait) = channel::<()>();
        let (said, hears) = channel();
        store.get(
            (9, ME),
            &encoders,
            move || {
                wait.recv().unwrap();
                Some((INFO, pixels()))
            },
            move |png| drop(said.send(png)),
        );
        store.keep(&[]);
        go.send(()).unwrap();
        assert!(hears.recv().unwrap().is_ok(), "made, and its waiter told so");
        store.keep(&[]);
        assert!(ask(&store, &encoders, 9, false).recv().unwrap().is_err(), "and dropped by the next list");
    }

    /// A making that panics answers "failed" — to everyone who waited —
    /// and takes no thread with it: there are few, and the next picture
    /// needs one.
    #[test]
    fn a_making_that_panics_is_answered_and_the_threads_live() {
        let (store, encoders) = (Arc::new(Encoded::default()), Encoders::default());
        // More of them than there are threads.
        let answers: Vec<Answer> = (0..2 * WORKERS as u64 + 1)
            .map(|key| {
                let (said, hears) = channel();
                let read =
                    || -> Option<(ImageInfo, Vec<u8>)> { panic!("a test's own panic, in the making of a picture") };
                store.get((key, ME), &encoders, read, move |png| drop(said.send(png)));
                hears
            })
            .collect();
        for answer in answers {
            let answered = answer.recv_timeout(std::time::Duration::from_secs(10)).expect("an answer");
            assert_eq!(answered.err(), Some(Missing::Failed("the encoder failed")));
        }
        assert!(ask(&store, &encoders, 100, true).recv().unwrap().is_ok(), "the threads are there for the next");
        assert!(ask(&store, &encoders, 0, true).recv().unwrap().is_ok(), "and a failure is not kept");
    }

    /// However many pictures are asked for at once, they are encoded on
    /// the same few threads, and every one of them is answered.
    #[test]
    fn many_pictures_at_once_share_a_few_threads() {
        let (store, encoders) = (Arc::new(Encoded::default()), Encoders::default());
        let threads = Arc::new(Mutex::new(std::collections::HashSet::new()));
        let answers: Vec<Answer> = (0..200)
            .map(|key| {
                let (said, hears) = channel();
                let threads = threads.clone();
                let read = move || {
                    threads.lock().unwrap().insert(std::thread::current().id());
                    Some((INFO, pixels()))
                };
                store.get((key, ME), &encoders, read, move |png| drop(said.send(png)));
                hears
            })
            .collect();
        assert!(answers.iter().all(|answer| answer.recv().unwrap().is_ok()));
        let threads = threads.lock().unwrap().len();
        assert!((1..=WORKERS).contains(&threads), "{threads} threads for two hundred pictures");
    }

    /// A picture a client began and gave up before its turn came is not
    /// made: both threads busy, three more queued — one this client's
    /// alone, one another client waits for too, one somebody else's — and
    /// the client cancels. Its own answers are failures; the engine is
    /// never read for the picture nobody else wants; the others are made.
    #[test]
    fn a_picture_given_up_before_its_turn_is_not_made() {
        let (store, encoders) = (Arc::new(Encoded::default()), Encoders::default());
        let (go, wait) = channel::<()>();
        let wait = Arc::new(Mutex::new(wait));
        let busy: Vec<Answer> = (0..WORKERS as u64)
            .map(|key| {
                let (said, hears) = channel();
                let wait = wait.clone();
                let read = move || {
                    wait.lock().unwrap().recv().unwrap();
                    Some((INFO, pixels()))
                };
                store.get((100 + key, 9), &encoders, read, move |png| drop(said.send(png)));
                hears
            })
            .collect();
        let read = Arc::new(Mutex::new(Vec::new()));
        let queued = |key: u64, who: u64| {
            let (said, hears) = channel();
            let read = read.clone();
            let pixels = move || {
                read.lock().unwrap().push(key);
                Some((INFO, pixels()))
            };
            store.get((key, who), &encoders, pixels, move |png| drop(said.send(png)));
            hears
        };
        let (mine, shared_mine, shared_theirs, theirs) = (queued(1, ME), queued(2, ME), queued(2, 2), queued(3, 2));

        store.abandon(Some(1), ME);
        store.abandon(Some(2), ME);
        let failed = Some(Missing::Failed("no longer asked for"));
        assert_eq!(mine.recv().unwrap().err(), failed);
        assert_eq!(shared_mine.recv().unwrap().err(), failed);

        for _ in 0..WORKERS {
            go.send(()).unwrap();
        }
        assert!(busy.iter().all(|answer| answer.recv().unwrap().is_ok()));
        assert!(shared_theirs.recv().unwrap().is_ok(), "somebody else still waits for it");
        assert!(theirs.recv().unwrap().is_ok());
        let mut read = read.lock().unwrap().clone();
        read.sort_unstable();
        assert_eq!(read, [2, 3], "the one nobody waits for was never read out of the engine");

        // A connection that ends gives up all it asked for at once: what
        // waits its turn, and what is being made this moment — whose
        // result, with nobody to give it to, is not kept.
        let (go, wait) = channel::<()>();
        let wait = Arc::new(Mutex::new(wait));
        let being_made: Vec<Answer> = (0..WORKERS as u64)
            .map(|key| {
                let (said, hears) = channel();
                let wait = wait.clone();
                let read = move || {
                    wait.lock().unwrap().recv().unwrap();
                    Some((INFO, pixels()))
                };
                store.get((200 + key, ME), &encoders, read, move |png| drop(said.send(png)));
                hears
            })
            .collect();
        let waiting = [queued(10, ME), queued(11, ME)];
        store.abandon(None, ME);
        for answer in waiting.iter().chain(&being_made) {
            assert_eq!(answer.recv().unwrap().err(), failed);
        }
        for _ in 0..WORKERS {
            go.send(()).unwrap();
        }
        assert!(ask(&store, &encoders, 10, true).recv().unwrap().is_ok(), "asked again, made");
    }
}
