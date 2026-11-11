//! The window's link: the common link and the parts only the window
//! holds — the seat at this machine's daemon (A4), the questions of `ssh`
//! (D213), a server put on a host that has none (D212) and a daemon of
//! another build there (D204), and the name given in "Add a
//! host" (D218). The phone holds none of them, and its link has no
//! word for them.
//!
//! Only this machine's link holds the seat: of the window's links it alone
//! is `Policy::local`. Another host's holds `ssh`'s questions and its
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
    /// The link went down before the answer; its close brings the retry.
    LineDown,
}

/// A window another `molf` asked for (A4): in a folder, or the last one
/// raised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub request_id: String,
    pub cwd: Option<PathBuf>,
    /// Ask whether to stop all sessions instead (`molf --stop-all`).
    pub stop_all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// What happens to every link.
    Link(super::Event),
    /// The try's host answered and cannot be served as it is (D204).
    Refused(Attempt, Refusal),
    Seat(Attempt, Seat),
    /// Another `molf` handed over a window (A4).
    OpenAsked(OpenRequest),
    /// The daemon said it is stopping on purpose.
    ShuttingDown,
    /// `ssh` asks a question of this host's (D213).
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
    /// The person stopped the copy of the server.
    StopInstall,
    /// The host tried from "Add a host" answered and is one of the
    /// client's now, to be called `name` in its `daemon.json` (D218, D221).
    Adopted {
        name: Option<String>,
    },
}

impl From<super::Event> for Event {
    fn from(event: super::Event) -> Self {
        Event::Link(event)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// What every link asks.
    Link(super::Effect),
    /// Ask for the seat (A4).
    TakeSeat(Attempt),
    /// Another window process has the seat: hand the start over and leave.
    HandOver,
    /// The link went down before the seat was answered, the first time
    /// since the last seat taken: worth a line in the log.
    SeatLost,
    OpenWindow(OpenRequest),
    /// molf is switched off: the window ends.
    Quit,
    /// Without a window yet, the first opens to say why — its Activity
    /// entry, large where there is no terminal (D342).
    ShowWindow,
    /// Show the question just asked (D213).
    Ask,
    /// Answer the question just asked no at once: nobody tries the link it
    /// was asked for.
    Decline,
    /// Whether a question of this link is open: the try's wait for its
    /// first word stands still while one is.
    Asking(bool),
    /// The try is over: its questions are answered no.
    CloseQuestions,
    /// Put this build's server at the path over there (D212).
    Install(String),
    /// End the copy under way (D345).
    StopInstall,
    /// Tell the daemon there its name (D218).
    GiveName(String),
}

/// The seat at this machine's daemon, held by its link alone.
#[derive(Debug, Default)]
struct Held {
    /// Windows other `molf` asked for before the list came.
    opens_waiting: Vec<OpenRequest>,
    /// Said that the link went down before the seat was answered.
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

/// What is put on the host and said to it.
#[derive(Debug)]
struct Copy {
    /// A server was put there in this run (D212): once, so a copy that does
    /// not serve does not loop.
    installed: bool,
    /// The name given in "Add a host", until a daemon there answers.
    name_to_give: Option<String>,
}

/// The link to one host, as the window holds it.
#[derive(Debug)]
pub struct Link {
    link: super::Link,
    /// This machine's link only.
    seat: Option<Held>,
    questions: Questions,
    copy: Copy,
}

/// The common link, read through the window's: where it stands, its tries.
/// Read only — every change goes through [`Link::apply`], which keeps the
/// parts in step with it.
impl std::ops::Deref for Link {
    type Target = super::Link;
    fn deref(&self) -> &super::Link {
        &self.link
    }
}

impl Link {
    pub fn new(policy: Policy, trial: bool) -> Self {
        Link {
            seat: policy.local.then(Held::default),
            link: super::Link::new(policy, trial),
            questions: Questions::default(),
            copy: Copy { installed: false, name_to_give: None },
        }
    }

