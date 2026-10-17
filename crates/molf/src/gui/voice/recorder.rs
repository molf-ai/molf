//! The microphone off the window's thread: opened, stopped and closed in
//! one way for every place that records — a dictation, the Microphone
//! page's meter and check, the Dictation page's trial.
//!
//! Each of the three may wait on the audio stack: CoreAudio takes 0.3–1.7 s
//! to open a stream (measured on the owner's Mac, 2026-09-26), a stop closes
//! the stream and resamples, a close may wait on the audio thread. None of
//! it belongs on the thread that draws. Before these helpers each place
//! spawned its own thread and worded a thread that died in its own way —
//! one with an English fragment in a translated sentence.

use std::{future::Future, thread};

use futures::channel::oneshot;
use molf_voice::Recorder;

/// Opens a recording from the named microphone, the default for `None`; the
/// callback is told if the microphone goes away. The tests, which have no
/// microphone, put a recorder nobody feeds in its place.
pub type Open = fn(Option<String>, Box<dyn FnOnce() + Send>) -> Result<Recorder, molf_voice::Error>;

/// The system's microphone.
pub fn open_named(name: Option<String>, ended: Box<dyn FnOnce() + Send>) -> Result<Recorder, molf_voice::Error> {
    Recorder::open_named(name.as_deref(), ended)
}

/// Why a recording did not happen, in the window's terms: the audio stack's
/// own error, or a thread of ours that never answered. Worded in
/// [`crate::errors::describe_recording`].
#[derive(Debug)]
pub enum Failure {
    Audio(molf_voice::Error),
    /// No thread could be started; the system's words.
    NoThread(String),
    /// The thread opening the microphone ended without an answer — it
    /// panicked.
    OpenBroke,
    /// The thread stopping the recording ended without one.
    StopBroke,
}

/// `open` on a thread of its own. The future answers once, and always: a
/// thread that dies is a [`Failure`], not a wait for ever.
pub fn open(
    open: Open,
    device: Option<String>,
    ended: Box<dyn FnOnce() + Send>,
) -> impl Future<Output = Result<Recorder, Failure>> + 'static {
    let (sender, receiver) = oneshot::channel();
    let spawned = thread::Builder::new().name("molf-voice-open".into()).spawn(move || {
        let _ = sender.send(open(device, ended).map_err(Failure::Audio));
    });
    #[cfg(test)]
    let spawned = settled(spawned);
    async move {
        if let Err(error) = spawned {
            return Err(Failure::NoThread(error.to_string()));
        }
        receiver.await.unwrap_or(Err(Failure::OpenBroke))
    }
}

/// Stops `recorder` on a thread of its own, and hands what it heard to
/// `finish` there too — wrapping it as a WAV is a copy of the whole
/// recording, no work for the thread that draws either.
pub fn stop<T: Send + 'static>(
    recorder: Recorder,
    finish: impl FnOnce(Vec<u8>) -> T + Send + 'static,
) -> impl Future<Output = Result<T, Failure>> + 'static {
    let (sender, receiver) = oneshot::channel();
    let spawned = thread::Builder::new().name("molf-voice".into()).spawn(move || {
        let _ = sender.send(recorder.stop().map(finish).map_err(Failure::Audio));
    });
    #[cfg(test)]
    let spawned = settled(spawned);
    async move {
        if let Err(error) = spawned {
            return Err(Failure::NoThread(error.to_string()));
        }
        receiver.await.unwrap_or(Err(Failure::StopBroke))
    }
}

/// Under GPUI's test scheduler a thread's answer that lands after the
/// future's first poll wakes the scheduler from that thread, which it takes
/// for a test that is not deterministic — and a thread starts slowly enough
/// on Windows to lose that race (seen on the stand). The tests' recorders
/// answer at once, so the thread is waited for here and its answer is in
/// the channel before anybody polls.
#[cfg(test)]
fn settled(spawned: std::io::Result<thread::JoinHandle<()>>) -> std::io::Result<()> {
    spawned.map(|handle| {
        let _ = handle.join();
    })
}

/// Throws the recording away: closing a stream may wait on the audio
/// thread. With no thread to be had it is closed here rather than leaked —
/// a microphone left open is the worse of the two.
pub fn drop_off_thread(recorder: Recorder) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = thread::Builder::new().name("molf-voice-abort".into()).spawn(move || {
        if let Ok(recorder) = receiver.recv() {
            Recorder::abort(recorder);
        }
    });
    match spawned {
        Ok(_) => drop(sender.send(recorder)),
        Err(_) => recorder.abort(),
    }
}
