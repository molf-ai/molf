//! Compressing the history nobody reads (DM11).
//!
//! The engine can compress its cold scrollback pages — LZ4 per page, the
//! physical memory handed back to the kernel — but keeps no timer of its own:
//! the one who holds the terminal says when. A full history of 10 000 lines
//! at 120 columns goes from 10.4 MiB to 1.9 MiB in 27 steps of at most
//! 130 µs (research/perf). Without this every session paid the full 10 MiB
//! for as long as it lived.
//!
//! The wait is Ghostty's own (its renderer thread, `src/renderer/Thread.zig`):
//! a session is compressed once its activity token has held still for
//! [`IDLE`], one bounded step at a time under the terminal's lock, and the
//! work stops the moment the session is touched again. The token moves when
//! the history grows, the viewport moves or the terminal is resized — a
//! spinner redrawing the screen does not move it, so a busy agent that
//! prints nothing new is not a reason to wait. Reading pages back without
//! moving the viewport (a search that finds its match on screen, a copy)
//! does not move it either; those calls restart the wait themselves. Asleep
//! when nothing changes: output and calls that read the history wake it.

use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use molf_proto::SessionId;
use molf_session::Compression;

use crate::hub::Hub;

/// How long the history must hold still before it is compressed: Ghostty's
/// own delay. Shorter compresses pages that are about to be read back;
/// longer keeps memory that nobody looks at.
pub const IDLE: Duration = Duration::from_millis(250);

/// Where one session's history stands.
struct Track {
    /// Which process: a restarted session starts over.
    process: usize,
    token: u64,
    since: Instant,
    done: bool,
}

pub fn run(hub: Arc<Hub>) {
    let mut tracks: HashMap<SessionId, Track> = HashMap::new();
    let mut due = None;
    loop {
        hub.wait_for_compress(due);
        due = None;
        let entries = hub.entries();
        tracks.retain(|id, _| entries.iter().any(|entry| entry.id == *id));
        for entry in &entries {
            let touched = entry.history_touched.swap(false, Ordering::AcqRel);
            let read = entry.history_read.swap(false, Ordering::AcqRel);
            let waiting = tracks.get(&entry.id).is_some_and(|track| !track.done);
            if !touched && !read && !waiting {
                continue;
            }
            let Some(session) = entry.live() else { continue };
            let now = Instant::now();
            let process = Arc::as_ptr(&session) as usize;
            let token = session.compression_activity();
            let track = tracks.entry(entry.id).or_insert(Track { process, token, since: now, done: false });
            if read || track.process != process || track.token != token {
                *track = Track { process, token, since: now, done: false };
            }
            if track.done {
                continue;
            }
            let ready = track.since + IDLE;
            if now < ready {
                due = Some(due.map_or(ready, |due: Instant| due.min(ready)));
                continue;
            }
            loop {
                match session.compress_step() {
                    // Touched meanwhile: not idle any more. The touch has
                    // raised the signal, and the next pass starts the wait over.
                    Compression::Pending
                        if entry.history_touched.load(Ordering::Acquire)
                            || entry.history_read.load(Ordering::Acquire) =>
                    {
                        break;
                    }
                    Compression::Pending => {}
                    // Compressing leaves the token alone: until it moves,
                    // there is nothing new to compress.
                    Compression::Complete | Compression::Unsupported => {
                        track.done = true;
                        break;
                    }
                }
            }
        }
    }
}
