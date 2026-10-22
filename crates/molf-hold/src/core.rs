//! What a holder decides, apart from how it reads and writes (D314): the
//! output it keeps, what it queues for a daemon, when the program counts as
//! finished, what a hangup sets off and when the holder may leave.
//!
//! No I/O and no clock: every call is given the time, and what the holder
//! must do to the world comes back as [`Effect`]s. The shells around it —
//! `holder_unix.rs` with its pty and `poll`, the Windows holder with its
//! console and threads — only move bytes and report events. The order of
//! events is where the holder went wrong before (a daemon's last checkpoint
//! lost to the next one's arrival, the end of output lost under
//! backpressure), and here it is tested with a fake clock instead of live
//! processes.

use std::time::{Duration, Instant};

use crate::wire::{self, FrameReader, Hello, Protocol};

/// The holder's limits and waits.
#[derive(Debug, Clone)]
pub struct Config {
    /// Output kept for the next daemon. Without a daemon, reading stops
    /// here and the program waits — nothing is lost. With one, its
    /// checkpoints trim the tail; a daemon that falls behind them loses the
    /// oldest output for its successor, never the program its pace (D314).
    pub tail_cap: usize,
    /// Output queued to a connected daemon; past it reading waits for the
    /// daemon to catch up.
    pub outbox_cap: usize,
    /// How long output is still read after the program's exit: the kernel
    /// moves a pty's last bytes to the master on a work queue of its own,
    /// and the console server flushes what the program wrote last. Counted
    /// only while reading is open — under backpressure nothing is read, and
    /// a wall-clock wait would end with the last output still unread.
    pub drain_quiet: Duration,
    /// Windows: how long a program has to act on the console's close before
    /// what is left of the session is ended ([`Effect::EndStragglers`]).
    /// `None` on Unix, where the kernel's hangup is the whole of it.
    pub hangup_grace: Option<Duration>,
    /// A holder nobody connected to this long after it was ready hangs its
    /// session up and leaves: the daemon that started it is gone, and no
    /// other one knows of a session it never named.
    pub birth_deadline: Duration,
    /// The longest frame a daemon may send.
    pub max_frame: usize,
    /// The largest `OUT` frame of the tail a new daemon is handed.
    pub out_chunk: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            tail_cap: 64 << 20,
            outbox_cap: 4 << 20,
            drain_quiet: Duration::from_millis(200),
            hangup_grace: None,
            birth_deadline: Duration::from_secs(60),
            max_frame: wire::MAX_FRAME,
            out_chunk: wire::OUT_CHUNK,
        }
    }
}

/// What the shell does to the world for the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// End the program as a terminal's hangup does: SIGHUP and SIGCONT to
    /// its groups on Unix, the console closed on Windows. Once per holder,
    /// and never for a program already over.
    HangUp,
    /// Windows: bytes for the program, which only the console's owner can
    /// write.
    Input(Vec<u8>),
    /// Windows: the console's size, likewise.
    Resize(u16, u16),
    /// The grace after a hangup is over: end what is still in the session.
    EndStragglers,
    /// The program is over and its terminal still open past the drain:
    /// something it left holds it (`start /b`). Windows closes the console
    /// so its reader sees the end; on Unix the master stays, unread.
    CloseTerminal,
}

/// Output from `base` on, read from a cursor: the front goes on every
/// checkpoint and, with a slow daemon, on every read at the cap — moving
/// 64 MiB down for each of them is the quadratic copy the outbox once had.
#[derive(Default)]
struct Tail {
    bytes: Vec<u8>,
    from: usize,
}

impl Tail {
    fn len(&self) -> usize {
        self.bytes.len() - self.from
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[self.from..]
    }

    fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    fn drop_front(&mut self, count: usize) {
        self.from += count.min(self.len());
        if self.from == self.bytes.len() {
            self.bytes.clear();
            self.from = 0;
        } else if self.from > self.bytes.len() / 2 {
            self.bytes.drain(..self.from);
            self.from = 0;
        }
    }
}

/// Bytes bound for the daemon, written from `at` on — for the same reason
/// as the tail's cursor.
#[derive(Default)]
struct Outbox {
    bytes: Vec<u8>,
    at: usize,
}

impl Outbox {
    fn pending(&self) -> &[u8] {
        &self.bytes[self.at..]
    }

    fn len(&self) -> usize {
        self.bytes.len() - self.at
    }

