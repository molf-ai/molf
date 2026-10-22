//! A path to the daemon from any network (D176): iroh carries the bytes of
//! the phone's connection, and nothing else changes. The daemon's side hands
//! every stream to the listener code as a loopback socket; the phone's side
//! is a loopback address the TLS client connects to. Who may connect is still
//! decided by TLS with pinned certificates: an iroh key is an address, not an
//! identity.
//!
//! The tunnel's own runtime keeps tokio inside this crate: the daemon and the
//! phone's core stay synchronous.

use std::{
    future::Future,
    io,
    net::{Ipv4Addr, SocketAddr},
    str::FromStr,
    sync::Arc,
};

use iroh::{Endpoint, EndpointId, SecretKey, endpoint::presets};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Mutex,
};

pub const ALPN: &[u8] = b"molf/1";

/// How long `serve` waits to be findable before it returns anyway.
const ONLINE: std::time::Duration = std::time::Duration::from_secs(15);

const CLOSING: std::time::Duration = std::time::Duration::from_millis(500);

pub struct Tunnel {
    runtime: tokio::runtime::Runtime,
    endpoint: Endpoint,
}

// One worker, and every future spawned onto it: iroh's network monitor lists
// interfaces through SystemConfiguration, which crashes when two threads call it at once.
fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("iroh").enable_all().build()
}

fn on_worker<T: Send + 'static>(
    runtime: &tokio::runtime::Runtime,
    work: impl Future<Output = io::Result<T>> + Send + 'static,
) -> io::Result<T> {
    runtime.block_on(runtime.spawn(work)).map_err(other)?
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

impl Tunnel {
    /// The daemon's side, under the key `secret`: every stream a phone
    /// opens reaches `accept` as a socket, with the address it came from on
    /// this machine. Returns once the endpoint is findable by its id, or
    /// after `ONLINE` without a network.
    pub fn serve(
        secret: [u8; 32],
        accept: impl Fn(std::net::TcpStream, SocketAddr) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let runtime = runtime()?;
        let endpoint = on_worker(&runtime, async move {
            Endpoint::builder(presets::N0)
                .secret_key(SecretKey::from_bytes(&secret))
                .alpns(vec![ALPN.to_vec()])
                .bind()
                .await
                .map_err(other)
        })?;
        let waiting = endpoint.clone();
        if on_worker(&runtime, async move { Ok(tokio::time::timeout(ONLINE, waiting.online()).await.is_err()) })? {
            tracing::warn!("iroh: no relay reached yet; phones on other networks wait until it is");
        }
        let loopback = on_worker(&runtime, TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
        let pairs = Arc::new(Mutex::new(loopback));
        let accept = Arc::new(accept);
        let serving = endpoint.clone();
        runtime.spawn(async move {
            while let Some(incoming) = serving.accept().await {
                let (pairs, accept) = (pairs.clone(), accept.clone());
                tokio::spawn(async move {
                    let Ok(connection) = incoming.await else { return };
                    while let Ok((send, recv)) = connection.accept_bi().await {
                        let Ok((near, far, from)) = pair(&pairs).await else { return };
                        accept(far, from);
                        tokio::spawn(carry(near, send, recv));
                    }
                });
            }
        });
        Ok(Self { runtime, endpoint })
    }

    /// The phone's side: an address on this machine whose every connection
    /// is carried to the daemon `id`.
    pub fn dial(id: &str) -> io::Result<(Self, SocketAddr)> {
        let daemon = EndpointId::from_str(id).map_err(other)?;
        let runtime = runtime()?;
        let endpoint = on_worker(&runtime, async { Endpoint::bind(presets::N0).await.map_err(other) })?;
        let listener = on_worker(&runtime, TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
        let address = listener.local_addr()?;
        let dialing = endpoint.clone();
        runtime.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let _ = socket.set_nodelay(true);
                let dialing = dialing.clone();
                tokio::spawn(async move {
                    let connection = match dialing.connect(daemon, ALPN).await {
                        Ok(connection) => connection,
                        Err(error) => return tracing::info!("iroh: the daemon did not answer: {error}"),
                    };
                    let Ok((send, recv)) = connection.open_bi().await else { return };
                    carry(socket, send, recv).await;
                    connection.close(0u32.into(), b"done");
                });
            }
        });
        Ok((Self { runtime, endpoint }, address))
    }

    /// The daemon's id, as the pairing link carries it.
    pub fn id(&self) -> String {
        self.endpoint.id().to_string()
    }

    /// The key of a new daemon, to be kept with its certificate.
    pub fn new_secret() -> [u8; 32] {
        SecretKey::generate().to_bytes()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let endpoint = self.endpoint.clone();
        let _ = on_worker(&self.runtime, async move {
            let _ = tokio::time::timeout(CLOSING, endpoint.close()).await;
            Ok(())
        });
    }
}

/// Two ends of one loopback connection, made one pair at a time so that no
/// stream is ever handed another's socket.
async fn pair(listener: &Mutex<TcpListener>) -> io::Result<(TcpStream, std::net::TcpStream, SocketAddr)> {
    let listener = listener.lock().await;
    let near = TcpStream::connect(listener.local_addr()?).await?;
    let (far, from) = listener.accept().await?;
    near.set_nodelay(true)?;
    let far = far.into_std()?;
    far.set_nonblocking(false)?;
    Ok((near, far, from))
}

async fn carry(mut socket: TcpStream, mut send: iroh::endpoint::SendStream, recv: iroh::endpoint::RecvStream) {
    let mut stream = tokio::io::join(recv, &mut send);
    if let Err(error) = tokio::io::copy_bidirectional(&mut socket, &mut stream).await {
        tracing::debug!("tunnel stream ended: {error}");
    }
    let _ = send.finish();
}
