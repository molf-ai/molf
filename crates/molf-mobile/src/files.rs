//! Files into a session from the phone: a screenshot shared
//! to molf, a file picked in ⋮ → Send a file, a picture pasted or offered
//! by the keyboard. The files go to the session's computer one after
//! another, and the paths go into the terminal once the whole batch is
//! there. Kotlin only reads the bytes; the batch, its progress, Stop and
//! Retry are the core's, and are drawn as an Activity entry
//! (`activity.rs`). The protocol is the window's (`molf_client::upload`).

use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use molf_client::upload::{self, Failed};
use molf_core::activity::NotSent;
use molf_proto::InputEvent;

use crate::api::{Core, Inner};

/// A file as Kotlin reads it, from a `content://` address: opened anew on
/// every try, so that Retry reads it from the start.
#[uniffi::export(with_foreign)]
pub trait OutgoingFile: Send + Sync {
    /// The name it goes under.
    fn name(&self) -> String;
    /// Opens it from the start: its size, or `None` when it cannot be read.
    fn open(&self) -> Option<u64>;
    /// Up to `max` next bytes of what `open` opened; none when it cannot be
    /// read further.
    fn read(&self, max: u32) -> Vec<u8>;
    /// Done with what `open` opened, whether all of it was read or not.
    fn finished(&self);
}

/// `std::io::Read` over an [`OutgoingFile`]: what Kotlin hands back may
/// be shorter than asked, never longer than kept.
struct Reader<'a> {
    file: &'a dyn OutgoingFile,
    kept: Vec<u8>,
}

impl std::io::Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.kept.is_empty() {
            self.kept = self.file.read(buf.len().min(u32::MAX as usize) as u32);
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

/// How one file of a run ended, when not with its path.
enum Ended {
    Stopped,
    NotSent(NotSent),
}

#[uniffi::export]
impl Core {
    /// Sends `files` to `host`'s daemon and pastes their paths into
    /// `session` as one paste once all of them are there. Returns at once:
    /// a batch waits for the one before it, and how it goes is told as an
    /// Activity entry — a task after half a second, a failure with Retry.
    pub fn send_files(&self, host: String, session: u64, files: Vec<Arc<dyn OutgoingFile>>) {
        if files.is_empty() {
            return;
        }
        let id = self.inner.feed.lock().batch(host, session, files);
        self.inner.send_batch(id);
    }
}

impl Inner {
    /// Batch `id`, on a thread of its own: it waits for the network.
    pub(crate) fn send_batch(self: &Arc<Self>, id: u64) {
        let inner = self.clone();
        if let Err(error) = std::thread::Builder::new().name("send".into()).spawn(move || inner.run_batch(id)) {
            tracing::warn!(batch = id, "files not sent: no thread for them: {error}");
        }
    }

    fn run_batch(self: &Arc<Self>, id: u64) {
        // One batch at a time, in the order they came: a second batch's
        // paste lands after the first's, and both do not share the link.
        let _lane = self.files_lane.lock();
        let Some(run) = self.feed.lock().start(id, Instant::now()) else { return };
        let mut paths = Vec::new();
        for file in &run.files {
            let name = file.name();
            match self.send_one(id, &run.host, file.as_ref(), &name, &run.stop) {
                Ok(path) => paths.push(path),
                Err(Ended::Stopped) => return self.activity(|feed| feed.over(id)),
                Err(Ended::NotSent(why)) => return self.activity(|feed| feed.not_sent(id, &name, why)),
            }
        }
        if run.stop.load(Ordering::Acquire) {
            return self.activity(|feed| feed.over(id));
        }
        self.input(&run.host, run.session, InputEvent::Paste { data: upload::paste_text(&paths).into_bytes() });
        self.activity(|feed| feed.over(id));
    }

    /// One file of batch `id`; its path there as a terminal takes it —
    /// quoted if it has to be.
    fn send_one(
        self: &Arc<Self>,
        id: u64,
        host: &str,
        file: &dyn OutgoingFile,
        name: &str,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<String, Ended> {
        if stop.load(Ordering::Acquire) {
            return Err(Ended::Stopped);
        }
        let Some(client) = self.client(host) else {
            tracing::warn!(file = %name, "file not sent: no connection");
            return Err(Ended::NotSent(NotSent::Refused));
        };
        let Some(size) = file.open() else {
            tracing::warn!(file = %name, "file not sent: it could not be opened");
            return Err(Ended::NotSent(NotSent::Unreadable));
        };
        self.activity(|feed| feed.sending(id, name, 0, size, Instant::now()));
        let mut reader = Reader { file, kept: Vec::new() };
        let sent = futures::executor::block_on(upload::send(
            |call| client.request(call),
            name,
            size,
            futures::stream::iter(upload::cut(&mut reader, size)),
            |taken| self.activity(|feed| feed.sending(id, name, taken, size, Instant::now())),
            || stop.load(Ordering::Acquire),
        ));
        file.finished();
        match sent {
            Ok(path) => Ok(upload::quoted(&path.to_string_lossy())),
            Err(Failed::Cancelled) => Err(Ended::Stopped),
            Err(failed) => {
                tracing::warn!(file = %name, "file not sent: {failed:?}");
                Err(Ended::NotSent(match failed {
                    Failed::Read(_) => NotSent::Unreadable,
                    _ => NotSent::Refused,
                }))
            }
        }
    }
}
