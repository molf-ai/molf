//! The one GUI seat (A4): which client is the window process, and the windows
//! other clients asked it for.
//!
//! Pure bookkeeping. Whether a client is still connected is asked of the
//! caller, and replies are returned rather than sent, so the rules are
//! testable without a socket.

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use molf_proto::{CallError, CallResult, ErrorCode, InWindow, RefusedReason};

/// A window asked for by `molf DIR` and not yet confirmed by the GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pending {
    pub requester: u64,
    pub reply_id: u32,
}

#[derive(Debug, Default)]
pub struct Seat {
    gui: Option<u64>,
    pending: HashMap<String, Pending>,
    /// Requests the GUI has recently honoured: a repeat is answered, not
    /// opened twice. The newest [`OPENED_KEPT`], not every one of the run.
    opened: VecDeque<String>,
    /// What the tray asked to show while no window process held the seat,
    /// and when (D412): the tray starts one, and it is shown what was
    /// clicked once it takes the seat.
    waiting_show: Option<(InWindow, Instant)>,
}

/// How long a click in the tray waits for a window process to come: the
/// start of one, with its link up, is seconds; a window that comes much
/// later was started for something else.
pub const SHOW_KEPT: Duration = Duration::from_secs(60);

/// How many honoured requests are remembered. A repeat is a retry of a
/// request whose answer was lost, sent right after it — not one from
/// hundreds of windows ago — and a daemon that runs for months must not
/// keep a name for every window it ever opened.
const OPENED_KEPT: usize = 32;

/// What to do with an `OpenWindow`.
#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "a `CallResult` is as large as the session it may carry; the answer here is only ever `Ok` or an error, made once per window opened"
)]
pub enum Open {
    /// Answer at once.
    Answer(CallResult),
    /// Ask this GUI; the answer comes when it confirms.
    Ask { gui: u64 },
}

impl Seat {
    /// The client holding the seat, if it is still connected.
    pub fn holder(&self, connected: impl Fn(u64) -> bool) -> Option<u64> {
        self.gui.filter(|gui| connected(*gui))
    }

    /// Of two GUI processes started at the same moment exactly one gets `Ok`,
    /// and the other hands its request to the winner and leaves.
    pub fn register(&mut self, client: u64, connected: impl Fn(u64) -> bool) -> Result<(), CallError> {
        match self.holder(connected) {
            Some(holder) if holder != client => Err(CallError::refused(RefusedReason::GuiAlreadyRegistered)),
            _ => {
                self.gui = Some(client);
                Ok(())
            }
        }
    }

    /// What the tray asked to show before this holder came, if it was
    /// asked recently enough to still be what the person wants (D412).
    /// Taken once.
    pub fn take_waiting_show(&mut self, now: Instant) -> Option<InWindow> {
        let (what, at) = self.waiting_show.take()?;
        (now.saturating_duration_since(at) <= SHOW_KEPT).then_some(what)
    }

    /// The tray's click: to the holder, or kept for the next one and
    /// refused with `no_gui`, which tells the tray to start a window.
    pub fn show(&mut self, what: InWindow, now: Instant, connected: impl Fn(u64) -> bool) -> Result<u64, CallError> {
        match self.holder(connected) {
            Some(gui) => Ok(gui),
            None => {
                // The newest click is what the person wants now.
                self.waiting_show = Some((what, now));
                Err(CallError::refused(RefusedReason::NoGui))
            }
        }
    }

    /// Whether `client` holds the seat now.
    pub fn is_holder(&self, client: u64) -> bool {
        self.gui == Some(client)
    }

    pub fn open(&mut self, request_id: String, pending: Pending, connected: impl Fn(u64) -> bool) -> Open {
        let Some(gui) = self.holder(connected) else {
            return Open::Answer(CallResult::Error(CallError::refused(RefusedReason::NoGui)));
        };
        if self.opened.contains(&request_id) {
            return Open::Answer(CallResult::Ok);
        }
        if self.pending.contains_key(&request_id) {
            // The same request again while the first is in flight: one window.
            return Open::Answer(CallResult::Error(CallError::refused(RefusedReason::Busy)));
        }
        self.pending.insert(request_id, pending);
        Open::Ask { gui }
    }

    /// The GUI says the window exists. Returns whom to tell.
    pub fn opened(&mut self, request_id: &str) -> Option<Pending> {
        let pending = self.pending.remove(request_id)?;
        if self.opened.len() == OPENED_KEPT {
            self.opened.pop_front();
        }
        self.opened.push_back(request_id.to_string());
        Some(pending)
    }