    fn push(&mut self, frame: &[u8]) {
        if self.len() == 0 {
            self.bytes.clear();
            self.at = 0;
        }
        self.bytes.extend_from_slice(frame);
    }

    fn written(&mut self, count: usize) {
        self.at += count.min(self.len());
        if self.len() == 0 {
            self.bytes = Vec::new();
            self.at = 0;
        }
    }
}

struct Connection {
    inbox: FrameReader,
    outbox: Outbox,
    exit_sent: bool,
}

/// The drain after exit: time spent with reading open, and since when it
/// has been open.
#[derive(Default)]
struct Drain {
    spent: Duration,
    since: Option<Instant>,
}

pub struct Core {
    config: Config,
    id: u64,
    child: i32,
    born: Instant,
    snapshot: Vec<u8>,
    note: Vec<u8>,
    tail: Tail,
    /// The offset of the tail's first byte in all the program's output.
    base: u64,
    lost: bool,
    status: Option<i32>,
    terminal_closed: bool,
    finished: bool,
    drain: Drain,
    hung_up: bool,
    hangup_sent: bool,
    released: bool,
    grace_until: Option<Instant>,
    grace_over: bool,
    nothing_left: bool,
    give_up_at: Option<Instant>,
    gave_up: bool,
    connection: Option<Connection>,
    ever_connected: bool,
    effects: Vec<Effect>,
}

/// After the grace a holder waits this much longer for the program it
/// ended: what is left then is a window program, which a hangup leaves
/// alone, as Unix leaves what detached from the terminal.
const GIVE_UP_AFTER_GRACE: Duration = Duration::from_secs(1);

impl Core {
    /// A holder whose program `child` has just started, ready at `now`.
    pub fn new(config: Config, id: u64, child: i32, now: Instant) -> Self {
        Self {
            config,
            id,
            child,
            born: now,
            snapshot: Vec::new(),
            note: Vec::new(),
            tail: Tail::default(),
            base: 0,
            lost: false,
            status: None,
            terminal_closed: false,
            finished: false,
            drain: Drain::default(),
            hung_up: false,
            hangup_sent: false,
            released: false,
            grace_until: None,
            grace_over: false,
            nothing_left: false,
            give_up_at: None,
            gave_up: false,
            connection: None,
            ever_connected: false,
            effects: Vec::new(),
        }
    }

    /// The program printed `bytes`. After the program is finished they are
    /// dropped: Windows reads its console to the end and keeps nothing of
    /// it.
    pub fn output(&mut self, bytes: &[u8], now: Instant) {
        self.account(now);
        if !self.finished && !bytes.is_empty() {
            self.tail.push(bytes);
            if let Some(connection) = &mut self.connection {
                for chunk in bytes.chunks(self.config.out_chunk) {
                    connection.outbox.push(&wire::frame(wire::OUT, chunk));
                }
                // Without a daemon reading stops at the cap instead; with
                // one, the oldest goes and the next daemon is told.
                let excess = self.tail.len().saturating_sub(self.config.tail_cap);
                if excess > 0 {
                    self.tail.drop_front(excess);
                    self.base += excess as u64;
                    self.lost = true;
                }
            }
        }
        self.settle(now);
    }

    /// The terminal said its end: EOF or EIO on the master, the console's
    /// pipe closed.
    pub fn terminal_closed(&mut self, now: Instant) {
        self.account(now);
        self.terminal_closed = true;
        if self.status.is_some() {
            self.finished = true;
        }
        self.settle(now);
    }

    /// The program ended with `status`: `waitpid`'s, or the exit code on
    /// Windows. Its last output may still be on its way.
    pub fn program_exited(&mut self, status: i32, now: Instant) {
        self.account(now);
        if self.status.is_none() {
            self.status = Some(status);
            self.finished = self.terminal_closed;
        }
        self.settle(now);
    }

    /// A daemon connected: what to say first, with everything kept queued
    /// after it. The shell delivers what the connection before had sent
    /// and calls [`Core::disconnected`] first, so a daemon's last
    /// checkpoint and note are in what the next one gets.
    pub fn connected(&mut self, now: Instant) -> Hello {
        self.account(now);
        let hello = Hello {
            version: crate::VERSION,
            id: self.id,
            child: self.child,
            base: self.base,
            end: self.end(),
            exit: self.status.filter(|_| self.finished),
            lost: self.lost,
            min_daemon: crate::MIN_DAEMON,
        };
        let mut outbox = Outbox::default();
        outbox.push(&wire::kept(&self.snapshot, &self.note));
        for chunk in self.tail.as_slice().chunks(self.config.out_chunk) {
            outbox.push(&wire::frame(wire::OUT, chunk));
        }
        self.connection =
            Some(Connection { inbox: FrameReader::new(self.config.max_frame), outbox, exit_sent: self.finished });
        self.ever_connected = true;
        self.settle(now);
        hello
    }

