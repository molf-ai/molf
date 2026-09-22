//! Count bytes below WebSocket so framing, control frames and partial I/O
//! are measured rather than estimated from serialized message lengths.
use std::io::{self, Read, Write};
use std::ops::{Deref, DerefMut};

pub struct Metered<S> {
    stream: S,
    sent: u64,
    received: u64,
}

impl<S> Metered<S> {
    pub fn new(stream: S) -> Self { Self { stream, sent: 0, received: 0 } }
    pub fn sent(&self) -> u64 { self.sent }
    pub fn received(&self) -> u64 { self.received }
}

impl<S> Deref for Metered<S> {
    type Target = S;
    fn deref(&self) -> &S { &self.stream }
}

impl<S> DerefMut for Metered<S> {
    fn deref_mut(&mut self) -> &mut S { &mut self.stream }
}

impl<S: Read> Read for Metered<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.stream.read(buffer)?;
        self.received += count as u64;
        Ok(count)
    }
}

impl<S: Write> Write for Metered<S> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let count = self.stream.write(buffer)?;
        self.sent += count as u64;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> { self.stream.flush() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tungstenite::{Message, WebSocket, protocol::Role};

    #[test]
    fn counts_framing_mask_and_control_messages_in_both_directions() {
        for (role, overhead) in [(Role::Server, 2), (Role::Client, 6)] {
            let mut writer = WebSocket::from_raw_socket(Metered::new(io::Cursor::new(Vec::new())), role, None);
            writer.send(Message::Text("abc".into())).unwrap();
            writer.send(Message::Ping(vec![42].into())).unwrap();
            assert_eq!(writer.get_ref().sent(), 4 + 2 * overhead);
            let bytes = writer.get_ref().stream.get_ref().clone();
            let peer = if role == Role::Server { Role::Client } else { Role::Server };
            let mut reader = WebSocket::from_raw_socket(Metered::new(io::Cursor::new(bytes)), peer, None);
            assert_eq!(reader.read().unwrap(), Message::Text("abc".into()));
            assert_eq!(reader.read().unwrap(), Message::Ping(vec![42].into()));
            assert_eq!(reader.get_ref().received(), writer.get_ref().sent());
        }
    }

    #[test]
    fn partial_io_and_errors_count_only_transferred_bytes() {
        struct Partial;
        impl Read for Partial {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                (&b"ab"[..]).read(buffer)
            }
        }
        impl Write for Partial {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                if buffer.is_empty() { Err(io::ErrorKind::WouldBlock.into()) } else { Ok(1) }
            }
            fn flush(&mut self) -> io::Result<()> { Ok(()) }
        }
        let mut stream = Metered::new(Partial);
        assert_eq!(stream.read(&mut [0; 100]).unwrap(), 2);
        assert_eq!(stream.write(b"long message").unwrap(), 1);
        assert!(stream.write(b"").is_err());
        assert_eq!((stream.sent(), stream.received()), (1, 2));
    }
}
