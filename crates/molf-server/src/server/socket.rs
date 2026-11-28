//! The unix socket's side of accepting: one thread per client, counted
//! before its handshake; and the WebSocket handshake every connection makes,
//! here or after TLS (`net::accept`).

use std::{sync::Arc, time::Duration};

use molf_platform::socket::UnixListener;

use molf_proto::{Encoding, Framed, ProtocolError, Transport};

use super::{open, serve_opened};
use crate::hub::Hub;

/// How long a new connection may take to finish its handshake. It is counted
/// as a client from the moment it is accepted (see `serve`), and a client
/// keeps the daemon from leaving when idle: a stray connection that never
/// says anything must not keep it alive for ever. Generous next to what a
/// handshake over a local socket takes, which is well under a millisecond
/// (A7: nothing waits without a bound).
const SOCKET_HANDSHAKE: Duration = Duration::from_secs(2);

/// How long `serve` waits after a failed `accept` before the next one.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// The unix socket's clients: the window, the command line, the ssh proxy.
pub fn listen(listener: UnixListener, hub: Arc<Hub>) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                // Out of descriptors, `accept` fails at once and keeps
                // failing; retried without a pause it is a core spinning at
                // full speed until some connection ends.
                tracing::error!("accept failed: {error}");
                std::thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
        };
        // Counted here, before the handshake and before the thread: the idle
        // check counts clients under the same lock, and a connection it did
        // not count could be talking to a daemon that has decided to leave
        // (DM3).
        let opened = match open(&hub, None) {
            Ok(Some(opened)) => opened,
            Ok(None) => continue,
            Err(error) => {
                tracing::error!("connection refused: {error}");
                continue;
            }
        };
        let client = opened.client;
        let serving = hub.clone();
        let spawned = std::thread::Builder::new().name("connection".into()).spawn(move || {
            let hub = serving;
            let bounded = stream
                .set_read_timeout(Some(SOCKET_HANDSHAKE))
                .and_then(|()| stream.set_write_timeout(Some(SOCKET_HANDSHAKE)));
            let ended = match bounded {
                Ok(()) => serve_opened(stream, hub, opened, None, || {}).ended,
                Err(error) => {
                    // Counted in `open`: a client left counted keeps an
                    // idle daemon from leaving (DM3).
                    hub.remove_client(opened.client);
                    Err(error.into())
                }
            };
            if let Err(error) = ended
                && !matches!(error, ProtocolError::Closed)
            {
                // The kind of failure, never what was in the frames (DM3).
                tracing::warn!("connection ended: {error}");
            }
        });
        // Out of threads is this connection's failure, not the daemon's: a
        // panic here is an abort (`abort_on_panic`) and takes every terminal
        // with it. The stream is dropped with the closure, which the client
        // reads as a refusal; the count goes with it (DM3).
        if let Err(error) = spawned {
            tracing::error!("no thread for the connection: {error}");
            hub.remove_client(client);
        }
    }
}

/// Picks the encoding out of the WebSocket handshake (PR2). A peer speaking a
/// protocol this build cannot read is refused by the handshake itself, before
/// it has sent a message anybody might half-understand.
pub(super) fn handshake<S: Transport>(stream: S) -> Result<Framed<S>, ProtocolError> {
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};

    let mut chosen = None;
    // The shape is tungstenite's handshake callback, not ours to shrink.
    #[allow(clippy::result_large_err)]
    let negotiate = |request: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
        let offered = request
            .headers()
            .get_all("sec-websocket-protocol")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .find_map(molf_proto::parse_subprotocol);
        let Some((_, encoding)) = offered else {
            let mut error = ErrorResponse::new(Some(format!(
                "molf daemon speaks protocol {}.{} (json or msgpack)",
                molf_proto::PROTOCOL,
                molf_proto::WIRE
            )));
            *error.status_mut() = tungstenite::http::StatusCode::BAD_REQUEST;
            return Err(error);
        };
        chosen = Some(encoding);
        response
            .headers_mut()
            .insert("sec-websocket-protocol", molf_proto::subprotocol(encoding).parse().expect("ascii"));
        Ok(response)
    };
    let socket = tungstenite::accept_hdr_with_config(stream, negotiate, Some(molf_proto::wire::websocket()))
        .map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let encoding: Encoding = chosen.expect("set by the handshake callback");
    Ok(Framed::new(socket, encoding))
}
