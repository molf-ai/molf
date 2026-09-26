//! One paired daemon: the connection to it, kept alive for as long as the
//! app is in front (MB7), and the list of its sessions as the daemon
//! tells it (MB2).
//!
//! Every address of the host is tried at once and the first handshake
//! wins. A lost connection is ordinary: the next attempt comes after a
//! pause that grows to thirty seconds and never gives up. A new `run` of
//! the daemon voids everything held: the list is asked for again, and
//! screens (MB-3) are attached again.

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use molf_client::{Client, Event};
use molf_proto::{Call, CallResult, Encoding, ExtraKey, SessionInfo, Update};
use molf_tls::{Fingerprint, Identity};

use crate::api::{HostState, Listener};

/// How long one address gets to answer: connect and both handshakes.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// How long `SubscribeSessions` may take to be answered.
const ANSWER: Duration = Duration::from_secs(10);

/// What the interface reads of a host, under one lock.
#[derive(Default)]
pub struct HostModel {
    pub state: HostState,
    pub sessions: Vec<SessionInfo>,
    pub extra_keys: Option<Vec<Vec<ExtraKey>>>,
    /// The daemon's `run`, for telling a restart from a hiccup (PR7).
    pub run: Option<String>,
}

impl HostModel {
    fn apply(&mut self, update: Update) -> bool {
        match update {
            Update::SessionAdded { session } => {
                if let Some(slot) = self.sessions.iter_mut().find(|s| s.id == session.id) {
                    *slot = session;
                } else {
                    // At the end of its section: pinned first (D115).
                    let at = if session.pinned {
                        self.sessions.iter().take_while(|s| s.pinned).count()
                    } else {
                        self.sessions.len()
                    };
                    self.sessions.insert(at, session);
                }
                true
            }
            Update::SessionChanged { session } => {
                let flipped = self.sessions.iter().any(|s| s.id == session.id && s.pinned != session.pinned);
                match self.sessions.iter_mut().find(|s| s.id == session.id) {
                    Some(slot) => *slot = session,
                    None => self.sessions.push(session),
                }
                if flipped {
                    let (mut pinned, rest): (Vec<_>, Vec<_>) = self.sessions.drain(..).partition(|s| s.pinned);
                    pinned.extend(rest);
                    self.sessions = pinned;
                }
                true
            }
            Update::SessionRemoved { session } => {
                let before = self.sessions.len();
                self.sessions.retain(|s| s.id != session);
                before != self.sessions.len()
            }
            Update::SessionsReordered { order } => {
                let mut ordered: Vec<SessionInfo> = Vec::with_capacity(self.sessions.len());
                for id in order {
                    if let Some(index) = self.sessions.iter().position(|s| s.id == id) {
                        ordered.push(self.sessions.remove(index));
                    }
                }
                ordered.append(&mut self.sessions);
                self.sessions = ordered;
                true
            }
            Update::MobileSettings { extra_keys } => {
                self.extra_keys = Some(extra_keys);
                false
            }
            _ => false,
        }
    }
}

