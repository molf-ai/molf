//! The window's line: the common line and the parts only the window
//! holds — the seat at this machine's daemon (A4), the questions of `ssh`
//! (D213), a server put on a computer that has none (D212) and a daemon of
//! another build there (D204, D223), and the name given in "Add a
//! computer" (D218). The phone holds none of them, and its line has no
//! word for them.
//!
//! Only this machine's line holds the seat: of the window's lines it alone
//! is `Policy::local`. Another computer's holds `ssh`'s questions and its
//! copy; this machine's never gets a question, and its daemon is never
//! copied anywhere — its `install_on` is `None`.

use std::{path::PathBuf, time::SystemTime};

use molf_proto::CallError;

use super::{Attempt, Failure, LinkState, Policy, Refusal};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// What happens to every line.
    Line(super::Event),
    /// The try's computer answered and cannot be served as it is (D204).
    Refused(Attempt, Refusal),
    Seat(Attempt, Seat),
    /// Another `molf` handed over a window (A4).
    OpenAsked(OpenRequest),
    /// The daemon said it is stopping on purpose.
    ShuttingDown,
    /// `ssh` asks a question of this computer's (D213).
    Question,
    /// A question was answered; `no` when the person said no.
    Answered {
        no: bool,
    },
    Installing {
        sent: u64,
        size: u64,
    },
    Installed(Result<(), Failure>),
    /// The computer tried from "Add a computer" answered and is one of the
    /// client's now, to be called `name` in its `daemon.json` (D218, D221).
    Adopted {
        name: Option<String>,
    },
}

impl From<super::Event> for Event {
    fn from(event: super::Event) -> Self {
        Event::Line(event)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// What every line asks.
    Line(super::Effect),
    /// Ask for the seat (A4).
    TakeSeat(Attempt),
    /// Another window process has the seat: hand the start over and leave.
    HandOver,
    /// The line went down before the seat was answered, the first time
    /// since the last seat taken: worth a line in the log.
    SeatLost,
    OpenWindow(OpenRequest),
    /// molf is switched off: the window ends.
    Quit,
    /// Without a window yet, the first opens to say why; `list` shows its
    /// session list, where what is asked is said (D211).
    ShowWindow {
        list: bool,
    },
    /// Show the question just asked (D213).
    Ask,
    /// Answer the question just asked no at once: nobody tries the line it
    /// was asked for.
    Decline,
    /// Whether a question of this line is open: the try's wait for its
    /// first word stands still while one is.
    Asking(bool),
    /// The try is over: its questions are answered no.
    CloseQuestions,
    /// Put this build's server at the path over there (D212).
    Install(String),
    /// Tell the daemon there its name (D218).
    GiveName(String),
}

/// The seat at this machine's daemon, held by its line alone.
#[derive(Debug, Default)]
struct Held {
    /// Windows other `molf` asked for before the list came.
    opens_waiting: Vec<OpenRequest>,
    /// Said that the line went down before the seat was answered.
    told_lost: bool,
}

/// `ssh`'s questions of the try now running.
#[derive(Debug, Default)]
struct Questions {
    open: u32,
    /// The person answered no to one of them.
    said_no: bool,
}

impl Questions {
    /// The try is over: what its `ssh` asked closes, and a no said to it is
    /// read once — the answer.
    fn close(&mut self, out: &mut Vec<Effect>) -> bool {
        if self.open > 0 {
            self.open = 0;
            out.push(Effect::CloseQuestions);
            out.push(Effect::Asking(false));
        }
        std::mem::take(&mut self.said_no)
    }
}

/// What is put on the computer and said to it.
#[derive(Debug)]
struct Copy {
    /// A server was put there in this run (D212): once, so a copy that does
    /// not serve does not loop.
    installed: bool,
    /// A daemon of another build with no sessions may be replaced without a
    /// question until the line first reaches a daemon, once (D223).
    quiet_replace: bool,
    /// The name given in "Add a computer", until a daemon there answers.
    name_to_give: Option<String>,
}

/// The line to one computer, as the window holds it.
#[derive(Debug)]
pub struct Line {
    line: super::Line,
    /// This machine's line only.
    seat: Option<Held>,
    questions: Questions,
    copy: Copy,
}

/// The common line, read through the window's: where it stands, its tries.
/// Read only — every change goes through [`Line::apply`], which keeps the
/// parts in step with it.
impl std::ops::Deref for Line {
    type Target = super::Line;
    fn deref(&self) -> &super::Line {
        &self.line
    }
}

impl Line {
    pub fn new(policy: Policy, trial: bool) -> Self {
        Line {
            seat: policy.local.then(Held::default),
            line: super::Line::new(policy, trial),
            questions: Questions::default(),
            copy: Copy { installed: false, quiet_replace: true, name_to_give: None },
        }
    }

