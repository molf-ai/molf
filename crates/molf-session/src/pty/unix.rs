//! The terminal under a session on Linux and macOS: a pty owned by the
//! session's holder (`molf-hold`, `held.rs`), which outlives this daemon.
//!
//! The holder passes the pty's master over its socket; the daemon writes the
//! program's input to it and sets its size itself, and reads the program's
//! output from the holder — which keeps whatever the daemon's last snapshot
//! does not cover, for the next daemon.

use std::{fs::File, io, os::fd::AsRawFd, path::Path, sync::Arc, time::Duration};

use super::held::{self, Hold, Pending, Split};
use crate::{Exit, Foreground, Kept, Launch, PtyId, Shared, Size, process::foreground_process};

pub(crate) type Ends = held::Ends<File>;

/// The pty's master and the program on it, as the session keeps them.
pub(crate) struct Terminal {
    master: File,
    child: libc::pid_t,
    hold: Arc<Hold>,
}

impl Terminal {
    /// A holder of `size` with the program on it. An error means there is no
    /// program; the holder's own failure to start it comes back here.
    pub(crate) fn spawn(id: PtyId, launch: &Launch, size: Size) -> io::Result<(Self, Ends, Kept)> {
        let held = held::start(id, launch, size, &launch.program, |command| held::session_env(id, launch, command))?;
        Self::from_held(held)
    }

    /// Connects to the holder at `socket` — after a restart, or after a
    /// crash. Nothing is taken until [`Terminal::adopt`].
    pub(crate) fn connect(socket: &Path, within: Duration) -> Result<Pending, molf_hold::client::Refused> {
        held::connect(socket, within)
    }

    pub(crate) fn adopt(pending: Pending) -> io::Result<(Self, Ends, Kept)> {
        Self::from_held(pending.held)
    }

    fn from_held(held: molf_hold::client::Held) -> io::Result<(Self, Ends, Kept)> {
        let Split { hold, reader, kept, child, exited, master } = held::split(held);
        // No session without a writer, and no holder left without its
        // session: it would live on unseen.
        let writer = master.try_clone().inspect_err(|_| {
            let _ = hold.control.hang_up();
        })?;
        Ok((Self { master, child, hold: hold.clone() }, Ends { writer, reader, hold, exited }, kept))
    }

    /// The program's pid.
    pub(crate) fn child_id(&self) -> u32 {
        self.child as u32
    }

    pub(crate) fn resize(&self, size: Size) {
        let ws = winsize(size);
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }

    /// The foreground process group, from the kernel. A group whose
    /// process cannot be read — another user's, under `sudo`, or one whose
    /// leader left while the group lives — is still something in front,
    /// with no name: taken for nothing, Stop would end it unasked (D302).
    pub(crate) fn foreground(&self) -> Option<Foreground> {
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if pgid <= 0 {
            return None;
        }
        let unread = || Foreground { pid: pgid, comm: String::new(), cwd: None, leader: false };
        Some(Foreground { leader: pgid == self.child, ..foreground_process(pgid).unwrap_or_else(unread) })
    }

    pub(crate) fn hang_up(&self) {
        self.hold.hang_up();
    }

    pub(crate) fn release(&self) {
        self.hold.release();
    }

    pub(crate) fn abandon(&self) {
        self.hold.abandon();
    }

    pub(crate) fn note(&self, blob: &[u8]) {
        self.hold.note(blob);
    }

    pub(crate) fn checkpoint(&self, shared: &Shared) {
        held::checkpoint(shared, &self.hold);
    }

    #[cfg(test)]
    pub(crate) fn checkpoint_raw(&self, offset: u64, blob: &[u8]) {
        self.hold.checkpoint_raw(offset, blob);
    }
}

/// What the program reads with TIOCGWINSZ. The pixel fields are the grid
/// in the cell the engine was given with the same size; a [`Size`] made
/// with a cell has one whose grid fits them (`Size::with_cell`), and the
/// saturation here is for one put together by hand.
fn winsize(size: Size) -> libc::winsize {
    let pixels = |cells: u16, per_cell: u16| u16::try_from(u32::from(cells) * u32::from(per_cell)).unwrap_or(u16::MAX);
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: pixels(size.cols, size.cell.width),
        ws_ypixel: pixels(size.rows, size.cell.height),
    }
}

pub(crate) fn exit_of(status: i32) -> Exit {
    if libc::WIFEXITED(status) {
        Exit::Code(libc::WEXITSTATUS(status))
    } else if libc::WIFSIGNALED(status) {
        Exit::Signal(libc::WTERMSIG(status))
    } else {
        Exit::Unknown
    }
}

/// No pseudoconsole's handles to keep from a child: the daemon starts its
/// holders, and their descriptors are close-on-exec from birth.
pub(crate) fn start_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
    None
}

/// Nothing to choose: there is one pty.
pub(crate) fn choose() {}

/// No ConPTY on Unix.
pub(crate) fn chosen_conpty() -> Option<std::path::PathBuf> {
    None
}

/// The daemon's environment, which is the login shell's (D208).
pub(crate) fn base_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os().collect()
}

/// A pty takes the engine's bytes as they are.
pub(crate) fn key_bytes(_key: &str, _held: u8, _action: crate::KeyAction, encoded: Vec<u8>) -> Vec<u8> {
    encoded
}
