//! `Upload` (D364): a file for a session's program, a piece per call. The
//! pieces are written on the connection's own thread, in the order they
//! came: a piece is at most a megabyte, written in about a millisecond, and
//! a thread per piece would only let them overtake each other.

use molf_proto::{CallError, CallResult, ErrorCode, RefusedReason, Upload};

use super::Connection;

/// Files one connection may have begun and not finished: a few pictures
/// pasted at once, not a disk filled by a client that never ends one.
const OPEN: usize = 8;

impl Connection {
    pub(super) fn upload(&mut self, piece: Upload) -> CallResult {
        let Upload { session, upload, name, size, offset, bytes } = piece;
        if offset == 0 {
            // A first piece, or a file begun again from its start.
            self.uploads.remove(&upload);
            if self.uploads.len() >= OPEN {
                return CallResult::Error(CallError::refused(RefusedReason::Busy));
            }
            if let Err(error) = self.hub.find(session) {
                return CallResult::Error(error);
            }
            match self.hub.uploads.begin(session, &name, size, &bytes) {
                Ok(partial) => {
                    self.uploads.insert(upload, partial);
                }
                Err(error) => return CallResult::Error(error),
            }
        }
        let Some(partial) = self.uploads.get_mut(&upload) else {
            return CallResult::Error(CallError::new(ErrorCode::Stale));
        };
        if partial.session != session || partial.size != size {
            self.uploads.remove(&upload);
            return CallResult::Error(CallError::new(ErrorCode::Stale));
        }
        match partial.write(offset, &bytes) {
            Ok(None) => CallResult::Ok,
            Ok(Some(path)) => {
                self.uploads.remove(&upload);
                tracing::debug!(session = session.0, size, path = %path.display(), "uploaded");
                CallResult::Uploaded { path: path.into() }
            }
            Err(error) => {
                // Removed with what it had: the client begins it again or
                // tells the person.
                self.uploads.remove(&upload);
                CallResult::Error(error)
            }
        }
    }
}