    pub fn apply(&mut self, event: impl Into<Event>) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.line.leaving {
            return out;
        }
        let before = self.line.state.clone();
        self.take(event.into(), &mut out);
        if self.line.state != before {
            out.push(Effect::Line(super::Effect::Changed));
        }
        out
    }

    /// The common line's step, carried into the window's effects: a new
    /// try closes the questions of the one before (D213).
    fn common(&mut self, out: &mut Vec<Effect>, step: impl FnOnce(&mut super::Line, &mut Vec<super::Effect>)) {
        let mut effects = Vec::new();
        step(&mut self.line, &mut effects);
        for effect in effects {
            if matches!(effect, super::Effect::Connect { .. }) {
                self.questions.close(out);
            }
            out.push(Effect::Line(effect));
        }
    }

    fn take(&mut self, event: Event, out: &mut Vec<Effect>) {
        let current = |line: &super::Line, attempt| line.current(attempt);
        match event {
            Event::Line(event) => self.line_event(event, out),
            Event::Refused(attempt, refusal) if current(&self.line, attempt) => self.refused(refusal, out),
            Event::Seat(attempt, seat) if current(&self.line, attempt) && self.line.reached => {
                self.seat(attempt, seat, out)
            }
            // News of a try that is over says nothing about the one now.
            Event::Refused(..) | Event::Seat(..) => {}
            Event::OpenAsked(request) => {
                let Some(held) = &mut self.seat else { return };
                // The seat is taken before the list is asked for, so another
                // `molf` can hand its request over in between: honoured now
                // it would open a window into a layout not yet restored.
                if matches!(self.line.state, LinkState::Connecting | LinkState::Reconnecting) {
                    held.opens_waiting.push(request);
                } else {
                    out.push(Effect::OpenWindow(request));
                }
            }
            Event::ShuttingDown => {
                if self.seat.is_some() && !self.line.restarting {
                    out.push(Effect::Quit);
                }
            }
            Event::Question => {
                // A question of a try that is over — an `ssh` killed by the
                // next one, asking late — has nobody waiting for its answer.
                if self.line.trying_now() {
                    self.questions.open += 1;
                    out.push(Effect::Ask);
                    if self.questions.open == 1 {
                        out.push(Effect::Asking(true));
                    }
                } else {
                    out.push(Effect::Decline);
                }
            }
            Event::Answered { no } => {
                if self.questions.open > 0 {
                    self.questions.said_no |= no;
                    self.questions.open -= 1;
                    if self.questions.open == 0 {
                        out.push(Effect::Asking(false));
                    }
                }
            }
            Event::Installing { sent, size } => {
                if let LinkState::Installing { done, .. } = &mut self.line.state {
                    *done = (sent * 100 / size.max(1)).min(100) as u8;
                }
            }
            Event::Installed(outcome) => self.installed(outcome, out),
            Event::Adopted { name } => {
                self.line.trial = false;
                if let Some(name) = name {
                    if self.line.connected() {
                        out.push(Effect::GiveName(name));
                    } else {
                        self.copy.name_to_give = Some(name);
                    }
                }
            }
        }
    }

    fn line_event(&mut self, event: super::Event, out: &mut Vec<Effect>) {
        use super::Event as E;
        let line = &self.line;
        match event {
            E::Start => self.common(out, super::Line::connect),
            E::Reached(attempt) if line.current(attempt) => self.reached(attempt, out),
            E::Failed(attempt, failure, at) if line.current(attempt) => {
                let said_no = self.questions.close(out);
                self.common(out, |line, out| line.failed(attempt, failure, at, said_no, out));
                if self.seat.is_some() && matches!(self.line.state, LinkState::Failed(_)) {
                    out.push(Effect::ShowWindow { list: false });
                }
            }
            E::Closed { attempt, intended, at } if line.current(attempt) => {
                let intended = self.line.closing(intended);
                if intended && self.seat.is_some() {
                    // Normally `ShuttingDown` has closed everything already;
                    // this is the same end for a daemon whose last words
                    // were lost.
                    out.push(Effect::Quit);
                    return;
                }
                self.common(out, |line, out| line.closed(attempt, intended, at, out));
            }
            E::Synced(attempt, synced, at) if line.current(attempt) && line.reached => self.synced(synced, at, out),
            // News of a try that is over says nothing about the one now.
            E::Reached(_) | E::Failed(..) | E::Closed { .. } | E::Synced(..) => {}
            E::Fired(timer, at) => self.common(out, |line, out| line.fired(timer, at, out)),
            E::TryNow { replace } => {
                // A copy that failed is made again: the try that follows
                // finds the server missing and puts it there anew (D245).
                if matches!(self.line.state, LinkState::InstallFailed { .. }) {
                    self.copy.installed = false;
                }
                self.common(out, |line, out| line.try_now(replace, out));
            }
            E::Restart => self.line.restart(),
            E::Leaving => self.line.leaving = true,
        }
    }

