//! The link to one host's daemon (PR7, PR16, D222, D240): where it
//! stands, when it is tried and why not — for the window and the phone
//! alike — and, apart from it, what only one of them holds (D259).
//!
//! The link decides; it does nothing. Its holder's `apply` takes what
//! happened and answers with what to do, in the order to do it: connect,
//! wait so long, ask for the list. Time comes in as an event — a timer the
//! client set on the link's word has fired — and every try carries its
//! number: news of a try given up on is dropped here, by type, and not by
//! the client's care (D240).
//!
//! What differs between the clients is not asked by client. The common
//! link is [`Link`], with the [`Policy`] the client hands in, named by what
//! it decides. Around it, each client holds the parts it has, and only
//! those: the window's link ([`window::Link`]) has the seat at this
//! machine's daemon (A4), `ssh`'s questions (D213), a server put there
//! (D212) and the name given in "Add a host" (D218); the phone's
//! ([`phone::Link`]) has its trips to the background (MB7). An effect of a
//! part a client does not hold has no variant in its `Effect`: the phone
//! cannot be told to take a seat, and does not need to say it ignores it.
//! The window's link is the window's and the phone's the phone's — not a
//! generic over the kind of client, nor an `if` on it (D249): each holds
//! the common link and its own parts, and its `apply` composes them.

use std::time::{Duration, SystemTime};

use molf_proto::CallError;

use crate::retry::Retry;

/// The number of a try at the link. Grows with every try; news of an
/// earlier one is stale.
pub type Attempt = u64;

/// Attempts at starting the next daemon after a restart. The old one holds
/// its lock until its process is gone, and a new one started before that
/// steps aside; a failed attempt is tried again.
pub const RESTART_TRIES: u8 = 10;

/// The least pause between those attempts. A client that tries again at
/// once after a loss — the phone, `after_loss` zero — would otherwise spend
/// all ten within a few milliseconds, long before the next daemon is up,
/// and fall back to the pace of a host out of reach.
pub const RESTART_PAUSE: Duration = Duration::from_millis(500);

/// How long a daemon that said it is restarting may be away before its host
/// is shown as not connected: the next one takes its sessions over within
/// a second, and a flash of "Not connected" would be news of nothing
/// (DM13–DM20).
pub const RESTART_GRACE: Duration = Duration::from_secs(2);

/// How long after a restart a client starts no daemon of its own: it only
/// connects to whoever comes. Who restarted the daemon starts the next one,
/// of the build they meant — `molf --restart`, a window bringing its build
/// (DM20) — and a client of another build that started first would take
/// the lock from it (D313). After this the next daemon is anyone's to
/// start, as after any loss: a restarter that died midway leaves nobody.
pub const RESTART_HOLD: Duration = Duration::from_secs(10);

/// What a link is to its client, by what it decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// The daemon beside the client, which the client starts: this
    /// machine's, from the window. Failing to reach it leaves the client
    /// nothing to show, so it is said, not tried again behind it; the
    /// window's link holds the seat there for it (A4), and its stopping on
    /// purpose is molf switched off (D105).
    pub local: bool,
    /// A daemon stopped on purpose there can be started from here (the
    /// window's `ssh`), so it waits for the person's Start (PR16). A client
    /// that cannot start one goes on trying to reach it.
    pub can_start: bool,
    /// The system this client's server runs on (`uname -sm`), when it can
    /// put one on a host that has none (D212).
    pub install_on: Option<String>,
    /// The pause between the first tries at a host out of reach (D222).
    pub quick: Duration,
    /// How long after a link was lost the next try is made. Zero: at once —
    /// the phone's link is mostly lost to a change of network, and there is
    /// nothing to wait for (D238).
    pub after_loss: Duration,
    /// How long a link outlives its client's trip to the background (D126).
    pub grace: Duration,
    /// How long the list may take once the link is up, before the link is
    /// taken for broken: a half-open socket says nothing (MB7) — and a
    /// refused list, too, is then a broken link, tried again. `None`: the
    /// list is waited for as long as the connection lives, and a refusal is
    /// said (`NoSessionList`) and waits for the person, as the window does.
    pub list_wait: Option<Duration>,
}

