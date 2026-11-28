//! What a connection sends, and when (D360): one rule for both ends.
//!
//! A connection is one stream, and what is written to it cannot be
//! overtaken. So what is said waits here, in three lines, until the moment
//! it goes on the wire — and which line is the message's own word
//! ([`Lane`]): what the other side paces itself by goes first, then
//! everything in the order said, then bulk, a piece at a time and only
//! while [`Pace`] has room for it. One frame is in the socket at a time;
//! the next is chosen when that one is out.
//!
//! Nothing here waits. The socket does not block: a frame it has no room
//! for stays begun, the connection's thread goes on reading, and `poll`
//! says when there is room again. A side that blocked in its write while
//! the other blocked in its own — each with the other's bytes unread —
//! would wait for ever; this one cannot. And a peer that takes nothing for
//! [`Sender::new`]'s `patience`, or lets more queue up than [`WAITING`],
//! ends the connection (A7): that is a peer gone or stuck, and a thread
//! held by it is worse than a connection made again.
//!
//! Time comes in as an argument: the thread that owns the socket reads the
//! clock.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::{Frame, Framed, Lane, ProtocolError, Transport, Wire, pace::Pace};

/// The most that may wait to be written, bulk aside, in bytes. A peer that
/// reads is never near it — a megabyte paste, a list of a thousand
/// sessions; one that does not is ended by `patience` long before, unless
/// what is said to it is a flood. Then this is what keeps the flood out of
/// memory.
pub const WAITING: usize = 64 * 1024 * 1024;

/// How long a peer may take nothing before its connection ends, unless
/// whoever holds the sender says otherwise. `ssh` gives a silent link 45
/// seconds (`ServerAliveInterval` 15, three times); a socket that has had
/// no room for a single byte for this long has nobody reading it.
pub const PATIENCE: Duration = Duration::from_secs(30);

struct Piece {
    stream: u64,
    id: u32,
    bytes: usize,
    frame: Frame,
}

pub struct Sender {
    now: VecDeque<Frame>,
    ordered: VecDeque<Frame>,
    bulk: VecDeque<Piece>,
    pace: Pace,
    /// Bytes in `now` and `ordered`.
    waiting: usize,
    /// A frame is in the socket and not all of it has gone; whether it
    /// came from `ordered`.
    begun: Option<bool>,
    /// When the frame in the socket last moved: begun, or room made for
    /// more of it.
    moved: Instant,
    patience: Duration,
    /// Frames of `ordered` written out since `take_written`.
    written: usize,
    /// Calls whose pieces were dropped unsent since `take_voided`.
    voided: Vec<u32>,
}

impl Sender {
    pub fn new(patience: Duration, now: Instant) -> Self {
        Self {
            now: VecDeque::new(),
            ordered: VecDeque::new(),
            bulk: VecDeque::new(),
            pace: Pace::default(),
            waiting: 0,
            begun: None,
            moved: now,
            patience,
            written: 0,
            voided: Vec::new(),
        }
    }

    /// A message to send: in its line from here on. It goes with the next
    /// [`Sender::pump`].
    pub fn queue<S: Transport, M: Wire>(&mut self, framed: &Framed<S>, message: &M) -> Result<(), ProtocolError> {
        if let Some(stream) = message.voids() {
            // Over a slow link the pieces still here would hold it for
            // seconds, for something nobody wants any more.
            let (dropped, kept): (VecDeque<Piece>, VecDeque<Piece>) =
                std::mem::take(&mut self.bulk).into_iter().partition(|piece| piece.stream == stream);
            self.bulk = kept;
            self.voided.extend(dropped.iter().map(|piece| piece.id));
        }
        let frame = framed.frame(message)?;
        match message.lane() {
            Lane::Bulk { stream, id, bytes } => self.bulk.push_back(Piece { stream, id, bytes, frame }),
            lane => {
                self.waiting += frame.len();
                if self.waiting > WAITING {
                    return Err(ProtocolError::Stalled("more waits to be sent than a connection keeps"));
                }
                match lane {
                    Lane::Now => self.now.push_back(frame),
                    _ => self.ordered.push_back(frame),
                }
            }
        }
        Ok(())
    }

