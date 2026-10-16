//! A TLS connection over TCP as a `Transport`: what `Framed` and the
//! connection loops on both sides run over (MB5).

use std::{
    io::{self, Read, Write},
    net::TcpStream,
    ops::{Deref, DerefMut},
    time::Duration,
};

use rustls::{ClientConnection, ConnectionCommon, ServerConnection, SideData, StreamOwned};

pub struct TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    inner: StreamOwned<C, TcpStream>,
}

pub type ServerStream = TlsStream<ServerConnection, rustls::server::ServerConnectionData>;
pub type ClientStream = TlsStream<ClientConnection, rustls::client::ClientConnectionData>;

impl<C, S> TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    pub fn new(connection: C, socket: TcpStream) -> Self {
        Self { inner: StreamOwned::new(connection, socket) }
    }

    pub fn connection(&self) -> &C {
        &self.inner.conn
    }

    pub fn socket(&self) -> &TcpStream {
        &self.inner.sock
    }

    /// The fingerprint of the certificate the peer presented, once the
    /// handshake is done.
    pub fn peer_fingerprint(&self) -> Option<crate::Fingerprint> {
        self.inner.conn.peer_certificates().and_then(|chain| chain.first()).map(crate::Fingerprint::of)
    }

    /// Drives the handshake to its end without sending application data,
    /// so that its failure is told apart from the first message's.
    pub fn complete_handshake(&mut self) -> io::Result<()> {
        while self.inner.conn.is_handshaking() {
            self.inner.conn.complete_io(&mut self.inner.sock)?;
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
        self.inner.read(buf)
    }
}

impl<C, S> Write for TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<C, S> molf_proto::Transport for TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>> + Send + 'static,
    S: SideData + 'static,
{
    fn raw_socket(&self) -> molf_proto::RawSocket {
        molf_proto::Transport::raw_socket(&self.inner.sock)
    }
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.inner.sock.set_nonblocking(nonblocking)
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.sock.set_read_timeout(timeout)
    }
}

impl<C, S> Deref for TlsStream<C, S>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    type Target = StreamOwned<C, TcpStream>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}