/// Why a link could not be made. `Said` is `ssh`'s own last line — data,
/// shown as it came; everything else is molf's own reason, worded by the
/// client (D222).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// What `ssh` said last on its way out.
    Said(String),
    /// `ssh` itself could not be run.
    NoSsh(String),
    /// Nothing came back within the wait, and `ssh` said nothing.
    NoAnswer,
    /// The link closed before molf there said a word, and `ssh` said
    /// nothing.
    Closed,
    /// molf there could not start its daemon, with where its log is there,
    /// when the proxy named it.
    ServerFailed(Option<String>),
    /// molf there answered with something this build does not know.
    Unexpected,
    /// This machine's daemon of another build did not stop for this one.
    OldStayed(String),
    /// The link to the daemon there broke during the handshake.
    Daemon(String),
    /// This machine's daemon could not be reached, or its link broke during
    /// the handshake: the system's words.
    Here(String),
    /// This machine's daemon did not start — the system's words, when
    /// starting it failed — or left before it served (`None`); its log is
    /// `log`.
    HereNotStarted { detail: Option<String>, log: String },
    /// This machine's file could not be read or the copy not written.
    Copy(String),
    /// No address of the host answered (the phone).
    Unreachable(String),
    /// The daemon answered and would not let this client in: the phone's
    /// certificate is no longer paired there (D250).
    NotLetIn(String),
}

impl Failure {
    /// `ssh`'s own words, when that is what this is.
    pub fn said(&self) -> Option<&str> {
        match self {
            Failure::Said(said) => Some(said),
            _ => None,
        }
    }

    /// Not let in, as opposed to not getting through: trying again by
    /// itself would only fail, or ask, again (D213, D250). Only `ssh`'s own
    /// words say it did not let molf in; a daemon that refused the phone's
    /// handshake says it by the handshake.
    pub fn refused_sign_in(&self) -> bool {
        match self {
            Failure::Said(said) => {
                ["Permission denied", "Host key verification failed", "Too many authentication failures"]
                    .iter()
                    .any(|words| said.contains(words))
            }
            Failure::NotLetIn(_) => true,
            _ => false,
        }
    }
}

impl std::fmt::Display for Failure {
    /// For the log: the variant and its detail, for a developer.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Why another host's link was refused before the protocol (D204).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No `molf-server` of this build at `path` there (D202). `platform`
    /// is what `uname -sm` says, so the right build can be fetched.
    ServerMissing { build: String, platform: String, path: String },
    /// A daemon of another protocol runs there (D204), and this link did
    /// not replace it: only a client's first connection does (DM20).
    /// Replacing it ends nothing — its sessions live in holders.
    OtherBuild { daemon: String, this: String },
}

/// Where the link stands (PR7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Connected,
    /// Lost or out of reach; the next try is on its way.
    Reconnecting,
    /// Could not be made, and is not tried again by itself: this machine's
    /// daemon, or a host being tried from "Add a host".
    Failed(Failure),
    /// After a reconnect another window process holds the daemon's seat
    /// (A4): this one no longer hears of changes.
    SeatTaken,
    /// Connected, but the daemon did not send its list of sessions. `None`:
    /// it answered with something else.
    NoSessionList(Option<CallError>),
    /// The daemon there was stopped on purpose; it is not started again
    /// from here by itself (PR16).
    Stopped,
    /// The host cannot be served as it is (D202, D204).
    Refused(Refusal),
    /// Not let in — a refused key, a host key not trusted, a question
    /// answered no, a phone no longer paired. Not tried again by itself
    /// (D213, D250).
    SignInFailed(Failure),
    /// This build's server is being put over there (D212).
    Installing {
        /// Bytes over there so far, of `size`.
        sent: u64,
        size: u64,
        missing: Refusal,
    },
    /// The copy of the server did not get there (D245).
    InstallFailed {
        failure: Failure,
        missing: Refusal,
    },
    /// Let go while the client is out of sight (MB7); made again on its
    /// return.
    Paused,
}

/// A wait the link asked the client for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timer {
    /// The next try after try `.0` failed or was lost.
    Retry(Attempt),
    /// The list of try `.0` is late (`Policy::list_wait`).
    List(Attempt),
    /// A restart's quiet is over (`RESTART_GRACE`).
    Grace,
    /// A restart's hold on starting a daemon is over (`RESTART_HOLD`).
    Hold,
}

