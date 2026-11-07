//! Files sent into sessions (D315): an upload in pieces, on the connection
//! that sends it. The pieces are written here, on the connection's own
//! thread — a quarter of a megabyte to disk is shorter than a screen — and
//! each answer is what lets the sender put the next one on the wire.

use std::time::SystemTime;

use molf_proto::{CallError, CallResult, RefusedReason, WirePath};

use super::Connection;

impl Connection {
    pub(super) fn file_begin(&mut self, name: &str, size: u64) -> CallResult {
        // Read now: a host switched off in daemon.json takes nothing more,
        // from a client that heard it or not.
        if !self.hub.config().files {
            return CallResult::Error(CallError::refused(RefusedReason::FilesDisabled));
        }
        let folder = self.hub.files();
        folder.sweep(SystemTime::now());
        match folder.begin(name, size) {
            Ok(upload) => {
                let file = self.next_upload;
                self.next_upload += 1;
                let path = WirePath::from(upload.path());
                tracing::debug!(file, size, path = %upload.path().display(), "file upload begun");
                self.uploads.insert(file, upload);
                CallResult::FileBegun { file, path }
            }
            Err(error) => CallResult::Error(CallError::failed(format!("no file for the upload: {error}"))),
        }
    }

    /// A piece that cannot be written ends the upload: whatever comes after
    /// it would be a file with a hole.
    pub(super) fn file_chunk(&mut self, file: u64, offset: u64, data: &[u8]) -> Result<(), CallError> {
        let upload = self.uploads.get_mut(&file).ok_or_else(no_upload)?;
        let written = upload.write(offset, data);
        if written.is_err() {
            self.uploads.remove(&file);
        }
        written.map_err(CallError::failed)
    }

    pub(super) fn file_end(&mut self, file: u64) -> Result<(), CallError> {
        let upload = self.uploads.remove(&file).ok_or_else(no_upload)?;
        let path = upload.finish().map_err(CallError::failed)?;
        tracing::debug!(file, path = %path.display(), "file upload done");
        Ok(())
    }
}

/// An upload this connection never began, or one already over.
fn no_upload() -> CallError {
    CallError::failed("no such upload")
}
