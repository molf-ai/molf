//! The phone's line: the common line and the part only the phone holds —
//! its trips to the background (MB7, D126). Out of sight the phone lets
//! its screens go, keeps the connection for a grace, and proves a kept one
//! alive on the return; a line lost meanwhile stays lost until then. The
//! window is never out of sight, and its line has no word for any of it.

use std::time::{Duration, SystemTime};

use molf_proto::CallError;

use super::{Attempt, LinkState, Policy};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// What happens to every line.
    Line(super::Event),
    /// The phone went out of sight (MB7).
    Backgrounded,
    /// The phone is back in front.
    Foreground,
    /// The network under the phone changed (MB7): a socket may only look
    /// open.
    NetworkChanged,
    /// The ping of try `.0` on the return was answered, or not.
    Pinged(Attempt, bool),
    /// The grace of trip `.0` to the background is over (D126).
    GraceOver(u64),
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
    /// Fire `GraceOver(trip)` back at the line after this long.
    Grace(u64, Duration),
}

/// The line to one computer, as the phone holds it.
#[derive(Debug)]
pub struct Line {
    line: super::Line,
    /// Trips to the background, so the end of an old trip's grace is
    /// nothing.
    trips: u64,
    /// A connection made while out of sight: nothing was attached on it,
    /// so the return attaches every showing, not only the ones let go.
    owed_whole: bool,
}

/// The common line, read through the phone's. Read only — every change
/// goes through [`Line::apply`].
impl std::ops::Deref for Line {
    type Target = super::Line;
    fn deref(&self) -> &super::Line {
        &self.line
    }
}

impl Line {
    pub fn new(policy: Policy) -> Self {
        Line { line: super::Line::new(policy, false), trips: 0, owed_whole: false }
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

    /// The common line's step, carried into the phone's effects: a
    /// connection let go owes the return nothing.
    fn common(&mut self, out: &mut Vec<Effect>, step: impl FnOnce(&mut super::Line, &mut Vec<super::Effect>)) {
        let mut effects = Vec::new();
        step(&mut self.line, &mut effects);
        for effect in effects {
            if effect == super::Effect::Disconnect {
                self.owed_whole = false;
            }
            out.push(Effect::Line(effect));
        }
    }

    fn take(&mut self, event: Event, out: &mut Vec<Effect>) {
        match event {
            Event::Line(event) => self.line_event(event, out),
            Event::Pinged(attempt, alive) if self.line.current(attempt) && self.line.reached => {
                if alive {
                    // Gone to the background again meanwhile: the screens
                    // wait for the next return's ping.
                    if !self.line.away {
                        out.push(Effect::Resume { whole: std::mem::take(&mut self.owed_whole) });
                    }
                } else {
                    self.common(out, |line, out| {
                        line.drop_connection(out);
                        line.ask_again(false, out);
                    });
                }
            }
            // A ping of a connection that is over says nothing.
            Event::Pinged(..) => {}
            Event::GraceOver(trip) => {
                if trip == self.trips && self.line.away && self.line.reached {
                    self.common(out, |line, out| {
                        line.drop_connection(out);
                        line.state = LinkState::Paused;
                    });
                }
            }
            Event::Backgrounded => {
                self.line.away = true;
                self.trips += 1;
                out.push(Effect::Detach);
                if self.line.reached {
                    out.push(Effect::Grace(self.trips, self.line.policy.grace));
                }
            }
            Event::Foreground => {
                self.line.away = false;
                // The trip is over: its grace is nothing.
                self.trips += 1;
                if self.line.reached {
                    // A half-open socket on Android says it is open and is
                    // not (MB7): the answer is what proves it.
                    out.push(Effect::Ping(self.line.attempt));
                } else if matches!(self.line.state, LinkState::Paused | LinkState::Reconnecting) && !self.line.trying {
                    // A computer away all this while may be back.
                    self.common(out, |line, out| line.ask_again(false, out));
                }
            }
            Event::NetworkChanged => self.common(out, |line, out| {
                let held = line.reached;
                if held {
                    line.drop_connection(out);
                }
                if line.away {
                    if !line.trying {
                        line.state = LinkState::Paused;
                    }
                } else if held
                    || matches!(line.state, LinkState::Paused | LinkState::Reconnecting | LinkState::Connecting)
                {
                    line.ask_again(false, out);
                }
            }),
        }
    }

    fn line_event(&mut self, event: super::Event, out: &mut Vec<Effect>) {
        use super::Event as E;
        match event {
            E::Start => self.common(out, super::Line::connect),
            E::Reached(attempt) if self.line.current(attempt) => {
                self.line.reached();
                if self.line.away {
                    out.push(Effect::Grace(self.trips, self.line.policy.grace));
                }
                self.common(out, |line, out| line.subscribe(attempt, out));
            }
            E::Failed(attempt, failure, at) if self.line.current(attempt) => {
                self.common(out, |line, out| line.failed(attempt, failure, at, false, out))
            }
            E::Closed { attempt, intended, at } if self.line.current(attempt) => self.common(out, |line, out| {
                let intended = line.closing(intended);
                line.closed(attempt, intended, at, out);
            }),
            E::Listed(attempt, listed, at) if self.line.current(attempt) && self.line.reached => {
                self.listed(listed, at, out)
            }
            // News of a try that is over says nothing about the one now.
            E::Reached(_) | E::Failed(..) | E::Closed { .. } | E::Listed(..) => {}
            E::Fired(timer, at) => self.common(out, |line, out| line.fired(timer, at, out)),
            E::TryNow { replace } => self.common(out, |line, out| line.try_now(replace, out)),
            E::Restart => self.line.restart(),
            E::Leaving => self.line.leaving = true,
        }
    }

    fn listed(&mut self, listed: Result<(), Option<CallError>>, at: SystemTime, out: &mut Vec<Effect>) {
        let ok = listed.is_ok();
        self.common(out, |line, out| line.listed(listed, at, out));
        if ok {
            // Out of sight no screen is wanted: the return's ping attaches
            // them.
            if self.line.away {
                self.owed_whole = true;
            } else {
                out.push(Effect::Resume { whole: true });
            }
        }
    }
}

#[cfg(test)]
mod tests;