/// What happens to every link, whoever holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The client has the link: the first try.
    Start,
    /// The try reached a daemon: the connection is up.
    Reached(Attempt),
    Failed(Attempt, Failure, SystemTime),
    /// The connection of try `.0` closed; `intended` when its daemon said
    /// it was stopping.
    Closed {
        attempt: Attempt,
        intended: bool,
        at: SystemTime,
    },
    /// The daemon answered `Subscribe` with its state, or why not.
    Synced(Attempt, Result<(), Option<CallError>>, SystemTime),
    /// A wait the link asked for is over, at `.1`.
    Fired(Timer, SystemTime),
    /// The person asked for a try now — Try again, Start, Restart with
    /// `replace` (D204) — or the phone's tap on "Can't reach" (D250).
    TryNow {
        replace: bool,
    },
    /// The daemon said it restarts (`Update::Restarting`): its end is not
    /// molf's, and the next one is tried for (DM13–DM20).
    Restart,
    /// The client is going: nothing more is tried.
    Leaving,
}

/// What every link asks of its client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Start try `attempt`; with `replace`, a daemon of another build there
    /// is replaced by this one (D204, DM20). Without `start`, a client that
    /// could start a daemon only connects to one that is there
    /// (`RESTART_HOLD`).
    Connect { attempt: Attempt, replace: bool, start: bool },
    /// Fire `timer` back at the link after this long.
    Schedule(Timer, Duration),
    /// Let go of the connection now. Whatever it says after is stale.
    Disconnect,
    /// Ask for the list of sessions.
    Subscribe(Attempt),
    /// Where the link stands changed.
    Changed,
}

/// The link to one host: what every client's link has. Read by
/// anyone; changed only by its holder's `apply`, which composes it with the
/// holder's own parts.
#[derive(Debug)]
pub struct Link {
    policy: Policy,
    /// Being tried from "Add a host": not one of the client's until it
    /// answers (D221).
    trial: bool,
    state: LinkState,
    /// Tries in a row, since when away (D219), and why the last failed.
    retry: Retry<Failure>,
    /// The latest try.
    attempt: Attempt,
    /// The latest try is under way.
    trying: bool,
    /// The latest try reached a daemon and its connection is up.
    reached: bool,
    /// The next try replaces a daemon of another build there (D204).
    replace_next: bool,
    /// The daemon is being restarted: its end is not the end of molf.
    restarting: bool,
    restart_tries: u8,
    /// Within a restart's first seconds: shown as connected while it lasts.
    grace: bool,
    /// The grace's time is up while a reached daemon's list was on its
    /// way: it ends with the list, or with the connection that never
    /// brought it.
    grace_over: bool,
    /// Within `RESTART_HOLD` of a restart and not reached a daemon since:
    /// no daemon is started from here.
    hold: bool,
    /// The client is out of sight: what is lost stays lost until the
    /// return (MB7). A fact the phone's link sets; the window is never out
    /// of sight.
    away: bool,
    leaving: bool,
}

