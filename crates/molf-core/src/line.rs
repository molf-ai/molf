//! The line to one computer's daemon (PR7, PR16, D222, D240): where it
//! stands, when it is tried and why not, the seat at this machine's daemon
//! (A4), a server put on another computer (D212), the questions of `ssh`
//! (D213), and the phone's trips to the background (MB7) — for the window
//! and the phone alike.
//!
//! The line decides; it does nothing. [`Line::apply`] takes what happened
//! and answers with what to do, in the order to do it: connect, wait so
//! long, ask for the seat or the list, put a server there, open a window,
//! quit. Time comes in as an event — a timer the client set on the line's
//! word has fired — and every try carries its number: news of a try given
//! up on is dropped here, by type, and not by the client's care (D240).
//!
//! What differs between the clients is not asked by client. It is the
//! [`Policy`] the client hands in, named by what it decides, and the events
//! it sends: only the phone goes to the background, only the window answers
//! `ssh`.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use molf_proto::CallError;

use crate::retry::Retry;

/// The number of a try at the line. Grows with every try; news of an
/// earlier one is stale.
pub type Attempt = u64;

/// Attempts at starting the next daemon after a restart. The old one holds
/// its lock until its process is gone, and a new one started before that
/// steps aside; a failed attempt is tried again.
pub const RESTART_TRIES: u8 = 10;

/// What a line is to its client, by what it decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// The daemon beside the client, which the client starts: this
    /// machine's, from the window. It holds a seat there (A4); its stopping
    /// on purpose is molf switched off (D105); and failing to reach it
    /// leaves the client nothing to show, so it is said in the window, not
    /// tried again behind it.
    pub local: bool,
    /// A daemon stopped on purpose there can be started from here (the
    /// window's `ssh`), so it waits for the person's Start (PR16). A client
    /// that cannot start one goes on trying to reach it.
    pub can_start: bool,
    /// The system this client's server runs on (`uname -sm`), when it can
    /// put one on a computer that has none (D212).
    pub install_on: Option<String>,
    /// The pause between the first tries at a computer out of reach (D222).
    pub quick: Duration,
    /// How long after a line was lost the next try is made. Zero: at once —
    /// the phone's line is mostly lost to a change of network, and there is
    /// nothing to wait for (D238).
    pub after_loss: Duration,
    /// How long a line outlives its client's trip to the background (D126).
    pub grace: Duration,
    /// How long the list may take once the line is up, before the line is
    /// taken for broken: a half-open socket says nothing (MB7) — and a
    /// refused list, too, is then a broken line, tried again. `None`: the
    /// list is waited for as long as the connection lives, and a refusal is
    /// said (`NoSessionList`) and waits for the person, as the window does.
    pub list_wait: Option<Duration>,
}

/// Why a line could not be made. `Said` is `ssh`'s own last line — data,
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
    /// The line closed before molf there said a word, and `ssh` said
    /// nothing.
    Closed,
    /// molf there could not start its daemon, with where its log is there,
    /// when the proxy named it.
    ServerFailed(Option<String>),
    /// molf there answered with something this build does not know.
    Unexpected,
    /// This machine's daemon of another build did not stop for this one.
    OldStayed(String),
    /// The line to the daemon there broke during the handshake.
    Daemon(String),
    /// This machine's daemon could not be reached or started, or its line
    /// broke during the handshake.
    Here(String),
    /// This machine's file could not be read or the copy not written.
    Copy(String),
    /// No address of the computer answered (the phone).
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

/// Why another computer's line was refused before the protocol (D204).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No `molf-server` of this build at `path` there (D202). `platform`
    /// is what `uname -sm` says, so the right build can be fetched.
    ServerMissing { build: String, platform: String, path: String },
    /// A daemon of another build runs there (D204), with this many
    /// sessions; `None` where they could not be read (D223).
    OtherBuild { daemon: String, this: String, sessions: Option<usize> },
}

