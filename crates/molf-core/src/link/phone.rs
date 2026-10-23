//! The phone's link: the common link and the part only the phone holds —
//! its trips to the background (MB7, D126). Out of sight the phone lets
//! its screens go, keeps the connection for a grace, and proves a kept one
//! alive on the return; a link lost meanwhile stays lost until then. The
//! window is never out of sight, and its link has no word for any of it.

use std::time::{Duration, SystemTime};

use molf_proto::CallError;

use super::{Attempt, LinkState, Policy};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// What happens to every link.
    Link(super::Event),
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
        Event::Link(event)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// What every link asks.
    Link(super::Effect),
    /// Prove the connection alive (MB7).
    Ping(Attempt),
    /// Every showing attached again for a full screen: all of them after a
    /// new connection (`whole`), the ones let go for the background after a
    /// return.
    Resume { whole: bool },
    /// Every showing let go for the background (MB7): the daemon stops
    /// sending screens; the copies stay for the return.
    Detach,
    /// Fire `GraceOver(trip)` back at the link after this long.
    Grace(u64, Duration),
}

/// The link to one host, as the phone holds it.
#[derive(Debug)]
pub struct Link {
    link: super::Link,
    /// Trips to the background, so the end of an old trip's grace is
    /// nothing.
    trips: u64,
    /// A connection made while out of sight: nothing was attached on it,
    /// so the return attaches every showing, not only the ones let go.
    owed_whole: bool,
}

/// The common link, read through the phone's. Read only — every change
/// goes through [`Link::apply`].
impl std::ops::Deref for Link {
    type Target = super::Link;
    fn deref(&self) -> &super::Link {
        &self.link
    }
}

impl Link {
    pub fn new(policy: Policy) -> Self {
        Link { link: super::Link::new(policy, false), trips: 0, owed_whole: false }
    }

    pub fn apply(&mut self, event: impl Into<Event>) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.link.leaving {
            return out;
        }
        let (before, grace) = (self.link.state.clone(), self.link.in_grace());
        self.take(event.into(), &mut out);
        // As the window's: the end of a restart's grace changes only what
        // is shown, and is said like a change of state.
        if self.link.state != before || self.link.in_grace() != grace {
            out.push(Effect::Link(super::Effect::Changed));
        }
        out
    }

    /// The common link's step, carried into the phone's effects: a
    /// connection let go owes the return nothing.
    fn common(&mut self, out: &mut Vec<Effect>, step: impl FnOnce(&mut super::Link, &mut Vec<super::Effect>)) {
        let mut effects = Vec::new();
        step(&mut self.link, &mut effects);
        for effect in effects {
            if effect == super::Effect::Disconnect {
                self.owed_whole = false;
            }
            out.push(Effect::Link(effect));
        }
    }

    fn take(&mut self, event: Event, out: &mut Vec<Effect>) {
        match event {
            Event::Link(event) => self.link_event(event, out),
            Event::Pinged(attempt, alive) if self.link.current(attempt) && self.link.reached => {
                if alive {
                    // Gone to the background again meanwhile: the screens
                    // wait for the next return's ping.
                    if !self.link.away {
                        out.push(Effect::Resume { whole: std::mem::take(&mut self.owed_whole) });
                    }
                } else {
                    self.common(out, |link, out| {
                        link.drop_connection(out);
                        link.ask_again(false, out);
                    });
                }
            }
            // A ping of a connection that is over says nothing.
            Event::Pinged(..) => {}
            Event::GraceOver(trip) => {
                if trip == self.trips && self.link.away && self.link.reached {
                    self.common(out, |link, out| {
                        link.drop_connection(out);
                        link.state = LinkState::Paused;
                    });
                }
            }
            Event::Backgrounded => {
                self.link.away = true;
                self.trips += 1;
                out.push(Effect::Detach);
                if self.link.reached {
                    out.push(Effect::Grace(self.trips, self.link.policy.grace));
                }
            }
            Event::Foreground => {
                self.link.away = false;
                // The trip is over: its grace is nothing.
                self.trips += 1;
                if self.link.reached {
                    // A half-open socket on Android says it is open and is
                    // not (MB7): the answer is what proves it.
                    out.push(Effect::Ping(self.link.attempt));
                } else if matches!(self.link.state, LinkState::Paused | LinkState::Reconnecting) && !self.link.trying {
                    // A host away all this while may be back.
                    self.common(out, |link, out| link.ask_again(false, out));
                }
            }
            Event::NetworkChanged => self.common(out, |link, out| {
                let held = link.reached;
                if held {
                    link.drop_connection(out);
                }
                if link.away {
                    if !link.trying {
                        link.state = LinkState::Paused;
                    }
                } else if held
                    || matches!(link.state, LinkState::Paused | LinkState::Reconnecting | LinkState::Connecting)
                {
                    link.ask_again(false, out);
                }
            }),
        }
    }

    fn link_event(&mut self, event: super::Event, out: &mut Vec<Effect>) {
        use super::Event as E;
        match event {
            E::Start => self.common(out, super::Link::connect),
            E::Reached(attempt) if self.link.current(attempt) => {
                self.link.reached();
                if self.link.away {
                    out.push(Effect::Grace(self.trips, self.link.policy.grace));
                }
                self.common(out, |link, out| link.subscribe(attempt, out));
            }
            E::Failed(attempt, failure, at) if self.link.current(attempt) => {
                self.common(out, |link, out| link.failed(attempt, failure, at, false, out))
            }
            E::Closed { attempt, intended, at } if self.link.current(attempt) => self.common(out, |link, out| {
                let intended = link.closing(intended);
                link.closed(attempt, intended, at, out);
            }),
            E::Synced(attempt, synced, at) if self.link.current(attempt) && self.link.reached => {
                self.synced(synced, at, out)
            }
            // News of a try that is over says nothing about the one now.
            E::Reached(_) | E::Failed(..) | E::Closed { .. } | E::Synced(..) => {}
            E::Fired(timer, at) => self.common(out, |link, out| link.fired(timer, at, out)),
            E::TryNow { replace } => self.common(out, |link, out| link.try_now(replace, out)),
            E::Restart => self.common(out, |link, out| link.restart(out)),
            E::Leaving => self.link.leaving = true,
        }
    }

    fn synced(&mut self, synced: Result<(), Option<CallError>>, at: SystemTime, out: &mut Vec<Effect>) {
        let ok = synced.is_ok();
        self.common(out, |link, out| link.synced(synced, at, out));
        if ok {
            // Out of sight no screen is wanted: the return's ping attaches
            // them.
            if self.link.away {
                self.owed_whole = true;
            } else {
                out.push(Effect::Resume { whole: true });
            }
        }
    }
}

#[cfg(test)]
mod tests;