    /// The daemon is gone; what was queued for it goes too.
    pub fn disconnected(&mut self, now: Instant) {
        self.account(now);
        self.connection = None;
        self.settle(now);
    }

    /// Bytes from the daemon. An error is a daemon that does not speak the
    /// protocol: the shell drops the connection, and the frames before the
    /// broken one have been applied.
    pub fn received(&mut self, bytes: &[u8], now: Instant) -> Result<(), Protocol> {
        self.account(now);
        let result = self.apply_received(bytes, now);
        self.settle(now);
        result
    }

    fn apply_received(&mut self, bytes: &[u8], now: Instant) -> Result<(), Protocol> {
        let Some(connection) = &mut self.connection else { return Ok(()) };
        connection.inbox.push(bytes);
        // Out of the connection while frames are applied: a frame may need
        // all of `self`. Nothing applied here ends the connection.
        let mut inbox = std::mem::replace(&mut connection.inbox, FrameReader::new(0));
        let result = loop {
            match inbox.next_frame() {
                Ok(Some((tag, payload))) => {
                    if let Err(error) = self.apply(tag, payload, now) {
                        break Err(error);
                    }
                }
                Ok(None) => break Ok(()),
                Err(error) => break Err(error),
            }
        };
        if let Some(connection) = &mut self.connection {
            connection.inbox = inbox;
        }
        result
    }

    fn apply(&mut self, tag: u8, payload: &[u8], now: Instant) -> Result<(), Protocol> {
        match tag {
            wire::CHECKPOINT => {
                let (offset, blob) = wire::split_checkpoint(payload).ok_or(Protocol::Short { tag })?;
                self.checkpoint(offset, blob);
            }
            wire::NOTE => self.note = payload.to_vec(),
            wire::HANGUP => self.hang_up(now),
            wire::RELEASE => self.released = true,
            wire::INPUT => self.effects.push(Effect::Input(payload.to_vec())),
            wire::RESIZE => {
                let (cols, rows) = wire::split_resize(payload).ok_or(Protocol::Short { tag })?;
                self.effects.push(Effect::Resize(cols, rows));
            }
            // A later daemon's, and means nothing here.
            _ => {}
        }
        Ok(())
    }

    /// Everything before `offset` is in `blob`. An offset outside the tail
    /// is not one this holder gave out, and is left alone.
    fn checkpoint(&mut self, offset: u64, blob: &[u8]) {
        if offset < self.base || offset > self.end() {
            return;
        }
        self.tail.drop_front((offset - self.base) as usize);
        self.base = offset;
        self.snapshot = blob.to_vec();
        // The snapshot covers up to the tail again: whatever was dropped
        // before is in it.
        self.lost = false;
    }

    /// End the program: a daemon's `HANGUP`, SIGTERM, or nobody coming.
    pub fn hang_up(&mut self, now: Instant) {
        self.account(now);
        self.hung_up = true;
        if !self.hangup_sent && self.status.is_none() {
            self.hangup_sent = true;
            self.effects.push(Effect::HangUp);
            self.grace_until = self.config.hangup_grace.map(|grace| now + grace);
        }
        self.settle(now);
    }

    /// Windows: nothing is left in the session's job, so the grace has no
    /// one to wait for.
    #[cfg_attr(unix, allow(dead_code))]
    pub fn nothing_left(&mut self, now: Instant) {
        self.account(now);
        self.nothing_left = true;
        self.settle(now);
    }

    /// What is queued for the daemon.
    pub fn pending_out(&self) -> &[u8] {
        self.connection.as_ref().map_or(&[], |connection| connection.outbox.pending())
    }

    /// `count` bytes of [`Core::pending_out`] reached the daemon.
    pub fn wrote(&mut self, count: usize, now: Instant) {
        self.account(now);
        if let Some(connection) = &mut self.connection {
            connection.outbox.written(count);
        }
        self.settle(now);
    }

    /// Whether to read the terminal: open, not finished, and room for what
    /// comes — in the outbox with a daemon, in the tail without one.
    pub fn wants_read(&self) -> bool {
        !self.terminal_closed && !self.finished && self.room()
    }