/// Where the line stands (PR7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Connected,
    /// Lost or out of reach; the next try is on its way.
    Reconnecting,
    /// Could not be made, and is not tried again by itself: this machine's
    /// daemon, or a computer being tried from "Add a computer".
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
    /// The computer cannot be served as it is (D202, D204).
    Refused(Refusal),
    /// Not let in — a refused key, a host key not trusted, a question
    /// answered no, a phone no longer paired. Not tried again by itself
    /// (D213, D250).
    SignInFailed(Failure),
    /// This build's server is being put over there (D212).
    Installing {
        done: u8,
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

/// What the seat's daemon answered to the window asking for it (A4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    Taken,
    /// Another window process holds it. `restored`: this one already shows
    /// its windows, and keeps them, silent; otherwise it hands its request
    /// over and leaves.
    HeldElsewhere {
        restored: bool,
    },
    /// The line went down before the answer; its close brings the retry.
    LineDown,
}

/// A window another `molf` asked for (A4): in a folder, or the last one
/// raised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub request_id: String,
    pub cwd: Option<PathBuf>,
}

/// A wait the line asked the client for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timer {
    /// The next try after try `.0` failed or was lost.
    Retry(Attempt),
    /// The end of trip `.0` to the background's grace (D126).
    Grace(u64),
    /// The list of try `.0` is late (`Policy::list_wait`).
    List(Attempt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The client has the line: the first try.
    Start,
    /// The try reached a daemon: the connection is up.
    Reached(Attempt),
    Failed(Attempt, Failure, SystemTime),
    /// The try's computer answered and cannot be served as it is.
    Refused(Attempt, Refusal),
    /// The connection of try `.0` closed; `intended` when its daemon said
    /// it was stopping.
    Closed {
        attempt: Attempt,
        intended: bool,
        at: SystemTime,
    },
    /// The daemon said it is stopping on purpose.
    ShuttingDown,
    Seat(Attempt, Seat),
    /// The list of sessions came, or why not.
    Listed(Attempt, Result<(), Option<CallError>>, SystemTime),
    Installing {
        sent: u64,
        size: u64,
    },
    Installed(Result<(), Failure>),
    /// A wait the line asked for is over, at `.1`.
    Fired(Timer, SystemTime),
    /// The person asked for a try now — Try again, Start, Restart with
    /// `replace` (D204) — or the phone's tap on "Can't reach" (D250).
    TryNow {
        replace: bool,
    },
    /// "Restart the daemon" from the settings: its end is not molf's, and
    /// the next one is tried for (C13).
    Restart,
    /// The computer tried from "Add a computer" answered and is one of the
    /// client's now, to be called `name` in its `daemon.json` (D218, D221).
    Adopted {
        name: Option<String>,
    },
    /// `ssh` asks a question of this computer's (D213).
    Question,
    /// A question was answered; `no` when the person said no.
    Answered {
        no: bool,
    },
    /// Another `molf` handed over a window (A4).
    OpenAsked(OpenRequest),
    /// The client went out of sight (MB7).
    Backgrounded,
    /// The client is back in front.
    Foreground,
    /// The network under the client changed (MB7): a socket may only look
    /// open.
    NetworkChanged,
    /// The ping of try `.0` on the return was answered, or not.
    Pinged(Attempt, bool),
    /// The client is going: nothing more is tried.
    Leaving,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Start try `attempt`; with `replace`, a daemon of another build there
    /// is stopped for this one (D204).
    Connect {
        attempt: Attempt,
        replace: bool,
    },
    /// Fire `timer` back at the line after this long.
    Schedule(Timer, Duration),
    /// Let go of the connection now. Whatever it says after is stale.
    Disconnect,
    /// Ask for the seat (A4).
    TakeSeat(Attempt),
    /// Ask for the list of sessions.
    Subscribe(Attempt),
    /// Prove the connection alive (MB7).
    Ping(Attempt),
    /// Every showing attached again for a full screen: all of them after a
    /// new connection (`whole`), the ones let go for the background after a
    /// return.
    Resume {
        whole: bool,
    },
    /// Every showing let go for the background (MB7): the daemon stops
    /// sending screens; the copies stay for the return.
    Detach,
    /// Put this build's server at the path over there (D212).
    Install(String),
    /// Tell the daemon there its name (D218).
    GiveName(String),
    /// Another window process has the seat: hand the start over and leave.
    HandOver,
    OpenWindow(OpenRequest),
    /// molf is switched off: the client ends.
    Quit,
    /// Without a window yet, the first opens to say why; `list` shows its
    /// session list, where what is asked is said (D211).
    ShowWindow {
        list: bool,
    },
    /// The try is over: its questions are answered no.
    CloseQuestions,
    /// Show the question just asked (D213).
    Ask,
    /// Answer it no at once: nobody tries the line it was asked for.
    Decline,
    /// Whether a question of this line is open: the try's wait for its
    /// first word stands still while one is.
    Asking(bool),
    /// The line went down before the seat was answered, the first time
    /// since the last seat taken: worth a line in the log.
    SeatLost,
    /// Where the line stands changed.
    Changed,
}

