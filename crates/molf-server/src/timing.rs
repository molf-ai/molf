//! How long the daemon and its proxy wait for what may never come. A person
//! never sets these; a test does, so that proving "a silent guest is gone
//! after its wait" costs a second rather than ten.
//!
//! Not `clock.rs`: that one runs the daemon's own jobs later, on real time.
//! Most of these are waits on other processes and on the network — a
//! socket's deadline, a child's exit — which no clock of ours could move,
//! so the test shortens the wait itself.

use std::time::Duration;

/// The variable a test sets for a daemon or a proxy it runs as a program:
/// `login_shell=2000,start=1000`, milliseconds, any of the names below.
///
/// Read by the shipped program too, on purpose: the tests run the
/// program a person runs, and no gate keeps a test build apart from it
/// (`cfg(test)` is off in an integration test's binary, a feature unifies
/// into it). Harmless: whoever can set it owns the daemon, and it moves
/// only how long that daemon waits on others.
pub const ENV: &str = "MOLF_TEST_TIMING";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Both handshakes of a phone's connection together, TLS and WebSocket,
    /// known certificate or not.
    pub net_handshake: Duration,
    /// How long an unknown certificate has to send `Pair` once the
    /// handshake is done; anything else, or silence, ends the connection.
    pub guest_wait: Duration,
    /// How long the login shell may take to print its environment; a
    /// profile that waits for input (a conda prompt, a `read`) must not
    /// hang the daemon.
    pub login_shell: Duration,
    /// How long, all told, the daemon's lock may stay free without a socket
    /// before the proxy says `failed`: a daemon that dies at start is not
    /// started again for ever.
    pub start: Duration,
    /// How often the folder of a shell without integration is read from the
    /// kernel. Two equal readings are needed, so the list may lag a
    /// `cd` by up to twice this — which is why integration is the default
    /// and this is the fallback.
    pub proc_poll: Duration,
    /// The master's first pause before it starts a crashed worker again;
    /// the next ones are ten and sixty times as long (`master.rs`).
    pub worker_restart: Duration,
    /// How long a worker has to carry out a stop or a restart the master
    /// handed on before the master ends it as a crash (`master.rs`).
    pub worker_deadline: Duration,
    /// How long a holder found at the start has for each part of its
    /// greeting; one that took the connection and stays silent past it is
    /// ended through the connection.
    pub holder_hello: Duration,
    /// The least time between two writes of one session to disk.
    pub write_interval: Duration,
    /// How long an exited program's record waits to see whether the daemon
    /// is stopping before it goes.
    pub exit_grace: Duration,
    /// How long a client may take nothing of what is sent to it before its
    /// connection ends (`molf_proto::send`).
    pub write_patience: Duration,
}

/// How long a worker has, from the wish handed on, to carry out a stop or
/// a restart: a worker that sends every holder its snapshot and leaves
/// takes well under a second, and a stop's longest part is the 2 s it
/// waits for the programs to end. Shorter than the 10 s that
/// `molf --stop` and `molf --restart` wait for the lock (`running::LEAVE`),
/// so that what follows an ending — a new worker that hangs the holders up,
/// or the master leaving for the restarter's daemon — still falls within
/// them, and the command says it was done rather than "did not stop in
/// time".
const WORKER_DEADLINE: Duration = Duration::from_secs(7);

impl Default for Timing {
    fn default() -> Self {
        Self {
            net_handshake: Duration::from_secs(10),
            guest_wait: Duration::from_secs(10),
            login_shell: Duration::from_secs(10),
            start: Duration::from_secs(10),
            proc_poll: Duration::from_secs(2),
            worker_restart: Duration::from_secs(1),
            worker_deadline: WORKER_DEADLINE,
            holder_hello: molf_hold::client::HELLO_WITHIN,
            write_interval: Duration::from_secs(5),
            exit_grace: Duration::from_secs(10),
            write_patience: molf_proto::send::PATIENCE,
        }
    }
}

impl Timing {
    /// The defaults, with whatever [`ENV`] says over them. A name this build
    /// does not know is said in the log and skipped: a test that meant to
    /// shorten a wait and did not then fails by its own clock, not here.
    pub fn from_env() -> Self {
        match std::env::var(ENV) {
            Ok(text) => Self::default().with(&text),
            Err(_) => Self::default(),
        }
    }

    /// The form [`ENV`] takes, for a test to hand a program.
    pub fn to_env(&self) -> String {
        let ms = |d: Duration| d.as_millis();
        format!(
            "net_handshake={},guest_wait={},login_shell={},start={},proc_poll={},worker_restart={},worker_deadline={},holder_hello={},write_interval={},exit_grace={},write_patience={}",
            ms(self.net_handshake),
            ms(self.guest_wait),
            ms(self.login_shell),
            ms(self.start),
            ms(self.proc_poll),
            ms(self.worker_restart),
            ms(self.worker_deadline),
            ms(self.holder_hello),
            ms(self.write_interval),
            ms(self.exit_grace),
            ms(self.write_patience),
        )
    }

    fn with(mut self, text: &str) -> Self {
        for pair in text.split(',').map(str::trim).filter(|pair| !pair.is_empty()) {
            // Zero is as bad as no number: a zero socket timeout is refused
            // outright (every handshake would fail), and a zero poll spins.
            let parsed =
                pair.split_once('=').and_then(|(name, ms)| Some((name, ms.parse::<u64>().ok().filter(|ms| *ms > 0)?)));
            let Some((name, ms)) = parsed else {
                tracing::warn!("{ENV}: not name=milliseconds above zero: {pair}");
                continue;
            };
            let slot = match name {
                "net_handshake" => &mut self.net_handshake,
                "guest_wait" => &mut self.guest_wait,
                "login_shell" => &mut self.login_shell,
                "start" => &mut self.start,
                "proc_poll" => &mut self.proc_poll,
                "worker_restart" => &mut self.worker_restart,
                "worker_deadline" => &mut self.worker_deadline,
                "holder_hello" => &mut self.holder_hello,
                "write_interval" => &mut self.write_interval,
                "exit_grace" => &mut self.exit_grace,
                "write_patience" => &mut self.write_patience,
                _ => {
                    tracing::warn!("{ENV}: no wait called {name}");
                    continue;
                }
            };
            *slot = Duration::from_millis(ms);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_round_trips_and_leaves_the_rest_alone() {
        let quick = Timing { guest_wait: Duration::from_millis(300), ..Timing::default() };
        assert_eq!(Timing::default().with(&quick.to_env()), quick);
        let partly = Timing::default().with("start=1000, nonsense, nothing=5");
        assert_eq!(partly, Timing { start: Duration::from_secs(1), ..Timing::default() });
    }

    /// A wait of zero is skipped like any bad value, not taken: a zero
    /// write timeout fails every handshake, a zero poll spins.
    #[test]
    fn a_zero_wait_is_skipped() {
        let zero = Timing::default().with("net_handshake=0,proc_poll=0,start=1000");
        assert_eq!(zero, Timing { start: Duration::from_secs(1), ..Timing::default() });
    }
}
