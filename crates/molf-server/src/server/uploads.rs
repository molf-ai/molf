//! What a connection is being sent in pieces: a file for a session, to
//! disk (`files`), or a recording for the speech service, into memory
//! (`voice`). The pieces are taken here, on the connection's own thread — a
//! few kilobytes to disk is shorter than a screen — and the answers are
//! what the sender paces the next ones by.

use std::sync::atomic::{AtomicU64, Ordering};

use molf_proto::CallError;

use super::Connection;

/// The number of the next upload. One count for every connection of this
/// process, not one each: a client that lost its connection and made
/// another may still send a cancel, or a call for a recording's text, for
/// an upload of the old one — and a number that began again at one would
/// name whatever the new connection is sending. A stale number names
/// nothing.
pub(super) fn next_upload() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What a connection is being sent in pieces.
pub(super) enum Incoming {
    File(crate::files::Upload),
    Audio(Recording),
}

/// A recording on its way: its pieces in order, in memory — it is on a
/// disk for nobody, and the service takes it whole.
pub(super) struct Recording {
    size: usize,
    bytes: Vec<u8>,
}

impl Recording {
    /// One of `size` bytes, none of them here yet. Nothing is reserved:
    /// what is held is what was sent, never what was said.
    pub(super) fn of(size: usize) -> Self {
        Self { size, bytes: Vec::new() }
    }

    /// The next piece: where the last one ended, and within the size said
    /// at the start, as a file's (`files::Upload::write`).
    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        if offset != self.bytes.len() as u64 {
            return Err(format!("a piece at {offset}, where {} was expected", self.bytes.len()));
        }
        if self.bytes.len() + data.len() > self.size {
            return Err(format!("more than the {} bytes announced", self.size));
        }
        self.bytes.extend_from_slice(data);
        Ok(())
    }

    /// All of it, once all of it came.
    pub(super) fn finish(self) -> Result<Vec<u8>, String> {
        if self.bytes.len() != self.size {
            return Err(format!("{} of {} bytes came", self.bytes.len(), self.size));
        }
        Ok(self.bytes)
    }
}

impl Connection {
    /// A piece that cannot be written ends the upload: whatever comes after
    /// it would be a file with a hole.
    pub(super) fn file_chunk(&mut self, file: u64, offset: u64, data: &[u8]) -> Result<(), CallError> {
        let written = match self.uploads.get_mut(&file).ok_or_else(no_upload)? {
            Incoming::File(upload) => upload.write(offset, data),
            Incoming::Audio(recording) => recording.write(offset, data),
        };
        if written.is_err() {
            self.uploads.remove(&file);
        }
        written.map_err(CallError::failed)
    }
}

/// An upload this connection never began, or one already over.
pub(super) fn no_upload() -> CallError {
    CallError::failed("no such upload")
}