/// The line to one computer.
#[derive(Debug)]
pub struct Line {
    policy: Policy,
    /// Being tried from "Add a computer": not one of the client's until it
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
    /// A daemon of another build with no sessions may be replaced without a
    /// question until the line first reaches a daemon, once (D223).
    quiet_replace: bool,
    /// A server was put there in this run (D212): once, so a copy that does
    /// not serve does not loop.
    installed: bool,
    /// The person answered no to a question of the try now running.
    said_no: bool,
    /// Questions of this line open in the window.
    questions: u32,
    /// The name given in "Add a computer", until a daemon there answers.
    name_to_give: Option<String>,
    /// Windows other `molf` asked for before the list came.
    opens_waiting: Vec<OpenRequest>,
    /// Said that the line went down before the seat was answered.
    told_seat_lost: bool,
    /// The client is out of sight.
    background: bool,
    /// Trips to the background, so the end of an old trip's grace is
    /// nothing.
    trips: u64,
    /// A connection made while out of sight: nothing was attached on it,
    /// so the return attaches every showing, not only the ones let go.
    owed_whole: bool,
    leaving: bool,
}

impl Line {
    pub fn new(policy: Policy, trial: bool) -> Self {
        Line {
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
            quiet_replace: true,
            installed: false,
            said_no: false,
            questions: 0,
            name_to_give: None,
            opens_waiting: Vec::new(),
            told_seat_lost: false,
            background: false,
            trips: 0,
            owed_whole: false,
            leaving: false,
        }
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn state(&self) -> &LinkState {
        &self.state
    }

    /// The list is in and the line serves: what calls wait for (W28).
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

    /// How a computer tried from "Add a computer" came out, once it has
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

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.leaving {
            return out;
        }
        let before = self.state.clone();
        self.take(event, &mut out);
        if self.state != before {
            out.push(Effect::Changed);
        }
        out
    }