    /// `client` is gone. Returns the requests that will now never be
    /// confirmed, each with the answer its requester is owed.
    pub fn left(&mut self, client: u64) -> Vec<(Pending, CallResult)> {
        // A requester that left needs no answer.
        self.pending.retain(|_, pending| pending.requester != client);
        if self.gui != Some(client) {
            return Vec::new();
        }
        self.gui = None;
        // Whether the window came up is unknown, and that is said rather than
        // left hanging (A4).
        self.pending
            .drain()
            .map(|(_, pending)| (pending, CallResult::Error(CallError::new(ErrorCode::Unknown))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUI: u64 = 1;
    const ASKER: u64 = 2;

    #[test]
    fn a_gui_that_leaves_owes_every_requester_an_unknown() {
        let mut seat = Seat::default();
        seat.register(GUI, |_| true).unwrap();
        let asked = seat.open("r".into(), Pending { requester: ASKER, reply_id: 9 }, |_| true);
        assert!(matches!(asked, Open::Ask { gui: GUI }));
        let owed = seat.left(GUI);
        assert_eq!(owed.len(), 1);
        let (pending, CallResult::Error(error)) = &owed[0] else { panic!("{owed:?}") };
        assert_eq!((pending.requester, pending.reply_id, error.code), (ASKER, 9, ErrorCode::Unknown));
        assert!(seat.holder(|_| true).is_none());
    }

    #[test]
    fn a_requester_that_leaves_is_forgotten_and_the_seat_kept() {
        let mut seat = Seat::default();
        seat.register(GUI, |_| true).unwrap();
        seat.open("r".into(), Pending { requester: ASKER, reply_id: 9 }, |_| true);
        assert!(seat.left(ASKER).is_empty());
        assert_eq!(seat.opened("r"), None, "nobody to tell");
        assert_eq!(seat.holder(|_| true), Some(GUI));
    }

    #[test]
    fn a_seat_whose_holder_is_gone_is_free() {
        let mut seat = Seat::default();
        seat.register(GUI, |_| true).unwrap();
        assert!(seat.register(ASKER, |_| true).is_err());
        seat.register(ASKER, |client| client != GUI).unwrap();
        assert_eq!(seat.holder(|_| true), Some(ASKER));
    }

    #[test]
    fn a_repeated_request_opens_one_window() {
        let mut seat = Seat::default();
        let ask = |seat: &mut Seat| seat.open("r".into(), Pending { requester: ASKER, reply_id: 1 }, |_| true);
        assert!(matches!(ask(&mut seat), Open::Answer(CallResult::Error(_))), "no GUI yet");
        seat.register(GUI, |_| true).unwrap();
        assert!(matches!(ask(&mut seat), Open::Ask { gui: GUI }));
        let Open::Answer(CallResult::Error(busy)) = ask(&mut seat) else { panic!() };
        assert_eq!(busy.reason(), Some(RefusedReason::Busy));
        assert!(seat.opened("r").is_some());
        assert!(matches!(ask(&mut seat), Open::Answer(CallResult::Ok)));
    }

    /// D412: a click in the tray with no window process is refused — the
    /// tray starts one — and kept for the next holder, the newest click
    /// only, once, and not after a minute.
    #[test]
    fn a_click_with_no_window_waits_for_the_next_one() {
        let session = |id| InWindow::Session { host: None, session: molf_proto::SessionId(id) };
        let now = Instant::now();
        let mut seat = Seat::default();
        let refused = seat.show(session(1), now, |_| true).unwrap_err();
        assert_eq!(refused.reason(), Some(RefusedReason::NoGui));
        seat.show(session(2), now, |_| true).unwrap_err();
        seat.register(GUI, |_| true).unwrap();
        assert_eq!(seat.take_waiting_show(now + Duration::from_secs(3)), Some(session(2)), "the newest");
        assert_eq!(seat.take_waiting_show(now + Duration::from_secs(3)), None, "once");
        assert_eq!(seat.show(session(3), now, |_| true).unwrap(), GUI, "with a holder it goes to it");
        assert_eq!(seat.take_waiting_show(now), None, "and is not kept");

        let mut seat = Seat::default();
        seat.show(InWindow::Settings, now, |_| true).unwrap_err();
        assert_eq!(seat.take_waiting_show(now + SHOW_KEPT + Duration::from_secs(1)), None, "too late");
    }

    #[test]
    fn only_the_newest_honoured_requests_are_remembered() {
        let mut seat = Seat::default();
        seat.register(GUI, |_| true).unwrap();
        for n in 0..OPENED_KEPT + 10 {
            seat.open(n.to_string(), Pending { requester: ASKER, reply_id: 1 }, |_| true);
            seat.opened(&n.to_string());
        }
        assert_eq!(seat.opened.len(), OPENED_KEPT);
        assert_eq!(seat.opened("unasked"), None);
        assert_eq!(seat.opened.len(), OPENED_KEPT, "a confirmation nobody asked for is not kept");
    }
}
