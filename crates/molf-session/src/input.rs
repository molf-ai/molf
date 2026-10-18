//! The way in: what a person does to a session, and the queue that carries
//! it to the pty.
//!
//! Writing to a pty blocks as soon as the program stops reading — a few
//! kilobytes of kernel buffer is all there is — and the callers here are the
//! daemon's connection threads and the engine's own reply hook, which runs
//! under the engine lock on the thread that reads the pty. Neither may wait on
//! a program. So nothing writes to the pty but one thread, and everything
//! else hands it bytes and leaves (PR12).

use std::{
    collections::VecDeque,
    fs::File,
    io::Write,
    sync::{Condvar, Mutex},
};

pub use ghostty_vt::{KeyAction, MouseButton, mods};
use ghostty_vt::{MouseAction, MouseEvent};

/// A key press as the window saw it, in GPUI's vocabulary: `a`, `enter`,
/// `f5`, `pageup`. Turning it into bytes is the engine's business, because
/// the bytes depend on modes only the engine knows (T4, T20).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Key {
    pub key: String,
    /// Bits of [`mods`].
    pub mods: u8,
    /// What the key would type with the current layout, if anything.
    pub text: Option<String>,
    pub action: KeyAction,
}

impl Key {
    pub fn press(key: impl Into<String>, mods: u8) -> Self {
        Self { key: key.into(), mods, text: None, action: KeyAction::Press }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Press,
    Release,
    Motion,
}

/// The mouse as the window saw it: where in pixels from the corner of the
/// grid, and the size of the cells it drew — the engine reports in cells for
/// most programs and in pixels for the few that ask. A wheel notch is a
/// `Press` of a wheel button, and a drag is `Motion` with the button held.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mouse {
    pub kind: MouseKind,
    pub button: MouseButton,
    /// Bits of [`mods`].
    pub mods: u8,
    pub x: f32,
    pub y: f32,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl Mouse {
    pub(crate) fn event(&self) -> MouseEvent {
        MouseEvent {
            action: match self.kind {
                MouseKind::Press => MouseAction::Press,
                MouseKind::Release => MouseAction::Release,
                MouseKind::Motion => MouseAction::Motion,
            },
            button: self.button,
            mods: self.mods,
            x: self.x,
            y: self.y,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }
}

/// Why input was not taken. Either way none of it was: an event is queued
/// whole or not at all, so a refused paste is still entirely in the hands of
/// whoever sent it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// The program is not reading and the queue has reached
    /// [`MAX_QUEUED_INPUT_BYTES`]. Later it may fit.
    QueueFull,
    /// One event larger than the whole queue. It will never fit.
    TooLarge,
    /// The program is gone.
    Exited,
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::QueueFull => "the input queue of the session is full",
            Self::TooLarge => "the input is larger than the input queue of the session",
            Self::Exited => "the program of the session has exited",
        })
    }
}

impl std::error::Error for InputError {}

/// How much input may wait for a program that is not reading.
///
/// Not a quota on pasting (A20): a paste is limited by memory like anything
/// else, and a program that reads gets all of it. The number exists only so
/// that a program which stopped reading — suspended, wedged, or `sleep` —
/// cannot make the daemon grow without bound while someone leans on a key or
/// a script keeps pasting. It is far above anything typed or pasted by hand,
/// and far below what would hurt.
pub const MAX_QUEUED_INPUT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
struct State {
    items: VecDeque<Vec<u8>>,
    /// Bytes accepted and not yet written, the item being written included:
    /// it is still memory held for a program that may never take it.
    bytes: usize,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct InputQueue {
    state: Mutex<State>,
    wake: Condvar,
}

impl InputQueue {
    /// All of `bytes` or none of them, without waiting.
    pub(crate) fn push(&self, bytes: Vec<u8>) -> Result<(), InputError> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(InputError::Exited);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        if bytes.len() > MAX_QUEUED_INPUT_BYTES {
            return Err(InputError::TooLarge);
        }
        if state.bytes + bytes.len() > MAX_QUEUED_INPUT_BYTES {
            return Err(InputError::QueueFull);
        }
        state.bytes += bytes.len();
        state.items.push_back(bytes);
        self.wake.notify_one();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn queued_bytes(&self) -> usize {
        self.state.lock().unwrap().bytes
    }

    /// No more input: the program exited or was killed. What was still
    /// waiting is dropped — there is nobody left to read it.
    pub(crate) fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.bytes -= state.items.drain(..).map(|item| item.len()).sum::<usize>();
        self.wake.notify_one();
    }

    fn next(&self) -> Option<Vec<u8>> {
        let mut state = self.state.lock().unwrap();
        loop {
            if state.closed {
                return None;
            }
            if let Some(item) = state.items.pop_front() {
                return Some(item);
            }
            state = self.wake.wait(state).unwrap();
        }
    }

    fn written(&self, len: usize) {
        self.state.lock().unwrap().bytes -= len;
    }
}

/// The body of the one thread that writes to the pty, in the order things
/// were queued; it returns when the queue is closed or the pty is gone.
///
/// It may sit in `write` for as long as the program does not read. A kill
/// ends that the ordinary way: the program dies, the slave side closes and
/// the write fails. A program that survives its SIGHUP keeps this thread and
/// the pty alive with it, the same as it keeps the reader.
pub(crate) fn write_queued(queue: &InputQueue, mut master: File) {
    while let Some(item) = queue.next() {
        let result = write_whole(&mut master, &item);
        queue.written(item.len());
        if result.is_err() {
            // EIO: nothing is on the other side any more.
            queue.close();
            break;
        }
    }
}

/// All of `bytes`, however long the program takes to read them. A paste
/// larger than the pty's buffer (a few kilobytes) is written in parts; when
/// the open file is non-blocking — its flag is shared with whoever else holds
/// it, and a session that outlives the daemon is held by another process —
/// a full pty answers `WouldBlock`, which `write_all` took for a dead
/// program: it dropped the rest of the paste and closed the session's input
/// for good (found on `resilient`, 91a2294). `WouldBlock` is "wait".
fn write_whole(master: &mut File, mut bytes: &[u8]) -> std::io::Result<()> {
    use std::io::ErrorKind;
    while !bytes.is_empty() {
        match master.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                #[cfg(unix)]
                molf_platform::wake::until_writable(std::os::fd::AsRawFd::as_raw_fd(master))?;
                #[cfg(not(unix))]
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        io::Read,
        os::fd::{FromRawFd, OwnedFd},
    };

    use super::*;

    /// A non-blocking descriptor that fills up is waited on, not given up:
    /// what `write_all` did with a shared non-blocking pty (91a2294).
    #[test]
    fn a_full_non_blocking_writer_waits_and_writes_everything() {
        let mut fds = [0; 2];
        // SAFETY: a pipe into two fresh descriptors this test owns.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        // SAFETY: flags of a descriptor owned above.
        unsafe {
            let flags = libc::fcntl(fds[1], libc::F_GETFL);
            assert_eq!(libc::fcntl(fds[1], libc::F_SETFL, flags | libc::O_NONBLOCK), 0);
        }
        let reader = std::thread::spawn(move || {
            // Late, so that the pipe's buffer is full before anyone reads.
            std::thread::sleep(std::time::Duration::from_millis(200));
            let mut all = Vec::new();
            File::from(read).read_to_end(&mut all).unwrap();
            all
        });
        let paste: Vec<u8> = (0..1_000_000u32).map(|n| (n % 251) as u8).collect();
        let mut writer = File::from(write);
        write_whole(&mut writer, &paste).unwrap();
        drop(writer);
        assert_eq!(reader.join().unwrap(), paste);
    }
}