    fn take(&mut self, event: Event, out: &mut Vec<Effect>) {
        match event {
            Event::Start => self.connect(out),
            Event::Reached(attempt) if self.current(attempt) => self.reached(attempt, out),
            Event::Failed(attempt, failure, at) if self.current(attempt) => self.failed(attempt, failure, at, out),
            Event::Refused(attempt, refusal) if self.current(attempt) => self.refused(refusal, out),
            Event::Closed { attempt, intended, at } if self.current(attempt) => self.closed(attempt, intended, at, out),
            Event::Seat(attempt, seat) if self.current(attempt) && self.reached => self.seat(attempt, seat, out),
            Event::Listed(attempt, listed, at) if self.current(attempt) && self.reached => self.listed(listed, at, out),
            Event::Pinged(attempt, alive) if self.current(attempt) && self.reached => {
                if alive {
                    // Gone to the background again meanwhile: the screens
                    // wait for the next return's ping.
                    if !self.background {
                        out.push(Effect::Resume { whole: std::mem::take(&mut self.owed_whole) });
                    }
                } else {
                    self.drop_connection(out);
                    self.ask_again(false, out);
                }
            }
            // News of a try that is over says nothing about the one now.
            Event::Reached(_)
            | Event::Failed(..)
            | Event::Refused(..)
            | Event::Closed { .. }
            | Event::Seat(..)
            | Event::Listed(..)
            | Event::Pinged(..) => {}
            Event::ShuttingDown => {
                if self.policy.local && !self.restarting {
                    out.push(Effect::Quit);
                }
            }
            Event::Installing { sent, size } => {
                if let LinkState::Installing { done, .. } = &mut self.state {
                    *done = (sent * 100 / size.max(1)).min(100) as u8;
                }
            }
            Event::Installed(outcome) => self.installed(outcome, out),
            Event::Fired(Timer::Retry(attempt), _) => {
                if self.current(attempt) && !self.trying && self.state == LinkState::Reconnecting {
                    if self.background {
                        self.state = LinkState::Paused;
                    } else {
                        self.connect(out);
                    }
                }
            }
            Event::Fired(Timer::List(attempt), at) => {
                if self.current(attempt) && self.reached && !self.connected() {
                    self.list_failed(Failure::NoAnswer, at, out);
                }
            }
            Event::Fired(Timer::Grace(trip), _) => {
                if trip == self.trips && self.background && self.reached {
                    self.drop_connection(out);
                    self.state = LinkState::Paused;
                }
            }
            Event::TryNow { replace } => {
                // A copy that failed is made again: the try that follows
                // finds the server missing and puts it there anew (D245).
                if matches!(self.state, LinkState::InstallFailed { .. }) {
                    self.installed = false;
                }
                if self.reached {
                    self.drop_connection(out);
                }
                self.ask_again(replace, out);
            }
            Event::Restart => {
                self.restarting = true;
                self.restart_tries = RESTART_TRIES;
            }
            Event::Adopted { name } => {
                self.trial = false;
                if let Some(name) = name {
                    if self.connected() {
                        out.push(Effect::GiveName(name));
                    } else {
                        self.name_to_give = Some(name);
                    }
                }
            }
            Event::Question => {
                // A question of a try that is over — an `ssh` killed by the
                // next one, asking late — has nobody waiting for its answer.
                if self.trying_now() {
                    self.questions += 1;
                    out.push(Effect::Ask);
                    if self.questions == 1 {
                        out.push(Effect::Asking(true));
                    }
                } else {
                    out.push(Effect::Decline);
                }
            }
            Event::Answered { no } => {
                if self.questions > 0 {
                    self.said_no |= no;
                    self.questions -= 1;
                    if self.questions == 0 {
                        out.push(Effect::Asking(false));
                    }
                }
            }
            Event::OpenAsked(request) => {
                if !self.policy.local {
                    return;
                }
                // The seat is taken before the list is asked for, so another
                // `molf` can hand its request over in between: honoured now
                // it would open a window into a layout not yet restored.
                if matches!(self.state, LinkState::Connecting | LinkState::Reconnecting) {
                    self.opens_waiting.push(request);
                } else {
                    out.push(Effect::OpenWindow(request));
                }
            }
            Event::Backgrounded => {
                self.background = true;
                self.trips += 1;
                out.push(Effect::Detach);
                if self.reached {
                    out.push(Effect::Schedule(Timer::Grace(self.trips), self.policy.grace));
                }
            }
            Event::Foreground => {
                self.background = false;
                // The trip is over: its grace is nothing.
                self.trips += 1;
                if self.reached {
                    // A half-open socket on Android says it is open and is
                    // not (MB7): the answer is what proves it.
                    out.push(Effect::Ping(self.attempt));
                } else if matches!(self.state, LinkState::Paused | LinkState::Reconnecting) && !self.trying {
                    // A computer away all this while may be back.
                    self.ask_again(false, out);
                }
            }
            Event::NetworkChanged => {
                let held = self.reached;
                if held {
                    self.drop_connection(out);
                }
                if self.background {
                    if !self.trying {
                        self.state = LinkState::Paused;
                    }
                } else if held
                    || matches!(self.state, LinkState::Paused | LinkState::Reconnecting | LinkState::Connecting)
                {
                    self.ask_again(false, out);
                }
            }
            Event::Leaving => self.leaving = true,
        }
    }

