//! A TLS connection over TCP as a `Transport`: what `Framed` and the
//! connection loops on both sides run over (MB5).

use std::{
    io::{self, Read, Write},
    net::TcpStream,
    ops::DerefMut,
    time::Duration,
};

use rustls::{ClientConnection, ConnectionCommon, ServerConnection, SideData};

/// The connection and its socket, driven here rather than by rustls'
/// `StreamOwned`: that one finishes its pending writes before every read,
/// so on a socket that does not block a side with something still to send
/// to a full socket could not read either — and two such sides, each
/// waiting for the other to read, are the standstill `molf_proto::send`
/// exists to rule out. Here a read reads, whatever waits to be written.
pub struct TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    conn: C,
    sock: TcpStream,
}

pub type ServerStream = TlsStream<ServerConnection, rustls::server::ServerConnectionData>;
pub type ClientStream = TlsStream<ClientConnection, rustls::client::ClientConnectionData>;

impl<C, S> TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    pub fn new(connection: C, socket: TcpStream) -> Self {
        Self { conn: connection, sock: socket }
    }

    pub fn connection(&self) -> &C {
        &self.conn
    }

    pub fn socket(&self) -> &TcpStream {
        &self.sock
    }

    /// The fingerprint of the certificate the peer presented, once the
    /// handshake is done.
    pub fn peer_fingerprint(&self) -> Option<crate::Fingerprint> {
        self.conn.peer_certificates().and_then(|chain| chain.first()).map(crate::Fingerprint::of)
    }

    /// Drives the handshake to its end without sending application data,
    /// so that its failure is told apart from the first message's.
    pub fn complete_handshake(&mut self) -> io::Result<()> {
        while self.conn.is_handshaking() {
            self.conn.complete_io(&mut self.sock)?;
        }
        Ok(())
    }

    /// Gives the socket the records that wait for it, as many as it takes.
    /// `WouldBlock` once it takes no more and some are left.
    fn send_records(&mut self) -> io::Result<()> {
        while self.conn.wants_write() {
            self.conn.write_tls(&mut self.sock)?;
        }
        Ok(())
    }
}

impl<C, S> Read for TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.complete_handshake()?;
        loop {
            match self.conn.reader().read(buf) {
                // Nothing deciphered waits: the socket is asked for more.
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                read => return read,
            }
            // `WouldBlock` from a socket with nothing there leaves here.
            let read = self.conn.read_tls(&mut self.sock)?;
            if let Err(error) = self.conn.process_new_packets() {
                // The alert that says why goes out if the socket takes it.
                let _ = self.send_records();
                return Err(io::Error::new(io::ErrorKind::InvalidData, error));
            }
            // What the records asked to be answered with — a key update —
            // goes when the socket has room; a full one is no failure of
            // this read.
            match self.send_records() {
                Err(error) if error.kind() != io::ErrorKind::WouldBlock => return Err(error),
                _ => {}
            }
            if read == 0 {
                // The socket ended: what was deciphered before it, then
                // the end — clean, or cut short, as the reader tells them
                // apart.
                return match self.conn.reader().read(buf) {
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(0),
                    read => read,
                };
            }
        }
    }
}

impl<C, S> Write for TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    /// Takes what fits rustls' buffer of records not yet sent, and gives
    /// the socket what it takes. Never `Ok(0)` for bytes not taken — a
    /// writer above reads that as the connection's end — but `WouldBlock`:
    /// the buffer is full and the socket too.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.complete_handshake()?;
        match self.send_records() {
            Err(error) if error.kind() != io::ErrorKind::WouldBlock => return Err(error),
            _ => {}
        }
        let taken = self.conn.writer().write(buf)?;
        if taken == 0 && !buf.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        match self.send_records() {
            Err(error) if error.kind() != io::ErrorKind::WouldBlock => return Err(error),
            _ => {}
        }
        Ok(taken)
    }

    /// `WouldBlock` while records wait for a socket that takes no more.
    fn flush(&mut self) -> io::Result<()> {
        self.conn.writer().flush()?;
        self.send_records()?;
        self.sock.flush()
    }
}

impl<C, S> molf_proto::Transport for TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>> + Send + 'static,
    S: SideData + 'static,
{
    fn raw_socket(&self) -> molf_proto::RawSocket {
        molf_proto::Transport::raw_socket(&self.sock)
    }
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.sock.set_nonblocking(nonblocking)
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock.set_read_timeout(timeout)
    }
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock.set_write_timeout(timeout)
    }
}
