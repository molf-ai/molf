//! The one GUI seat (A4): which client is the window process, and the windows
//! other clients asked it for.
//!
//! Pure bookkeeping. Whether a client is still connected is asked of the
//! caller, and replies are returned rather than sent, so the rules are
//! testable without a socket.

use std::collections::HashMap;

use molf_proto::{CallError, CallResult, ErrorCode, RefusedReason};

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
    /// Requests the GUI has already honoured in this run: a repeat is
    /// answered, not opened twice.
    opened: Vec<String>,
}

/// What to do with an `OpenWindow`.
#[derive(Debug)]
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
        self.opened.push(request_id.to_string());
        self.pending.remove(request_id)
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
}