    /// A new try, replacing whatever try was running: its questions close.
    fn connect(&mut self, out: &mut Vec<Effect>) {
        self.end_try(out);
        self.attempt += 1;
        self.trying = true;
        self.reached = false;
        out.push(Effect::Connect { attempt: self.attempt, replace: std::mem::take(&mut self.replace_next) });
    }

    /// Asked for, or the way may be open again: at once, and quick tries
    /// again (D222).
    fn ask_again(&mut self, replace: bool, out: &mut Vec<Effect>) {
        self.replace_next |= replace;
        self.state = LinkState::Connecting;
        self.retry.asked();
        self.connect(out);
    }

    /// The connection is let go; its own close, when it comes, is stale.
    fn drop_connection(&mut self, out: &mut Vec<Effect>) {
        out.push(Effect::Disconnect);
        self.reached = false;
        self.owed_whole = false;
        self.attempt += 1;
    }

    /// The try is over: what its `ssh` asked closes, and a no said to it is
    /// read once — the answer.
    fn end_try(&mut self, out: &mut Vec<Effect>) -> bool {
        if self.questions > 0 {
            self.questions = 0;
            out.push(Effect::CloseQuestions);
            out.push(Effect::Asking(false));
        }
        std::mem::take(&mut self.said_no)
    }

    fn reached(&mut self, attempt: Attempt, out: &mut Vec<Effect>) {
        self.end_try(out);
        self.trying = false;
        self.reached = true;
        self.restart_tries = 0;
        self.retry.reached();
        if self.background {
            out.push(Effect::Schedule(Timer::Grace(self.trips), self.policy.grace));
        }
        if self.policy.local {
            // The seat first (A4): of two window processes started at the
            // same moment, one keeps the windows, the other hands over.
            out.push(Effect::TakeSeat(attempt));
            return;
        }
        if let Some(name) = self.name_to_give.take() {
            out.push(Effect::GiveName(name));
        }
        self.subscribe(attempt, out);
    }

    fn subscribe(&mut self, attempt: Attempt, out: &mut Vec<Effect>) {
        out.push(Effect::Subscribe(attempt));
        if let Some(wait) = self.policy.list_wait {
            out.push(Effect::Schedule(Timer::List(attempt), wait));
        }
    }

    fn seat(&mut self, attempt: Attempt, seat: Seat, out: &mut Vec<Effect>) {
        match seat {
            Seat::Taken => {
                self.told_seat_lost = false;
                self.subscribe(attempt, out);
            }
            // Only the daemon's own refusal means another process holds the
            // seat: reading the line going down as a lost seat would stop
            // the reconnecting for good.
            Seat::LineDown => {
                if !std::mem::replace(&mut self.told_seat_lost, true) {
                    out.push(Effect::SeatLost);
                }
            }
            Seat::HeldElsewhere { restored: true } => self.state = LinkState::SeatTaken,
            Seat::HeldElsewhere { restored: false } => out.push(Effect::HandOver),
        }
    }

    fn listed(&mut self, listed: Result<(), Option<CallError>>, at: SystemTime, out: &mut Vec<Effect>) {
        match listed {
            Ok(()) => {
                self.state = LinkState::Connected;
                self.quiet_replace = false;
                // Out of sight no screen is wanted: the return's ping
                // attaches them.
                if self.background {
                    self.owed_whole = true;
                } else {
                    out.push(Effect::Resume { whole: true });
                }
            }
            // The daemon beside the window that will not list is said: the
            // window has nothing else to show.
            Err(error) if self.policy.list_wait.is_none() => {
                self.state = LinkState::NoSessionList(error);
                if self.policy.local {
                    out.push(Effect::ShowWindow { list: false });
                }
            }
            // A client that bounds the wait: a line that serves nothing is a
            // line that broke, tried again at the pace of one out of reach.
            Err(error) => {
                let reason = error.map_or_else(|| "no session list".to_string(), |e| e.to_string());
                self.list_failed(Failure::Daemon(reason), at, out);
            }
        }
        // Honoured now the list is in, or will never be.
        out.extend(self.opens_waiting.drain(..).map(Effect::OpenWindow));
    }