    fn reached(&mut self, attempt: Attempt, out: &mut Vec<Effect>) {
        self.questions.close(out);
        self.line.reached();
        if self.seat.is_some() {
            // The seat first (A4): of two window processes started at the
            // same moment, one keeps the windows, the other hands over.
            out.push(Effect::TakeSeat(attempt));
            return;
        }
        if let Some(name) = self.copy.name_to_give.take() {
            out.push(Effect::GiveName(name));
        }
        self.common(out, |line, out| line.subscribe(attempt, out));
    }

    fn seat(&mut self, attempt: Attempt, seat: Seat, out: &mut Vec<Effect>) {
        let Some(held) = &mut self.seat else { return };
        match seat {
            Seat::Taken => {
                held.told_lost = false;
                self.common(out, |line, out| line.subscribe(attempt, out));
            }
            // Only the daemon's own refusal means another process holds the
            // seat: reading the line going down as a lost seat would stop
            // the reconnecting for good.
            Seat::LineDown => {
                if !std::mem::replace(&mut held.told_lost, true) {
                    out.push(Effect::SeatLost);
                }
            }
            Seat::HeldElsewhere { restored: true } => self.line.state = LinkState::SeatTaken,
            Seat::HeldElsewhere { restored: false } => out.push(Effect::HandOver),
        }
    }

    fn synced(&mut self, synced: Result<(), Option<CallError>>, at: SystemTime, out: &mut Vec<Effect>) {
        if synced.is_ok() {
            self.copy.quiet_replace = false;
        }
        self.common(out, |line, out| line.synced(synced, at, out));
        if self.seat.is_some() && matches!(self.line.state, LinkState::NoSessionList(_)) {
            out.push(Effect::ShowWindow { list: false });
        }
        // Honoured now the list is in, or will never be.
        if let Some(held) = &mut self.seat {
            out.extend(held.opens_waiting.drain(..).map(Effect::OpenWindow));
        }
    }

    fn refused(&mut self, refusal: Refusal, out: &mut Vec<Effect>) {
        self.questions.close(out);
        self.line.trying = false;
        if let Refusal::ServerMissing { platform, path, .. } = &refusal
            && self.line.policy.install_on.as_ref() == Some(platform)
            && !self.copy.installed
        {
            // Missing, and this machine's server runs there: put there,
            // once a run, rather than asked for (D212).
            self.copy.installed = true;
            out.push(Effect::Install(path.clone()));
            self.line.state = LinkState::Installing { done: 0, missing: refusal };
            return;
        }
        // A daemon of another build with no sessions before this line first
        // reached a daemon: nothing of the person's goes with it, so it is
        // replaced without a question (D223).
        if matches!(refusal, Refusal::OtherBuild { sessions: Some(0), .. }) && self.copy.quiet_replace {
            self.copy.quiet_replace = false;
            return self.common(out, |line, out| line.ask_again(true, out));
        }
        self.line.state = LinkState::Refused(refusal);
        if self.seat.is_some() {
            out.push(Effect::ShowWindow { list: true });
        }
    }

    fn installed(&mut self, outcome: Result<(), Failure>, out: &mut Vec<Effect>) {
        let LinkState::Installing { missing, .. } = &self.line.state else { return };
        let missing = missing.clone();
        self.questions.close(out);
        match outcome {
            Ok(()) => {
                self.line.state = LinkState::Connecting;
                self.common(out, super::Line::connect);
            }
            Err(failure) => self.line.state = LinkState::InstallFailed { failure, missing },
        }
    }
}

#[cfg(test)]
mod tests;
