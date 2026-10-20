//! How long the daemon and its proxy wait for what may never come. A person
//! never sets these; a test does, so that proving "a silent guest is gone
//! after its wait" costs a second rather than ten.
//!
//! Not `clock.rs`: that one fakes time for the list's timers. These are
//! waits on other processes and on the network — a socket's deadline, a
//! child's exit — which a fake clock cannot move, so the test shortens the
//! wait itself.

use std::time::Duration;

/// The variable a test sets for a daemon or a proxy it runs as a program:
/// `login_shell=2000,start=1000`, milliseconds, any of the names below.
///
/// Read by the shipped program too, on purpose (D262): the tests run the
/// program a person runs, and no gate keeps a test build apart from it
/// (`cfg(test)` is off in an integration test's binary, a feature unifies
/// into it). Harmless: whoever can set it owns the daemon, and it moves
/// only how long that daemon waits on others.
pub const ENV: &str = "MOLF_TEST_TIMING";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Both handshakes of a phone's connection together, TLS and WebSocket,
    /// known certificate or not (MB5, D126).
    pub net_handshake: Duration,
    /// How long an unknown certificate has to send `Pair` once the
    /// handshake is done; anything else, or silence, ends the connection
    /// (MB4).
    pub guest_wait: Duration,
    /// How long the login shell may take to print its environment; a
    /// profile that waits for input (a conda prompt, a `read`) must not
    /// hang the daemon (D208).
    pub login_shell: Duration,
    /// How long, all told, the daemon's lock may stay free without a socket
    /// before the proxy says `failed`: a daemon that dies at start is not
    /// started again for ever (RM5).
    pub start: Duration,
    /// How often the folder of a shell without integration is read from the
    /// kernel (T14). Two equal readings are needed, so the list may lag a
    /// `cd` by up to twice this — which is why integration is the default
    /// and this is the fallback.
    pub proc_poll: Duration,
    /// How long a submitted message lies in the program's input before its
    /// Enter (D291): an agent's TUI takes a paste in as a paste for a moment
    /// after its last byte, and an Enter inside that moment becomes a line
    /// break of the message instead of sending it. Longer for a long text
    /// (`submit::settle`).
    pub submit_settle: Duration,
    /// How long the path of a file pasted into a submitted message may take
    /// to become the agent's `[Image #N]` before the message goes on
    /// without it (D365). Claude Code reads and scales the picture after
    /// the paste, and drops an Enter that comes meanwhile; the wait ends as
    /// soon as the picture is on the screen.
    pub submit_picture: Duration,
    /// How long an agent may take to draw a submitted message in its input
    /// line before the Enter goes in, and the message may stay there after
    /// the Enter before it is pressed once more — and as long again before
    /// the next message goes in all the same (D440). Claude Code holds an
    /// Enter that comes while it still takes a paste in and presses it
    /// itself once the paste is in; a next paste that comes sooner joins
    /// the first, and both go as one message. Each wait ends as soon as the
    /// line says so.
    pub submit_confirm: Duration,
    /// How long a server stopped from its port's chip has to let go of the
    /// port after SIGTERM before what still holds it gets SIGKILL (D432).
    pub port_grace: Duration,
    /// Startup consents after an account move; never watched indefinitely.
    pub move_startup: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            net_handshake: Duration::from_secs(10),
            guest_wait: Duration::from_secs(10),
            login_shell: Duration::from_secs(10),
            start: Duration::from_secs(10),
            proc_poll: Duration::from_secs(2),
            submit_settle: Duration::from_millis(200),
            submit_picture: Duration::from_secs(5),
            submit_confirm: Duration::from_millis(1500),
            port_grace: Duration::from_secs(3),
            move_startup: Duration::from_secs(20),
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
            "net_handshake={},guest_wait={},login_shell={},start={},proc_poll={},submit_settle={},submit_picture={},submit_confirm={},port_grace={},move_startup={}",
            ms(self.net_handshake),
            ms(self.guest_wait),
            ms(self.login_shell),
            ms(self.start),
            ms(self.proc_poll),
            ms(self.submit_settle),
            ms(self.submit_picture),
            ms(self.submit_confirm),
            ms(self.port_grace),
            ms(self.move_startup),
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
                "submit_settle" => &mut self.submit_settle,
                "submit_picture" => &mut self.submit_picture,
                "submit_confirm" => &mut self.submit_confirm,
                "port_grace" => &mut self.port_grace,
                "move_startup" => &mut self.move_startup,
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
