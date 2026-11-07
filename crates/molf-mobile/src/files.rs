//! Files into a session from the phone (D315): a screenshot shared to
//! molf, a file picked in ⋮ → Send a file, a picture pasted or offered by
//! the keyboard. The file goes to the session's computer; the paths go
//! into the terminal once the whole batch is there. Kotlin reads the file
//! and draws the strip; the protocol is the window's (`molf_client::upload`).

use std::sync::Arc;

use molf_client::upload::{self, Failed};
use molf_proto::InputEvent;

use crate::{api::Core, types::CoreError};

/// A file as Kotlin reads it, from a `content://` address.
#[uniffi::export(with_foreign)]
pub trait FileSource: Send + Sync {
    /// Up to `max` next bytes; none when the file cannot be read further.
    fn read(&self, max: u32) -> Vec<u8>;
    /// The bytes the daemon has taken so far: the strip's count.
    fn progress(&self, taken: u64);
    /// The person stopped it: asked before every piece.
    fn cancelled(&self) -> bool;
}

/// `std::io::Read` over a [`FileSource`]: what Kotlin hands back may be
/// shorter than asked, never longer than kept.
struct Reader {
    source: Arc<dyn FileSource>,
    kept: Vec<u8>,
}

impl std::io::Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.kept.is_empty() {
            self.kept = self.source.read(buf.len().min(u32::MAX as usize) as u32);
            if self.kept.is_empty() {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
        }
        let n = self.kept.len().min(buf.len());
        buf[..n].copy_from_slice(&self.kept[..n]);
        self.kept.drain(..n);
        Ok(n)
    }
}

#[uniffi::export]
impl Core {
    /// Sends `size` bytes of `source` as `name` to `host`'s daemon and
    /// answers its path there as a terminal takes it — quoted if it has
    /// to be. Waits for the network: from a background dispatcher.
    /// `Cancelled` when `source` said so; `Failed` for the rest, which the
    /// strip turns into "Couldn't send … to …" with Retry.
    pub fn send_file(
        &self,
        host: String,
        name: String,
        size: u64,
        source: Arc<dyn FileSource>,
    ) -> Result<String, CoreError> {
        let client = self.with_link_value(&host, |link| link.client()).flatten().ok_or(CoreError::Failed)?;
        let mut reader = Reader { source: source.clone(), kept: Vec::new() };
        let sent = futures::executor::block_on(upload::send(
            |call| client.request(call),
            &name,
            size,
            &mut reader,
            |taken| source.progress(taken),
            || source.cancelled(),
        ));
        match sent {
            Ok(path) => Ok(upload::quoted(&path.to_string_lossy())),
            Err(Failed::Cancelled) => Err(CoreError::Cancelled),
            Err(failed) => {
                tracing::warn!(file = %name, "file not sent: {failed:?}");
                Err(CoreError::Failed)
            }
        }
    }

    /// The paths a batch's `send_file` answered, into the session as one
    /// paste once all of them are there.
    pub fn paste_paths(&self, host: String, session: u64, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        self.input(&host, session, InputEvent::Paste { data: upload::paste_text(&paths).into_bytes() });
    }
}
