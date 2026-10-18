//! Reading what an agent wrote to its transcript since the last look
//! (D291). A look every quarter second while somebody shows the chat, and
//! none otherwise: no file watcher, which would be one more thing per
//! platform for a file that only grows at the end.

use std::{
    io::{Read as _, Seek, SeekFrom},
    sync::Arc,
};

use super::{FIRST_READ, ReadFrom};
use crate::hub::Hub;

/// At most this much per read; a long transcript's first read is a few.
pub const CHUNK: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// New bytes from `at` on.
    Bytes { at: u64, bytes: Vec<u8> },
    /// The file is shorter than what was read of it: written anew.
    Shrunk,
    /// No file yet: Claude Code writes it with the first message.
    Missing,
    /// Nothing new.
    Nothing,
}

pub fn read(from: &ReadFrom) -> Read {
    let Ok(mut file) = std::fs::File::open(&from.transcript) else { return Read::Missing };
    let Ok(len) = file.metadata().map(|meta| meta.len()) else { return Read::Missing };
    let at = match from.offset {
        Some(offset) if offset > len => return Read::Shrunk,
        Some(offset) => offset,
        // The first read takes the end of a long conversation.
        None => len.saturating_sub(FIRST_READ),
    };
    if at == len {
        // An empty file read for the first time has nothing either; the
        // next look starts from 0 because `take` was never called.
        return Read::Nothing;
    }
    let want = ((len - at) as usize).min(CHUNK);
    let mut bytes = vec![0; want];
    let read = file.seek(SeekFrom::Start(at)).and_then(|_| {
        let mut filled = 0;
        while filled < want {
            match file.read(&mut bytes[filled..])? {
                0 => break,
                n => filled += n,
            }
        }
        Ok(filled)
    });
    match read {
        Ok(0) | Err(_) => Read::Nothing,
        Ok(filled) => {
            bytes.truncate(filled);
            Read::Bytes { at, bytes }
        }
    }
}

/// The tail's thread: a look while somebody watches, a sleep until
/// somebody does.
pub fn run(hub: Arc<Hub>) {
    let mut due = None;
    loop {
        hub.wait_for_chat(due);
        let watching = hub.chat_tail_once();
        due = watching.then(|| std::time::Instant::now() + crate::hub::chat::TAIL_EVERY);
    }
}
