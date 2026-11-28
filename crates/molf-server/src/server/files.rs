//! Files sent into sessions (D315): an upload in pieces, on the connection
//! that sends it. The pieces are written here, on the connection's own
//! thread — a few kilobytes to disk is shorter than a screen — and the
//! answers are what the sender paces the next ones by (D359). A recording
//! for the speech service comes the same way, into memory (`voice`).

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use molf_proto::{CallError, CallResult, WirePath};

use super::{Connection, voice::Recording};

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

impl Connection {
    pub(super) fn file_begin(&mut self, name: &str, size: u64) -> CallResult {
        let folder = self.hub.files();
        folder.sweep(SystemTime::now());
        match folder.begin(name, size) {
            Ok(upload) => {
                let file = next_upload();
                let path = WirePath::from(upload.path());
                tracing::debug!(file, size, path = %upload.path().display(), "file upload begun");
                self.uploads.insert(file, Incoming::File(upload));
                CallResult::FileBegun { file, path }
            }
            Err(error) => CallResult::Error(CallError::failed(format!("no file for the upload: {error}"))),
        }
    }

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

    pub(super) fn file_end(&mut self, file: u64) -> Result<(), CallError> {
        // A recording ends in `Transcribe`: ended as a file, it is gone.
        let Incoming::File(upload) = self.uploads.remove(&file).ok_or_else(no_upload)? else {
            return Err(CallError::failed("not a file"));
        };
        let path = upload.finish().map_err(CallError::failed)?;
        tracing::debug!(file, path = %path.display(), "file upload done");
        Ok(())
    }
}

/// An upload this connection never began, or one already over.
pub(super) fn no_upload() -> CallError {
    CallError::failed("no such upload")
}