    /// Writes what the socket takes at `now`: the frame begun, then the
    /// next in line, until the socket is full or nothing may go.
    pub fn pump<S: Transport>(&mut self, framed: &mut Framed<S>, now: Instant) -> Result<(), ProtocolError> {
        loop {
            if let Some(ordered) = self.begun {
                if !framed.flush()? {
                    if now.saturating_duration_since(self.moved) >= self.patience {
                        return Err(ProtocolError::Stalled("nothing got through for as long as a connection waits"));
                    }
                    return Ok(());
                }
                self.begun = None;
                self.written += usize::from(ordered);
            }
            let (frame, ordered) = if let Some(frame) = self.now.pop_front() {
                self.waiting -= frame.len();
                (frame, false)
            } else if let Some(frame) = self.ordered.pop_front() {
                self.waiting -= frame.len();
                (frame, true)
            } else if self.pace.room(now)
                && let Some(piece) = self.bulk.pop_front()
            {
                // Before the write: a write the socket has no room for is
                // the link being full, which is what the pace is there to
                // see.
                self.pace.sent(piece.id, piece.bytes, now);
                (piece.frame, false)
            } else {
                return Ok(());
            };
            framed.begin(frame)?;
            self.begun = Some(ordered);
            self.moved = now;
        }
    }

    /// The other side answered call `id`: if it was a piece, there is room
    /// for another, and its round trip is what the pace learns from.
    pub fn answered(&mut self, id: u32, now: Instant) {
        self.pace.answered(id, now);
    }

    /// The socket has no room for the rest of a frame: whoever waits asks
    /// `poll` for room, and says so here when it comes.
    pub fn blocked(&self) -> bool {
        self.begun.is_some()
    }

    /// `poll` said the socket takes bytes again.
    pub fn writable(&mut self, now: Instant) {
        self.moved = now;
    }

    /// How long the wait for room may still last; `None` while nothing
    /// waits for room. Whoever waits wakes by then and pumps, which ends
    /// the connection if the time is up.
    pub fn patience_left(&self, now: Instant) -> Option<Duration> {
        self.begun.map(|_| self.patience.saturating_sub(now.saturating_duration_since(self.moved)))
    }

    /// Nothing waits to be written and nothing is half written — bulk
    /// aside, which waits for answers, not for the socket.
    pub fn clear(&self) -> bool {
        self.begun.is_none() && self.now.is_empty() && self.ordered.is_empty()
    }

    /// How many frames said in order have gone out whole since the last
    /// time this was asked.
    pub fn take_written(&mut self) -> usize {
        std::mem::take(&mut self.written)
    }