/// A host's connection thread and what it holds.
pub struct HostLink {
    pub model: Arc<Mutex<HostModel>>,
    stop: Arc<AtomicBool>,
    wake: Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HostLink {
    pub fn start(
        fingerprint: Fingerprint,
        addrs: Vec<SocketAddr>,
        identity: Identity,
        listener: Arc<dyn Listener>,
        device_name: String,
    ) -> Self {
        let model = Arc::new(Mutex::new(HostModel::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (wake, woken) = channel();
        let worker = Worker {
            fingerprint,
            addrs,
            identity,
            listener,
            model: model.clone(),
            stop: stop.clone(),
            woken,
            device_name,
        };
        let thread = std::thread::Builder::new()
            .name(format!("host {}", fingerprint.short()))
            .spawn(move || worker.run())
            .expect("host thread");
        Self { model, stop, wake, thread: Some(thread) }
    }

    /// Ends the connection and the thread. Blocks until the thread is gone:
    /// the model is not touched after this returns.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    fingerprint: Fingerprint,
    addrs: Vec<SocketAddr>,
    identity: Identity,
    listener: Arc<dyn Listener>,
    model: Arc<Mutex<HostModel>>,
    stop: Arc<AtomicBool>,
    woken: Receiver<()>,
    device_name: String,
}

impl Worker {
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn set_state(&self, state: HostState) {
        let changed = {
            let mut model = self.model.lock().unwrap();
            let changed = model.state != state;
            model.state = state;
            changed
        };
        if changed {
            self.listener.hosts_changed();
        }
    }

    fn run(self) {
        let mut backoff = BACKOFF_START;
        let name = format!("molf-android/{} {}", env!("CARGO_PKG_VERSION"), self.device_name);
        loop {
            if self.stopping() {
                break;
            }
            self.set_state(HostState::Connecting);
            let Some(config) = molf_tls::client_config(&self.identity, self.fingerprint).ok() else { break };
            match connect_first(&self.addrs, config, &name) {
                Ok((framed, hello)) => {
                    backoff = BACKOFF_START;
                    self.serve(framed, hello);
                    if self.stopping() {
                        break;
                    }
                    // Lost: back at once, then with a growing pause.
                    continue;
                }
                Err(error) => {
                    tracing::info!(host = %self.fingerprint.short(), "unreachable: {error}");
                    self.set_state(HostState::Offline);
                    match self.woken.recv_timeout(backoff) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                }
            }
        }
        self.set_state(HostState::Offline);
    }

    /// One connection, from hello to close.
    fn serve(&self, framed: molf_proto::Framed<molf_tls::ClientStream>, hello: molf_proto::ServerHello) {
        let (events, incoming) = channel::<Event>();
        let client = match Client::start(framed, hello.clone(), Box::new(move |event| {
            let _ = events.send(event);
        })) {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!("connection thread did not start: {error}");
                return;
            }
        };
        // A new run of the daemon: what was held is void (PR7).
        {
            let mut model = self.model.lock().unwrap();
            if model.run.as_deref() != Some(hello.run.as_str()) {
                model.sessions.clear();
                model.run = Some(hello.run.clone());
            }
        }
        match client.call_blocking(Call::SubscribeSessions, ANSWER) {
            CallResult::Sessions { sessions } => {
                self.model.lock().unwrap().sessions = sessions;
            }
            other => {
                tracing::warn!(?other, "no session list");
                return;
            }
        }
        self.set_state(HostState::Connected);
        self.listener.sessions_changed(self.fingerprint.to_string());
        loop {
            if self.stopping() {
                return;
            }
            match incoming.recv_timeout(Duration::from_millis(250)) {
                Ok(Event::Update(update)) => {
                    let changed = self.model.lock().unwrap().apply(*update);
                    if changed {
                        self.listener.sessions_changed(self.fingerprint.to_string());
                    }
                }
                Ok(Event::Closed { .. }) | Err(RecvTimeoutError::Disconnected) => {
                    tracing::info!(host = %self.fingerprint.short(), "connection lost");
                    self.set_state(HostState::Connecting);
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

/// Every address at once; the first handshake wins (MB4). Blocks up to
/// `CONNECT_TIMEOUT`.
pub fn connect_first(
    addrs: &[SocketAddr],
    config: Arc<rustls::ClientConfig>,
    client: &str,
) -> Result<(molf_proto::Framed<molf_tls::ClientStream>, molf_proto::ServerHello), String> {
    if addrs.is_empty() {
        return Err("no address".into());
    }
    let (tx, rx) = channel();
    for addr in addrs {
        let (tx, config, client, addr) = (tx.clone(), config.clone(), client.to_string(), *addr);
        std::thread::Builder::new()
            .name(format!("connect {addr}"))
            .spawn(move || {
                let result = molf_client::connect_tls(addr, config, Encoding::MessagePack, &client, CONNECT_TIMEOUT);
                let _ = tx.send((addr, result));
            })
            .expect("connect thread");
    }
    drop(tx);
    let mut last_error = String::from("no address answered");
    while let Ok((addr, result)) = rx.recv() {
        match result {
            Ok(connected) => {
                tracing::info!(%addr, "connected");
                return Ok(connected);
            }
            Err(error) => last_error = format!("{addr}: {error}"),
        }
    }
    Err(last_error)
}