    fn room(&self) -> bool {
        match &self.connection {
            Some(connection) => connection.outbox.len() < self.config.outbox_cap,
            None => self.tail.len() < self.config.tail_cap,
        }
    }

    /// When [`Core::tick`] has something to do, if ever.
    pub fn next_deadline(&self) -> Option<Instant> {
        let drain = self.drain.since.map(|since| since + self.config.drain_quiet.saturating_sub(self.drain.spent));
        let grace = self.grace_until.filter(|_| !self.grace_over);
        let birth = (!self.ever_connected && !self.hung_up).then(|| self.born + self.config.birth_deadline);
        [drain, grace, self.give_up_at.filter(|_| !self.gave_up), birth].into_iter().flatten().min()
    }

    /// The time has come for whatever was due by `now`.
    pub fn tick(&mut self, now: Instant) {
        self.account(now);
        if self.status.is_some() && !self.finished && self.drain.spent >= self.config.drain_quiet {
            self.finished = true;
            if !self.terminal_closed {
                self.effects.push(Effect::CloseTerminal);
            }
        }
        if !self.grace_over && self.grace_until.is_some_and(|at| now >= at) {
            self.grace_over = true;
            self.give_up_at = Some(now + GIVE_UP_AFTER_GRACE);
            self.effects.push(Effect::EndStragglers);
        }
        if !self.gave_up && self.give_up_at.is_some_and(|at| now >= at) {
            self.gave_up = true;
        }
        if !self.ever_connected && !self.hung_up && now >= self.born + self.config.birth_deadline {
            self.hang_up(now);
        }
        self.settle(now);
    }

    /// What the shell is to do, in order, since it last asked.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Whether the holder may leave: the program over and the daemon told,
    /// or hung up with nobody left to tell.
    pub fn done(&self) -> bool {
        // A hangup's grace runs out before the holder goes, unless nothing
        // is left to end: what ignored the console's close outlives a
        // holder that left with the shell.
        let grace_pending = self.grace_until.is_some() && !self.grace_over;
        if grace_pending && !(self.finished && self.nothing_left) {
            return false;
        }
        let flushed = self.connection.as_ref().is_none_or(|connection| connection.outbox.len() == 0);
        if self.finished && (self.released || self.hung_up) && flushed {
            return true;
        }
        // Hung up, and the daemon that asked is gone without waiting for
        // the end: on Unix the holder leaves and the master closes with it,
        // which is a hangup the program cannot ignore — what the kernel did
        // when a daemon that held the master itself went away. Windows has
        // closed the console already and waits for the program.
        if self.hung_up && self.connection.is_none() && (self.config.hangup_grace.is_none() || self.finished) {
            return true;
        }
        self.hung_up && self.gave_up
    }

    /// Whether the session is being ended: from then on the holder owns
    /// the stop (D312), and no daemon is to take the session on — the
    /// shells unlist the name and turn new connections away. On Windows a
    /// hung-up session lives on through its grace, long enough for the
    /// next daemon to adopt what it was asked to end.
    pub fn hung_up(&self) -> bool {
        self.hung_up
    }

    /// Whether any daemon ever connected: a hangup without one is the birth
    /// deadline's.
    pub fn ever_connected(&self) -> bool {
        self.ever_connected
    }

    /// The program is over and its output read: what the terminal says
    /// from now on is dropped. Windows reads it all the same — before 24H2
    /// the console's close waits for its output to be read.
    #[cfg_attr(unix, allow(dead_code))]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    fn end(&self) -> u64 {
        self.base + self.tail.len() as u64
    }

    /// Counts the drain up to `now`, under the state as it was.
    fn account(&mut self, now: Instant) {
        if let Some(since) = self.drain.since {
            self.drain.spent += now.saturating_duration_since(since);
            self.drain.since = Some(now);
        }
    }

    /// After every change: the exit told once it is known, and the drain
    /// running exactly while reading is open.
    fn settle(&mut self, now: Instant) {
        if self.finished
            && let (Some(connection), Some(status)) = (&mut self.connection, self.status)
            && !connection.exit_sent
        {
            connection.outbox.push(&wire::frame(wire::EXIT, &status.to_le_bytes()));
            connection.exit_sent = true;
        }
        let draining = self.status.is_some() && self.wants_read();
        self.drain.since = if draining { Some(self.drain.since.unwrap_or(now)) } else { None };
    }
}

#[cfg(test)]
mod tests;
