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

use crate::{Frame, Framed, Lane, MAX_MESSAGE, ProtocolError, Stream, Transport, Wire, pace::Pace};

/// The most that may wait to be written, bulk aside, in bytes: a few
/// messages of the largest size there is. A peer that reads is never near
/// it; one that does not is ended by `patience` long before, unless what
/// is said to it is a flood. Then this is what keeps the flood out of
/// memory.
pub const WAITING: usize = 3 * MAX_MESSAGE;

/// How long a peer may take nothing before its connection ends, unless
/// whoever holds the sender says otherwise. A link that died is found
/// sooner and elsewhere — by TCP or by `ssh`, in a quarter of a minute
/// (D362); this is for a peer that is there and does not read: a socket
/// that has had no room for a single byte for this long has nobody
/// reading it.
pub const PATIENCE: Duration = Duration::from_secs(30);

struct Piece {
    stream: Stream,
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
    /// A frame was handed to the socket and is not known to be out;
    /// whether it came from `ordered`.
    begun: Option<bool>,
    /// The socket took no more, and something is left for it: the frame
    /// begun, or what the WebSocket and what it runs over owe by
    /// themselves — a pong, a TLS record.
    full: bool,
    /// When the socket last moved: found full, or room made in it.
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
            full: false,
            moved: now,
            patience,
            written: 0,
            voided: Vec::new(),
        }
    }

    /// A message to send: in its line from here on. It goes with the next
    /// [`Sender::pump`]. `false`: it is larger than a message may be
    /// ([`MAX_MESSAGE`]) and was not taken — the other end would end the
    /// connection over it; whoever said it is told by the caller.
    pub fn queue<S: Transport, M: Wire>(&mut self, framed: &Framed<S>, message: &M) -> Result<bool, ProtocolError> {
        let frame = framed.frame(message)?;
        if frame.len() > MAX_MESSAGE {
            return Ok(false);
        }
        if let Some(stream) = message.voids() {
            self.void(stream);
        }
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
        Ok(true)
    }

    /// The pieces of `stream` that have not gone are not to go: a message
    /// said nobody wants it any more ([`Wire::voids`]). Over a slow link
    /// they would hold it for seconds. Whose they were is told by
    /// [`Sender::take_voided`].
    fn void(&mut self, stream: Stream) {
        let (dropped, kept): (VecDeque<Piece>, VecDeque<Piece>) =
            std::mem::take(&mut self.bulk).into_iter().partition(|piece| piece.stream == stream);
        self.bulk = kept;
        self.voided.extend(dropped.iter().map(|piece| piece.id));
    }

    /// Writes what the socket takes at `now`: what it still holds, then
    /// the next in line, until the socket is full or nothing may go.
    pub fn pump<S: Transport>(&mut self, framed: &mut Framed<S>, now: Instant) -> Result<(), ProtocolError> {
        loop {
            // Whether or not a frame of ours is in it: a pong the
            // WebSocket put off while reading waits for this too.
            if !framed.flush()? {
                if !std::mem::replace(&mut self.full, true) {
                    self.moved = now;
                }
                if now.saturating_duration_since(self.moved) >= self.patience {
                    return Err(ProtocolError::Stalled("nothing got through for as long as a connection waits"));
                }
                return Ok(());
            }
            self.full = false;
            if let Some(ordered) = self.begun.take() {
                self.written += usize::from(ordered);
            }
            let (frame, ordered) = if let Some(frame) = self.now.pop_front() {
                self.waiting -= frame.len();
                (frame, false)
            } else if let Some(frame) = self.ordered.pop_front() {
                self.waiting -= frame.len();
                (frame, true)
            } else if self.bulk.front().is_some_and(|piece| self.pace.room(piece.bytes, now))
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
        }
    }

    /// The other side answered call `id`: if it was a piece, there is room
    /// for another, and its round trip is what the pace learns from.
    pub fn answered(&mut self, id: u32, now: Instant) {
        self.pace.answered(id, now);
    }

    /// The socket has no room for what is left for it: whoever waits asks
    /// `poll` for room, and says so here when it comes.
    pub fn blocked(&self) -> bool {
        self.full
    }

    /// `poll` said the socket takes bytes again.
    pub fn writable(&mut self, now: Instant) {
        self.moved = now;
    }

    /// How long the wait for room may still last; `None` while nothing
    /// waits for room. Whoever waits wakes by then and pumps, which ends
    /// the connection if the time is up.
    pub fn patience_left(&self, now: Instant) -> Option<Duration> {
        self.full.then(|| self.patience.saturating_sub(now.saturating_duration_since(self.moved)))
    }

    /// Nothing waits to be written and nothing is half written — bulk
    /// aside, which waits for answers, not for the socket.
    pub fn clear(&self) -> bool {
        !self.full && self.begun.is_none() && self.now.is_empty() && self.ordered.is_empty()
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
    /// the other side its last words. The socket blocks from here on, and
    /// its own timeout is the clock.
    pub fn finish<S: Transport>(&mut self, framed: &mut Framed<S>, patience: Duration) -> Result<(), ProtocolError> {
        framed.set_nonblocking(false)?;
        framed.set_write_timeout(Some(patience))?;
        self.bulk.clear();
        loop {
            // On a socket that blocks, a flush that did not finish timed out.
            if !framed.flush()? {
                return Err(ProtocolError::Stalled("the last words were not taken"));
            }
            let Some(frame) = self.now.pop_front().or_else(|| self.ordered.pop_front()) else { return Ok(()) };
            self.waiting -= frame.len();
            framed.begin(frame)?;
        }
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

    /// A request for a piece of a picture is bulk by the bytes its answer
    /// carries (D363): one flies until answered, like a piece of a file,
    /// and shares the link's pace with it. A picture nobody shows any more
    /// is cancelled, and its unsent requests go with that; an upload under
    /// the same number is another stream and goes on.
    #[test]
    fn requests_for_a_picture_are_paced_by_their_answers_and_dropped_by_its_cancel() {
        let (mut ours, mut theirs) = pair();
        let now = Instant::now();
        let mut sender = Sender::new(PATIENCE, now);
        let asks = |id: u32| {
            ClientMessage::Request(Request {
                id,
                call: Call::ImageChunk { session: SessionId(1), image: 1, offset: 0, len: crate::pace::PIECE as u32 },
            })
        };
        assert_eq!(asks(1).lane(), Lane::Bulk { stream: Stream::Image(1), id: 1, bytes: crate::pace::PIECE });
        for id in 1..=3 {
            sender.queue(&ours, &asks(id)).unwrap();
        }
        sender.queue(&ours, &piece(4, 1)).unwrap();
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 1), "call1");
        sender.pump(&mut ours, now).unwrap();
        theirs.get_mut().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        assert!(matches!(theirs.recv::<ClientMessage>().unwrap(), Recv::Idle), "the second waits for the answer");

        let cancel =
            ClientMessage::Request(Request { id: 9, call: Call::ImageCancel { session: SessionId(1), image: 1 } });
        sender.queue(&ours, &cancel).unwrap();
        assert_eq!(sender.take_voided(), [2, 3]);
        theirs.get_mut().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 1), "call9", "the daemon hears of it");
        sender.answered(1, Instant::now());
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 1), "call4", "upload 1 is not picture 1");
    }

    /// A peer that takes nothing ends the connection, by time or by how
    /// much waits for it — and the sender never waited for it meanwhile.
    #[test]
    fn a_peer_that_stops_reading_ends_the_connection() {
        let (mut ours, _theirs) = pair();
        let start = Instant::now();
        let mut sender = Sender::new(Duration::from_secs(30), start);
        assert!(sender.queue(&ours, &paste(1, 2 * 1024 * 1024)).unwrap());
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
        let big = paste(1, 30 * 1024 * 1024);
        let flood = (0..5).map(|_| sender.queue(&ours, &big)).find(Result::is_err);
        assert!(matches!(flood, Some(Err(ProtocolError::Stalled(_)))));
    }

    /// A message the other end would not read is not sent: it is refused
    /// here, and the connection goes on.
    #[test]
    fn a_message_larger_than_any_may_be_is_refused_not_sent() {
        let (mut ours, mut theirs) = pair();
        let mut sender = Sender::new(PATIENCE, Instant::now());
        assert!(!sender.queue(&ours, &paste(1, MAX_MESSAGE + 1)).unwrap());
        assert!(sender.clear());
        assert!(sender.queue(&ours, &paste(2, 1)).unwrap());
        assert_eq!(read(&mut sender, &mut ours, &mut theirs, 1), "input2");
    }

    /// What the WebSocket owes by itself — a pong for a ping read while
    /// the socket was full — is asked room for like a frame of ours, and
    /// goes out with the next pump.
    #[test]
    fn a_pong_put_off_by_a_full_socket_is_sent_when_there_is_room() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        theirs.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut ours = Framed::new(WebSocket::from_raw_socket(ours, Role::Client, None), Encoding::MessagePack);
        // The other end speaks WebSocket itself, to send a ping and see
        // the pong.
        let mut theirs = WebSocket::from_raw_socket(theirs, Role::Server, None);
        let mut sender = Sender::new(PATIENCE, Instant::now());
        // Our socket is full of a paste nobody reads yet.
        sender.queue(&ours, &paste(1, 2 * 1024 * 1024)).unwrap();
        sender.pump(&mut ours, Instant::now()).unwrap();
        assert!(sender.blocked());
        theirs.send(tungstenite::Message::Ping(Default::default())).unwrap();
        // We read the ping; its pong cannot go yet.
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(ours.recv::<ClientMessage>().unwrap(), Recv::Idle));
        // They read the paste, and find the pong behind it.
        let reading = std::thread::spawn(move || {
            let paste = theirs.read().unwrap();
            let pong = theirs.read().unwrap();
            (paste.is_binary(), pong.is_pong())
        });
        while !reading.is_finished() {
            sender.pump(&mut ours, Instant::now()).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(reading.join().unwrap(), (true, true));
        sender.pump(&mut ours, Instant::now()).unwrap();
        assert!(!sender.blocked());
    }
}
