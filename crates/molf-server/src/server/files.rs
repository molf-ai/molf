//! Files sent into sessions: an upload in pieces (`uploads`), begun and
//! ended here, on the connection that sends it.

use std::time::SystemTime;

use molf_proto::{CallError, CallResult, WirePath};

use super::{
    Connection,
    uploads::{Incoming, next_upload, no_upload},
};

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