    /// The calls whose pieces were dropped unsent since the last time this
    /// was asked: whoever waits for their answers is told by the caller.
    pub fn take_voided(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.voided)
    }

    /// Writes out what waits — bulk aside — and waits for it, up to
    /// `patience` a write: for a connection about to close that still owes
    /// the other side its last words. The socket blocks from here on.
    pub fn finish<S: Transport>(&mut self, framed: &mut Framed<S>, patience: Duration) -> Result<(), ProtocolError> {
        framed.set_nonblocking(false)?;
        framed.set_write_timeout(Some(patience))?;
        self.bulk.clear();
        let now = Instant::now();
        while !self.clear() {
            self.pump(framed, now)?;
            if self.blocked() {
                // A blocking socket that would not flush timed out.
                return Err(ProtocolError::Stalled("the last words were not taken"));
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::net::UnixStream;

    use tungstenite::{WebSocket, protocol::Role};

    use super::*;
    use crate::{Call, ClientMessage, Encoding, Input, InputEvent, Recv, Request, SessionId};

    /// Two ends of a connection past its handshake: ours, which does not
    /// block, and the other, which reads when the test says.
    fn pair() -> (Framed<UnixStream>, Framed<UnixStream>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        theirs.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        (
            Framed::new(WebSocket::from_raw_socket(ours, Role::Client, None), Encoding::MessagePack),
            Framed::new(WebSocket::from_raw_socket(theirs, Role::Server, None), Encoding::MessagePack),
        )
    }

    fn paste(id: u64, bytes: usize) -> ClientMessage {
        ClientMessage::Input { input: Input(id, SessionId(1), 1, InputEvent::Paste { data: vec![b'x'; bytes] }) }
    }

    fn ack() -> ClientMessage {
        ClientMessage::Ack { session: SessionId(1), generation: 1 }
    }

    fn piece(id: u32, file: u64) -> ClientMessage {
        ClientMessage::Request(Request {
            id,
            call: Call::FileChunk { file, offset: 0, data: vec![0; crate::pace::PIECE] },
        })
    }

    /// What the other end gets, in order, by a word each; the sender is
    /// pumped as the reader makes room.
    fn read(
        sender: &mut Sender,
        ours: &mut Framed<UnixStream>,
        theirs: &mut Framed<UnixStream>,
        count: usize,
    ) -> String {
        let reader = std::thread::scope(|scope| {
            let reading = scope.spawn(|| {
                (0..count)
                    .map(|_| match theirs.recv_message::<ClientMessage>().unwrap() {
                        ClientMessage::Ack { .. } => "ack".to_string(),
                        ClientMessage::Input { input } => format!("input{}", input.input_id()),
                        ClientMessage::Request(request) => format!("call{}", request.id),
                        other => format!("{other:?}"),
                    })
                    .collect::<Vec<_>>()
            });
            while !reading.is_finished() {
                sender.pump(ours, Instant::now()).unwrap();
                std::thread::sleep(Duration::from_millis(1));
            }
            reading.join().unwrap()
        });
        reader.join(" ")
    }

    /// With the socket full of one message, what is said next goes by its
    /// lane, not by when it was said: the ack, then the rest in order, then
    /// the piece.
    #[test]
    fn what_waits_goes_by_its_lane() {
        let (mut ours, mut theirs) = pair();
        let mut sender = Sender::new(PATIENCE, Instant::now());
        sender.queue(&ours, &paste(1, 2 * 1024 * 1024)).unwrap();
        sender.pump(&mut ours, Instant::now()).unwrap();
        assert!(sender.blocked(), "two megabytes do not fit a socket");
        sender.queue(&ours, &piece(7, 1)).unwrap();
        sender.queue(&ours, &paste(2, 1)).unwrap();
        sender.queue(&ours, &ack()).unwrap();
        sender.queue(&ours, &paste(3, 1)).unwrap();
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 5), "input1 ack input2 input3 call7");
        assert!(sender.clear() && !sender.blocked());
        assert_eq!(sender.take_written(), 3, "the three said in order");
    }

    /// One piece flies until it is answered; a cancel drops the pieces of
    /// its stream that have not gone, and says whose they were.
    #[test]
    fn pieces_wait_for_answers_and_a_cancel_drops_them() {
        let (mut ours, mut theirs) = pair();
        let now = Instant::now();
        let mut sender = Sender::new(PATIENCE, now);
        for id in 1..=3 {
            sender.queue(&ours, &piece(id, 1)).unwrap();
        }
        sender.queue(&ours, &piece(4, 2)).unwrap();
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 1), "call1");
        sender.pump(&mut ours, now).unwrap();
        theirs.get_mut().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        assert!(matches!(theirs.recv::<ClientMessage>().unwrap(), Recv::Idle), "the second waits for the answer");

        let cancel = ClientMessage::Request(Request { id: 9, call: Call::FileCancel { file: 1 } });
        sender.queue(&ours, &cancel).unwrap();
        assert_eq!(sender.take_voided(), [2, 3]);
        theirs.get_mut().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 1), "call9");
        sender.answered(1, Instant::now());
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 1), "call4", "the other stream's piece goes on");
    }

    /// A peer that takes nothing ends the connection, by time or by how
    /// much waits for it — and the sender never waited for it meanwhile.
    #[test]
    fn a_peer_that_stops_reading_ends_the_connection() {
        let (mut ours, _theirs) = pair();
        let start = Instant::now();
        let mut sender = Sender::new(Duration::from_secs(30), start);
        sender.queue(&ours, &paste(1, 2 * 1024 * 1024)).unwrap();
        sender.pump(&mut ours, start).unwrap();
        assert_eq!(sender.patience_left(start), Some(Duration::from_secs(30)));
        sender.pump(&mut ours, start + Duration::from_secs(29)).unwrap();
        // Room was made a moment ago: the wait begins again.
        sender.writable(start + Duration::from_secs(29));
        sender.pump(&mut ours, start + Duration::from_secs(58)).unwrap();
        let late = sender.pump(&mut ours, start + Duration::from_secs(59));
        assert!(matches!(late, Err(ProtocolError::Stalled(_))), "{late:?}");

        let (ours, _theirs) = pair();
        let mut sender = Sender::new(PATIENCE, start);
        let big = paste(1, 8 * 1024 * 1024);
        let flood = (0..9).map(|_| sender.queue(&ours, &big)).find(Result::is_err);
        assert!(matches!(flood, Some(Err(ProtocolError::Stalled(_)))));
    }
}