impl Link {
    fn new(policy: Policy, trial: bool) -> Self {
        Link {
            policy,
            trial,
            state: LinkState::Connecting,
            retry: Retry::default(),
            attempt: 0,
            trying: false,
            reached: false,
            replace_next: false,
            restarting: false,
            restart_tries: 0,
            grace: false,
            grace_over: false,
            hold: false,
            away: false,
            leaving: false,
        }
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn state(&self) -> &LinkState {
        &self.state
    }

    /// The list is in and the link serves: what calls wait for (W28).
    pub fn connected(&self) -> bool {
        self.state == LinkState::Connected
    }

    pub fn trial(&self) -> bool {
        self.trial
    }

    /// A try is under way now.
    pub fn trying(&self) -> bool {
        self.trying
    }

    /// A daemon said it is restarting a moment ago and is not back yet:
    /// its host is shown as it was (`RESTART_GRACE`).
    pub fn in_grace(&self) -> bool {
        self.grace && !self.connected()
    }

    pub fn attempt(&self) -> Attempt {
        self.attempt
    }

    /// Whether news of try `attempt` is still wanted.
    pub fn current(&self, attempt: Attempt) -> bool {
        attempt == self.attempt
    }

    pub fn tries(&self) -> u32 {
        self.retry.tries()
    }

    pub fn away_since(&self) -> Option<SystemTime> {
        self.retry.away_since()
    }

    pub fn last_said(&self) -> Option<&Failure> {
        self.retry.last_failure()
    }

    /// Whether a failure now is the next daemon of a restart not up yet,
    /// which is tried again without a word.
    pub fn restart_pending(&self) -> bool {
        self.restart_tries > 0
    }

    /// How a host tried from "Add a host" came out, once it has
    /// (D221): in once a daemon there answered — or once `ssh` let molf in
    /// and only molf itself is missing or of another build, which the
    /// client then says how to settle; out, with why.
    pub fn trial_outcome(&self) -> Option<Result<(), &Failure>> {
        match &self.state {
            LinkState::Connected | LinkState::Refused(_) | LinkState::InstallFailed { .. } => Some(Ok(())),
            LinkState::Failed(failure) | LinkState::SignInFailed(failure) => Some(Err(failure)),
            _ => None,
        }
    }

    /// Whether a try is under way, or due: what a question of `ssh` can
    /// belong to.
    fn trying_now(&self) -> bool {
        matches!(self.state, LinkState::Connecting | LinkState::Reconnecting | LinkState::Installing { .. })
    }

    /// A new try, replacing whatever try was running.
    fn connect(&mut self, out: &mut Vec<Effect>) {
        self.attempt += 1;
        self.trying = true;
        self.reached = false;
        let replace = std::mem::take(&mut self.replace_next);
        out.push(Effect::Connect { attempt: self.attempt, replace, start: !self.hold });
    }

    /// Asked for, or the way may be open again: at once, and quick tries
    /// again (D222).
    fn ask_again(&mut self, replace: bool, out: &mut Vec<Effect>) {
        self.replace_next |= replace;
        // The person's word, or a daemon of another build to replace:
        // whoever restarted the last one is not waited for.
        self.hold = false;
        self.state = LinkState::Connecting;
        self.retry.asked();
        self.connect(out);
    }

    /// The connection is let go; its own close, when it comes, is stale.
    fn drop_connection(&mut self, out: &mut Vec<Effect>) {
        out.push(Effect::Disconnect);
        self.reached = false;
        self.attempt += 1;
        self.end_grace_if_over();
    }

    /// A grace kept past its time for a list on its way ends when that
    /// connection does: bounded by the list's own wait, or the link's end.
    fn end_grace_if_over(&mut self) {
        if std::mem::take(&mut self.grace_over) {
            self.grace = false;
        }
    }

    /// The try reached a daemon.
    fn reached(&mut self) {
        self.trying = false;
        self.reached = true;
        self.restart_tries = 0;
        self.hold = false;
        self.retry.reached();
    }

    fn subscribe(&mut self, attempt: Attempt, out: &mut Vec<Effect>) {
        out.push(Effect::Subscribe(attempt));
        if let Some(wait) = self.policy.list_wait {
            out.push(Effect::Schedule(Timer::List(attempt), wait));
        }
    }

    /// The daemon's state came, or why not. A refusal the holder says itself is left
    /// in `NoSessionList`.
    fn synced(&mut self, synced: Result<(), Option<CallError>>, at: SystemTime, out: &mut Vec<Effect>) {
        match synced {
            Ok(()) => {
                self.state = LinkState::Connected;
                self.grace = false;
                self.grace_over = false;
            }
            // A client that waits as long as the connection lives says the
            // refusal: the daemon beside the window that will not list
            // leaves it nothing else to show.
            Err(error) if self.policy.list_wait.is_none() => {
                self.state = LinkState::NoSessionList(error);
                self.end_grace_if_over();
            }
            // A client that bounds the wait: a link that serves nothing is a
            // link that broke, tried again at the pace of one out of reach.
            Err(error) => {
                let reason = error.map_or_else(|| "no session list".to_string(), |e| e.to_string());
                self.list_failed(Failure::Daemon(reason), at, out);
            }
        }
    }

    /// The connection is up and the list did not come: let go, and tried
    /// again like a host out of reach.
    fn list_failed(&mut self, failure: Failure, at: SystemTime, out: &mut Vec<Effect>) {
        self.drop_connection(out);
        if self.away {
            self.retry.lost(at);
            self.state = LinkState::Paused;
            return;
        }
        self.state = LinkState::Reconnecting;
        let wait = self.retry.failed(self.policy.quick, failure, at);
        out.push(Effect::Schedule(Timer::Retry(self.attempt), wait));
    }

    /// The try failed. `said_no`: the person answered no to a question of
    /// it — the client's own word that it was not let in.
    fn failed(&mut self, attempt: Attempt, failure: Failure, at: SystemTime, said_no: bool, out: &mut Vec<Effect>) {
        self.trying = false;
        if self.restart_tries > 0 {
            // While held, nobody here starts the next daemon, so a try that
            // finds none is no news: the tries are counted from the end of
            // the hold, when this client may start one itself.
            if !self.hold {
                self.restart_tries -= 1;
            }
            self.state = LinkState::Reconnecting;
            out.push(Effect::Schedule(Timer::Retry(attempt), self.policy.after_loss.max(RESTART_PAUSE)));
        } else if self.policy.local {
            self.state = LinkState::Failed(failure);
        } else if said_no || failure.refused_sign_in() {
            self.state = LinkState::SignInFailed(failure);
        } else if self.trial {
            // Tried from "Add a host": what it said is the answer, and
            // nothing is tried again behind it.
            self.state = LinkState::Failed(failure);
        } else if self.away {
            self.retry.lost(at);
            self.state = LinkState::Paused;
        } else {
            // Out of reach is a state that passes: quickly at first, then
            // once a minute (D222).
            self.state = LinkState::Reconnecting;
            let wait = self.retry.failed(self.policy.quick, failure, at);
            out.push(Effect::Schedule(Timer::Retry(attempt), wait));
        }
    }

    /// The connection closed: whether it was on purpose, a restart's end
    /// aside.
    fn closing(&mut self, intended: bool) -> bool {
        self.reached = false;
        self.trying = false;
        self.end_grace_if_over();
        intended && !std::mem::take(&mut self.restarting)
    }

    /// What follows a close, once `closing` said whether it was on purpose.
    fn closed(&mut self, attempt: Attempt, intended: bool, at: SystemTime, out: &mut Vec<Effect>) {
        if intended && self.policy.can_start {
            // Stopped over there on purpose: not started again from here
            // behind the person's back (PR16).
            self.state = LinkState::Stopped;
            return;
        }
        self.retry.lost(at);
        if self.away {
            // Out of sight, a lost link stays lost until the return:
            // Android aborts a cached app's sockets, and would again (MB7).
            self.state = LinkState::Paused;
        } else if self.policy.after_loss.is_zero() {
            self.state = LinkState::Connecting;
            self.connect(out);
        } else {
            self.state = LinkState::Reconnecting;
            out.push(Effect::Schedule(Timer::Retry(attempt), self.policy.after_loss));
        }
    }

    fn fired(&mut self, timer: Timer, at: SystemTime, out: &mut Vec<Effect>) {
        match timer {
            Timer::Retry(attempt) => {
                if self.current(attempt) && !self.trying && self.state == LinkState::Reconnecting {
                    if self.away {
                        self.state = LinkState::Paused;
                    } else {
                        self.connect(out);
                    }
                }
            }
            Timer::List(attempt) => {
                if self.current(attempt) && self.reached && !self.connected() {
                    self.list_failed(Failure::NoAnswer, at, out);
                }
            }
            // A daemon reached and not yet listed is a moment from serving:
            // ending the grace now would draw "Not connected" for the few
            // milliseconds before its list (measured on the emulator,
            // 2026-10-23: 8 of 12 `molf --restart`, the connection up at
            // 2.000 s). The list ends the grace, or the connection's end.
            Timer::Grace if self.reached && !self.connected() => self.grace_over = true,
            Timer::Grace => self.grace = false,
            Timer::Hold => self.hold = false,
        }
    }

    fn try_now(&mut self, replace: bool, out: &mut Vec<Effect>) {
        if self.reached {
            self.drop_connection(out);
        }
        self.ask_again(replace, out);
    }

    fn restart(&mut self, out: &mut Vec<Effect>) {
        self.restarting = true;
        self.restart_tries = RESTART_TRIES;
        self.grace = true;
        self.grace_over = false;
        self.hold = true;
        out.push(Effect::Schedule(Timer::Grace, RESTART_GRACE));
        out.push(Effect::Schedule(Timer::Hold, RESTART_HOLD));
    }
}

pub mod held;
pub mod phone;
pub mod window;