    /// The connection is up and the list did not come: let go, and tried
    /// again like a computer out of reach.
    fn list_failed(&mut self, failure: Failure, at: SystemTime, out: &mut Vec<Effect>) {
        self.drop_connection(out);
        if self.background {
            self.retry.lost(at);
            self.state = LinkState::Paused;
            return;
        }
        self.state = LinkState::Reconnecting;
        let wait = self.retry.failed(self.policy.quick, failure, at);
        out.push(Effect::Schedule(Timer::Retry(self.attempt), wait));
    }

    fn failed(&mut self, attempt: Attempt, failure: Failure, at: SystemTime, out: &mut Vec<Effect>) {
        let said_no = self.end_try(out);
        self.trying = false;
        if self.restart_tries > 0 {
            self.restart_tries -= 1;
            self.state = LinkState::Reconnecting;
            out.push(Effect::Schedule(Timer::Retry(attempt), self.policy.after_loss));
        } else if self.policy.local {
            self.state = LinkState::Failed(failure);
            out.push(Effect::ShowWindow { list: false });
        } else if said_no || failure.refused_sign_in() {
            self.state = LinkState::SignInFailed(failure);
        } else if self.trial {
            // Tried from "Add a computer": what it said is the answer, and
            // nothing is tried again behind it.
            self.state = LinkState::Failed(failure);
        } else if self.background {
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

    fn refused(&mut self, refusal: Refusal, out: &mut Vec<Effect>) {
        self.end_try(out);
        self.trying = false;
        if let Refusal::ServerMissing { platform, path, .. } = &refusal
            && self.policy.install_on.as_ref() == Some(platform)
            && !self.installed
        {
            // Missing, and this machine's server runs there: put there,
            // once a run, rather than asked for (D212).
            self.installed = true;
            out.push(Effect::Install(path.clone()));
            self.state = LinkState::Installing { done: 0, missing: refusal };
            return;
        }
        // A daemon of another build with no sessions before this line first
        // reached a daemon: nothing of the person's goes with it, so it is
        // replaced without a question (D223).
        if matches!(refusal, Refusal::OtherBuild { sessions: Some(0), .. }) && self.quiet_replace {
            self.quiet_replace = false;
            return self.ask_again(true, out);
        }
        self.state = LinkState::Refused(refusal);
        if self.policy.local {
            out.push(Effect::ShowWindow { list: true });
        }
    }

    fn closed(&mut self, attempt: Attempt, intended: bool, at: SystemTime, out: &mut Vec<Effect>) {
        self.reached = false;
        self.trying = false;
        let intended = intended && !std::mem::take(&mut self.restarting);
        if intended && self.policy.local {
            // Normally `ShuttingDown` has closed everything already; this is
            // the same end for a daemon whose last words were lost.
            out.push(Effect::Quit);
            return;
        }
        if intended && self.policy.can_start {
            // Stopped over there on purpose: not started again from here
            // behind the person's back (PR16).
            self.state = LinkState::Stopped;
            return;
        }
        self.retry.lost(at);
        if self.background {
            // Out of sight, a lost line stays lost until the return:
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

    fn installed(&mut self, outcome: Result<(), Failure>, out: &mut Vec<Effect>) {
        let LinkState::Installing { missing, .. } = &self.state else { return };
        let missing = missing.clone();
        self.end_try(out);
        match outcome {
            Ok(()) => {
                self.state = LinkState::Connecting;
                self.connect(out);
            }
            Err(failure) => self.state = LinkState::InstallFailed { failure, missing },
        }
    }
}

#[cfg(test)]
mod tests;