    pub fn apply(&mut self, event: impl Into<Event>) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.link.leaving {
            return out;
        }
        let (before, grace) = (self.link.state.clone(), self.link.in_grace());
        self.take(event.into(), &mut out);
        // The end of a restart's grace changes what is shown and nothing
        // else: without its own word the status would stay "Connected"
        // until something unrelated drew the window again.
        if self.link.state != before || self.link.in_grace() != grace {
            out.push(Effect::Link(super::Effect::Changed));
        }
        out
    }

    /// The common link's step, carried into the window's effects: a new
    /// try closes the questions of the one before (D213).
    fn common(&mut self, out: &mut Vec<Effect>, step: impl FnOnce(&mut super::Link, &mut Vec<super::Effect>)) {
        let mut effects = Vec::new();
        step(&mut self.link, &mut effects);
        for effect in effects {
            if matches!(effect, super::Effect::Connect { .. }) {
                self.questions.close(out);
            }
            out.push(Effect::Link(effect));
        }
    }

    fn take(&mut self, event: Event, out: &mut Vec<Effect>) {
        let current = |link: &super::Link, attempt| link.current(attempt);
        match event {
            Event::Link(event) => self.link_event(event, out),
            Event::Refused(attempt, refusal) if current(&self.link, attempt) => self.refused(refusal, out),
            Event::Seat(attempt, seat) if current(&self.link, attempt) && self.link.reached => {
                self.seat(attempt, seat, out)
            }
            // News of a try that is over says nothing about the one now.
            Event::Refused(..) | Event::Seat(..) => {}
            Event::OpenAsked(request) => {
                let Some(held) = &mut self.seat else { return };
                // The seat is taken before the list is asked for, so another
                // `molf` can hand its request over in between: honoured now
                // it would open a window into a layout not yet restored.
                if matches!(self.link.state, LinkState::Connecting | LinkState::Reconnecting) {
                    held.opens_waiting.push(request);
                } else {
                    out.push(Effect::OpenWindow(request));
                }
            }
            Event::ShuttingDown => {
                if self.seat.is_some() && !self.link.restarting {
                    out.push(Effect::Quit);
                }
            }
            Event::Question => {
                // A question of a try that is over — an `ssh` killed by the
                // next one, asking late — has nobody waiting for its answer.
                if self.link.trying_now() {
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
                if let LinkState::Installing { sent: now, size: of, .. } = &mut self.link.state {
                    (*now, *of) = (sent, size);
                }
            }
            Event::Installed(outcome) => self.installed(outcome, out),
            Event::StopInstall => self.stop_install(out),
            Event::Adopted { name } => {
                self.link.trial = false;
                if let Some(name) = name {
                    if self.link.connected() {
                        out.push(Effect::GiveName(name));
                    } else {
                        self.copy.name_to_give = Some(name);
                    }
                }
            }
        }
    }

    fn link_event(&mut self, event: super::Event, out: &mut Vec<Effect>) {
        use super::Event as E;
        let link = &self.link;
        match event {
            E::Start => self.common(out, super::Link::connect),
            E::Reached(attempt) if link.current(attempt) => self.reached(attempt, out),
            E::Failed(attempt, failure, at) if link.current(attempt) => {
                let said_no = self.questions.close(out);
                self.common(out, |link, out| link.failed(attempt, failure, at, said_no, out));
                if self.seat.is_some() && matches!(self.link.state, LinkState::Failed(_)) {
                    out.push(Effect::ShowWindow);
                }
            }
            E::Closed { attempt, intended, at } if link.current(attempt) => {
                let intended = self.link.closing(intended);
                if intended && self.seat.is_some() {
                    // Normally `ShuttingDown` has closed everything already;
                    // this is the same end for a daemon whose last words
                    // were lost.
                    out.push(Effect::Quit);
                    return;
                }
                self.common(out, |link, out| link.closed(attempt, intended, at, out));
            }
            E::Synced(attempt, synced, at) if link.current(attempt) && link.reached => self.synced(synced, at, out),
            // News of a try that is over says nothing about the one now.
            E::Reached(_) | E::Failed(..) | E::Closed { .. } | E::Synced(..) => {}
            E::Fired(timer, at) => self.common(out, |link, out| link.fired(timer, at, out)),
            E::TryNow { replace } => {
                // A copy that failed or was stopped is made again: the try
                // that follows finds the server missing and puts it there
                // anew (D245, D345).
                if matches!(
                    self.link.state,
                    LinkState::InstallFailed { .. } | LinkState::Refused(Refusal::ServerMissing { .. })
                ) {
                    self.copy.installed = false;
                }
                self.common(out, |link, out| link.try_now(replace, out));
            }
            E::Restart => self.common(out, |link, out| link.restart(out)),
            E::Leaving => self.link.leaving = true,
        }
    }

    fn reached(&mut self, attempt: Attempt, out: &mut Vec<Effect>) {
        self.questions.close(out);
        self.link.reached();
        if self.seat.is_some() {
            // The seat first (A4): of two window processes started at the
            // same moment, one keeps the windows, the other hands over.
            out.push(Effect::TakeSeat(attempt));
            return;
        }
        if let Some(name) = self.copy.name_to_give.take() {
            out.push(Effect::GiveName(name));
        }
        self.common(out, |link, out| link.subscribe(attempt, out));
    }

    fn seat(&mut self, attempt: Attempt, seat: Seat, out: &mut Vec<Effect>) {
        let Some(held) = &mut self.seat else { return };
        match seat {
            Seat::Taken => {
                held.told_lost = false;
                self.common(out, |link, out| link.subscribe(attempt, out));
            }
            // Only the daemon's own refusal means another process holds the
            // seat: reading the link going down as a lost seat would stop
            // the reconnecting for good.
            Seat::LineDown => {
                if !std::mem::replace(&mut held.told_lost, true) {
                    out.push(Effect::SeatLost);
                }
            }
            Seat::HeldElsewhere { restored: true } => self.link.state = LinkState::SeatTaken,
            Seat::HeldElsewhere { restored: false } => out.push(Effect::HandOver),
        }
    }

    fn synced(&mut self, synced: Result<(), Option<CallError>>, at: SystemTime, out: &mut Vec<Effect>) {
        self.common(out, |link, out| link.synced(synced, at, out));
        if self.seat.is_some() && matches!(self.link.state, LinkState::NoSessionList(_)) {
            out.push(Effect::ShowWindow);
        }
        // Honoured now the list is in, or will never be.
        if let Some(held) = &mut self.seat {
            out.extend(held.opens_waiting.drain(..).map(Effect::OpenWindow));
        }
    }

    fn refused(&mut self, refusal: Refusal, out: &mut Vec<Effect>) {
        self.questions.close(out);
        self.link.trying = false;
        if let Refusal::ServerMissing { platform, path, .. } = &refusal
            && self.link.policy.install_on.as_ref() == Some(platform)
            && !self.copy.installed
        {
            // Missing, and this machine's server runs there: put there,
            // once a run, rather than asked for (D212).
            self.copy.installed = true;
            out.push(Effect::Install(path.clone()));
            self.link.state = LinkState::Installing { sent: 0, size: 0, missing: refusal };
            return;
        }
        self.link.state = LinkState::Refused(refusal);
        if self.seat.is_some() {
            out.push(Effect::ShowWindow);
        }
    }

    fn installed(&mut self, outcome: Result<(), Failure>, out: &mut Vec<Effect>) {
        let LinkState::Installing { missing, .. } = &self.link.state else { return };
        let missing = missing.clone();
        self.questions.close(out);
        match outcome {
            Ok(()) => {
                self.link.state = LinkState::Connecting;
                self.common(out, super::Link::connect);
            }
            Err(failure) => self.link.state = LinkState::InstallFailed { failure, missing },
        }
    }

    /// Stopped on purpose: nothing went wrong, the server is simply still
    /// not there — what the host said before the copy began (D345). The
    /// outcome of the ended copy finds the link no longer installing.
    fn stop_install(&mut self, out: &mut Vec<Effect>) {
        let LinkState::Installing { missing, .. } = &self.link.state else { return };
        let missing = missing.clone();
        self.questions.close(out);
        out.push(Effect::StopInstall);
        self.link.state = LinkState::Refused(missing);
    }
}

#[cfg(test)]
mod tests;
