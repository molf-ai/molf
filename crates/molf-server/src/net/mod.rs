//! The daemon on the network (spec/mobile.md, MB4, MB5; D122, D126): its
//! own identity, the paired devices, the listeners on the named
//! interfaces, and the pairing window.
//!
//! One thread reconciles what `net.listen` asks for with what is bound,
//! every five seconds and whenever daemon.json is reread: an interface that
//! gets an address is listened on then, one that loses it is closed, and
//! `enabled: false` closes everything and ends every phone's connection.
//! The key is made once, at the first enabling, and never replaced by the
//! daemon itself: an unreadable key is a problem to show, not a reason for
//! a new one, which would unpair every phone at once.
//!
//! Locks: `devices` and `state` are never held together. `state` may be
//! held while the hub's registry is taken (telling the pairing's opener),
//! never the other way round: the hub calls in here without its registry.
//! The first key is made under `state`, so a handshake meanwhile waits in
//! `admits` for that once.
//!
//! The connections themselves are `accept`'s up to the protocol, and the
//! server's from there on.
//!
//! Called `net` and not `remote`: "remote" means another host reached by
//! `ssh` (D201, D206), which has nothing to do with this. The name is one
//! everywhere (D250): daemon.json's `net` section, `net/` in the state
//! folder, `NetStatus` and the `Net*` problems in the protocol.

pub mod accept;
pub mod devices;
pub mod listen;

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use molf_platform::Dirs;
use molf_proto::{
    CallError, CallResult, Condition, DeviceInfo, ErrorCode, PairingClosedReason, RefusedReason, Update, WirePath,
};
use molf_tls::{Fingerprint, Identity, PairingLink};

use crate::{hub::Hub, signal::Signal};
use devices::{DeviceRecord, Devices};
use listen::{AddressSource, ListenSpec, Listener};

/// How often the addresses of the named interfaces are looked at.
const POLL: Duration = Duration::from_secs(5);
/// How long a pairing secret lives (MB4).
pub const PAIRING_LIFETIME: Duration = Duration::from_secs(300);
/// Unknown certificates admitted at once while the window is open.
const GUEST_SLOTS: u32 = 4;

/// What a connection is once its certificate is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// A paired phone.
    Device(Fingerprint),
    /// An unknown certificate, admitted because the pairing window is open;
    /// it may call `Pair` and nothing else.
    Guest(Fingerprint),
}

impl Peer {
    pub fn fingerprint(self) -> Fingerprint {
        match self {
            Peer::Device(fingerprint) | Peer::Guest(fingerprint) => fingerprint,
        }
    }
}

struct Pairing {
    id: u64,
    secret: String,
    /// The client that opened it: the dialog or `--pair`.
    opener: u64,
    opened: Instant,
}

impl Pairing {
    fn expired(&self) -> bool {
        self.opened.elapsed() >= PAIRING_LIFETIME
    }
}

#[derive(Default)]
struct State {
    enabled: bool,
    listen: Vec<String>,
    identity: Option<Arc<Identity>>,
    server_config: Option<Arc<rustls::ServerConfig>>,
    identity_problem: Option<Condition>,
    listen_problems: Vec<Condition>,
    /// By the address asked for; the listener knows the one bound (`lo:0`
    /// asks for port 0 and gets one).
    listeners: HashMap<SocketAddr, Listener>,
    pairing: Option<Pairing>,
    next_pairing: u64,
    guests: u32,
    stopping: bool,
}

pub struct Net {
    /// Handshakes under way on every listener (`accept::HANDSHAKES`).
    handshakes: Arc<std::sync::atomic::AtomicUsize>,
    hub: Weak<Hub>,
    dir: PathBuf,
    state: Mutex<State>,
    devices: Mutex<Devices>,
    signal: Signal,
    addresses: Box<dyn AddressSource>,
}

impl Net {
    pub fn new(hub: Weak<Hub>, dirs: &Dirs, addresses: Box<dyn AddressSource>) -> Self {
        // The key and the devices. A folder an earlier build kept as
        // `remote/` is moved here by hand, once, or the phones pair anew
        // (D250; no compatibility before the first release, D209).
        let dir = dirs.state.join("net");
        Self {
            handshakes: Arc::default(),
            hub,
            devices: Mutex::new(Devices::load(&dir.join("devices.json"))),
            dir,
            state: Mutex::new(State::default()),
            signal: Signal::default(),
            addresses,
        }
    }

    /// Starts the reconciling thread. Once, after the hub exists.
    pub fn start(self: &Arc<Self>) {
        let net = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("net".into())
            .spawn(move || {
                loop {
                    let Some(net) = net.upgrade() else { return };
                    if net.state.lock().unwrap().stopping {
                        return;
                    }
                    net.reconcile();
                    net.signal.wait(Some(Instant::now() + POLL));
                }
            })
            .expect("net thread");
    }

    /// New values from daemon.json: applied by the thread, now.
    pub fn configure(&self, settings: &molf_settings::daemon::Net) {
        let mut state = self.state.lock().unwrap();
        state.enabled = settings.enabled;
        state.listen = settings.listen.clone();
        drop(state);
        self.signal.raise();
    }

    pub fn identity_fingerprint(&self) -> Option<Fingerprint> {
        self.state.lock().unwrap().identity.as_ref().map(|i| i.fingerprint)
    }

    /// Reconciles now rather than at the next five-second look.
    pub fn poke(&self) {
        self.signal.raise();
    }

    /// Closes every listener and every phone's connection. For leaving.
    pub fn stop(&self) {
        let listeners: Vec<Listener> = {
            let mut state = self.state.lock().unwrap();
            state.stopping = true;
            state.listeners.drain().map(|(_, l)| l).collect()
        };
        self.signal.raise();
        for listener in listeners {
            listener.close();
        }
        if let Some(hub) = self.hub.upgrade() {
            hub.close_peers(|_| true);
        }
        self.devices.lock().unwrap().flush();
    }

    /// The addresses bound right now, for the pairing link and the tests.
    pub fn bound(&self) -> Vec<SocketAddr> {
        let mut addrs: Vec<SocketAddr> = self.state.lock().unwrap().listeners.values().map(|l| l.local).collect();
        addrs.sort();
        addrs
    }

    /// Each `net.listen` entry and what it is bound to now, with the
    /// interfaces there are to choose from (C13). Read from the listeners
    /// the thread keeps, not worked out again: a port that is taken shows
    /// as bound to nothing, which is the truth.
    pub fn status(&self, connected: u32) -> molf_proto::NetStatus {
        let state = self.state.lock().unwrap();
        let bound: Vec<SocketAddr> = state.listeners.keys().copied().collect();
        let listening = state
            .listen
            .iter()
            .map(|entry| {
                let wanted =
                    ListenSpec::parse(entry).map(|spec| spec.resolve(self.addresses.as_ref())).unwrap_or_default();
                molf_proto::ListenStatus {
                    entry: entry.clone(),
                    bound: wanted.iter().filter(|addr| bound.contains(addr)).map(ToString::to_string).collect(),
                }
            })
            .collect();
        let listening = if state.enabled { listening } else { Vec::new() };
        let interfaces = self
            .addresses
            .interfaces()
            .into_iter()
            .map(|(name, addrs)| molf_proto::Interface { name, addrs: addrs.iter().map(ToString::to_string).collect() })
            .collect();
        molf_proto::NetStatus { listening, connected, interfaces }
    }

    pub fn problems(&self) -> Vec<Condition> {
        let state = self.state.lock().unwrap();
        state.identity_problem.iter().chain(&state.listen_problems).cloned().collect()
    }

    // ------------------------------------------------------------ reconciling

    fn reconcile(self: &Arc<Self>) {
        let before = self.problems();
        let mut to_close = Vec::new();
        let mut close_connections = false;
        {
            let mut state = self.state.lock().unwrap();
            if state.stopping {
                return;
            }
            if !state.enabled {
                to_close.extend(state.listeners.drain().map(|(_, l)| l));
                state.listen_problems.clear();
                state.identity_problem = None;
                // Every time, not only when a listener went now: a phone
                // stays connected after its interface lost the address.
                close_connections = true;
                if let Some(pairing) = state.pairing.take() {
                    self.tell_opener(&pairing, PairingClosedReason::Expired);
                }
            } else {
                self.ensure_identity(&mut state);
                if state.identity.is_none() {
                    to_close.extend(state.listeners.drain().map(|(_, l)| l));
                    state.listen_problems.clear();
                } else {
                    self.reconcile_listeners(&mut state, &mut to_close);
                }
            }
        }
        for listener in to_close {
            listener.close();
        }
        if close_connections && let Some(hub) = self.hub.upgrade() {
            hub.close_peers(|_| true);
        }
        let after = self.problems();
        if before != after
            && let Some(hub) = self.hub.upgrade()
        {
            hub.net_problems_changed();
        }
    }

    /// Loads or makes the daemon's key and certificate (MB-1). A file that
    /// is there and unreadable is reported and left alone.
    fn ensure_identity(&self, state: &mut State) {
        if state.identity.is_some() {
            return;
        }
        let identity = match Identity::load(&self.dir) {
            Ok(Some(identity)) => identity,
            Ok(None) => {
                let identity = Identity::generate("molf");
                if let Err(error) = identity.save(&self.dir) {
                    tracing::error!("network identity not written: {error}");
                    state.identity_problem = Some(identity_condition(self.dir.join("key.pem"), &error));
                    return;
                }
                tracing::info!(fingerprint = %identity.fingerprint.short(), "made the daemon's network identity");
                identity
            }
            Err(error) => {
                tracing::error!("network identity unreadable: {error}");
                state.identity_problem = Some(identity_condition(self.dir.join("key.pem"), &error));
                return;
            }
        };
        let net = self.hub.upgrade().map(|hub| Arc::downgrade(hub.net()));
        let trust: molf_tls::Trust = Arc::new(move |fingerprint| {
            net.as_ref().and_then(Weak::upgrade).is_some_and(|net| net.admits(fingerprint))
        });
        match molf_tls::server_config(&identity, trust) {
            Ok(config) => {
                state.server_config = Some(config);
                state.identity = Some(Arc::new(identity));
                state.identity_problem = None;
            }
            Err(error) => {
                tracing::error!("network tls configuration failed: {error}");
                state.identity_problem = Some(identity_condition(self.dir.join("cert.pem"), &error));
            }
        }
    }

    fn reconcile_listeners(self: &Arc<Self>, state: &mut State, to_close: &mut Vec<Listener>) {
        // Each address with the entry that asked for it: a port taken is
        // said about the entry, which is what the Devices page has a row
        // for (D330), while the address stays what was tried.
        let mut wanted: Vec<(SocketAddr, &String)> = Vec::new();
        let mut problems = Vec::new();
        for entry in &state.listen {
            match ListenSpec::parse(entry) {
                Ok(spec) => wanted.extend(spec.resolve(self.addresses.as_ref()).into_iter().map(|addr| (addr, entry))),
                Err(detail) => problems.push(listen_condition(entry.clone(), entry, detail)),
            }
        }
        wanted.sort();
        wanted.dedup_by_key(|(addr, _)| *addr);
        let gone: Vec<SocketAddr> =
            state.listeners.keys().filter(|addr| !wanted.iter().any(|(want, _)| want == *addr)).copied().collect();
        for addr in gone {
            if let Some(listener) = state.listeners.remove(&addr) {
                to_close.push(listener);
            }
        }
        let mut bound = Vec::new();
        for (addr, entry) in wanted {
            if state.listeners.contains_key(&addr) {
                continue;
            }
            match Listener::bind(addr, self.hub.clone()) {
                Ok(listener) => bound.push((addr, listener)),
                Err(error) => {
                    // Tried again at the next look: a port in use frees up.
                    problems.push(listen_condition(addr.to_string(), entry, error.to_string()));
                }
            }
        }
        state.listeners.extend(bound);
        if state.listen_problems != problems {
            for problem in &problems {
                tracing::warn!("{problem:?}");
            }
            state.listen_problems = problems;
        }
    }

    // ------------------------------------------------------------ admission

    /// The whole admission at the TLS handshake (MB4): a paired device, or
    /// anybody while the pairing window is open.
    pub fn admits(&self, fingerprint: &Fingerprint) -> bool {
        if self.devices.lock().unwrap().find(fingerprint).is_some() {
            return true;
        }
        let state = self.state.lock().unwrap();
        state.pairing.as_ref().is_some_and(|p| !p.expired())
    }

    /// The server side of TLS, once the identity is there.
    pub fn server_config(&self) -> Option<Arc<rustls::ServerConfig>> {
        self.state.lock().unwrap().server_config.clone()
    }

    /// After the handshake: who this is. `None` closes the connection — a
    /// stranger with no window open, or the fifth guest at once.
    pub fn arrived(&self, fingerprint: Fingerprint) -> Option<Peer> {
        {
            let mut devices = self.devices.lock().unwrap();
            if let Some(record) = devices.find_mut(&fingerprint) {
                record.last_seen = Some(devices::now_secs());
                devices.save();
                return Some(Peer::Device(fingerprint));
            }
        }
        let mut state = self.state.lock().unwrap();
        if state.pairing.as_ref().is_none_or(|p| p.expired()) {
            return None;
        }
        if state.guests >= GUEST_SLOTS {
            tracing::warn!(fingerprint = %fingerprint.short(), "a fifth unknown certificate while pairing; closed");
            return None;
        }
        state.guests += 1;
        Some(Peer::Guest(fingerprint))
    }

    pub fn left(&self, peer: Peer) {
        if let Peer::Guest(_) = peer {
            let mut state = self.state.lock().unwrap();
            state.guests = state.guests.saturating_sub(1);
        }
    }

    // ------------------------------------------------------------ pairing

    /// `OpenPairing` from a local client (MB4).
    pub fn open_pairing(self: &Arc<Self>, opener: u64) -> Result<CallResult, CallError> {
        let mut state = self.state.lock().unwrap();
        if !state.enabled {
            return Err(CallError::refused(RefusedReason::NetDisabled));
        }
        let Some(identity) = state.identity.clone() else {
            return Err(CallError::failed("the daemon's network identity is not available"));
        };
        let mut addrs: Vec<SocketAddr> = state.listeners.values().map(|l| l.local).collect();
        addrs.sort();
        if addrs.is_empty() {
            return Err(CallError::refused(RefusedReason::NoAddress));
        }
        if let Some(previous) = state.pairing.take() {
            self.tell_opener(&previous, PairingClosedReason::Expired);
        }
        let id = state.next_pairing;
        state.next_pairing += 1;
        let secret = molf_tls::pairing_secret();
        state.pairing = Some(Pairing { id, secret: secret.clone(), opener, opened: Instant::now() });
        drop(state);

        let net = Arc::downgrade(self);
        if let Some(hub) = self.hub.upgrade() {
            hub.after(PAIRING_LIFETIME, move || {
                if let Some(net) = net.upgrade() {
                    net.expire_pairing(id);
                }
            });
        }
        // The phone keeps the name it was paired under until a hello says
        // another (D218).
        let name =
            self.hub.upgrade().map(|hub| hub.name()).unwrap_or_else(|| molf_platform::system::hostname().to_string());
        let link = PairingLink { addrs: addrs.clone(), fingerprint: identity.fingerprint, secret, name: name.clone() };
        tracing::info!("pairing window open for {PAIRING_LIFETIME:?}");
        Ok(CallResult::PairingOpened {
            id,
            link: link.to_string(),
            addrs: addrs.iter().map(ToString::to_string).collect(),
            fingerprint: identity.fingerprint.to_string(),
            name,
            expires_in_secs: PAIRING_LIFETIME.as_secs(),
        })
    }

    fn expire_pairing(&self, id: u64) {
        let mut state = self.state.lock().unwrap();
        if state.pairing.as_ref().is_some_and(|p| p.id == id) {
            let pairing = state.pairing.take().expect("checked");
            drop(state);
            tracing::info!("pairing window expired");
            self.tell_opener(&pairing, PairingClosedReason::Expired);
        }
    }

    /// `Pair` from a guest, or from a paired phone that has forgotten this
    /// host (D130). Right: the device is written down — anew, for a
    /// known one — and told to the window. Wrong: the window closes — one
    /// attempt is all a code gets — and a guest's connection ends too, which
    /// the caller does. A guest's slot is the caller's to free: a known
    /// phone took none.
    pub fn pair(&self, phone: Fingerprint, secret: &str, name: String) -> Result<DeviceInfo, CallError> {
        let mut state = self.state.lock().unwrap();
        let Some(pairing) = state.pairing.take_if(|p| !p.expired()) else {
            state.pairing = None;
            return Err(CallError::refused(RefusedReason::PairingClosed));
        };
        drop(state);
        if !molf_tls::secrets_match(&pairing.secret, secret) {
            tracing::warn!(fingerprint = %phone.short(), "pairing failed: wrong secret");
            self.tell_opener(&pairing, PairingClosedReason::Failed);
            return Err(CallError::refused(RefusedReason::PairingClosed));
        }
        let name = name.trim().to_string();
        let record = DeviceRecord {
            fingerprint: phone.to_string(),
            name: if name.is_empty() { "phone".to_string() } else { name },
            paired_at: devices::now_secs(),
            last_seen: Some(devices::now_secs()),
        };
        let info = record.info();
        {
            let mut devices = self.devices.lock().unwrap();
            devices.records.retain(|r| r.fingerprint != record.fingerprint);
            devices.records.push(record);
            devices.save();
        }
        tracing::info!(name = %info.name, fingerprint = %phone.short(), "paired");
        self.tell_opener(&pairing, PairingClosedReason::Paired);
        if let Some(hub) = self.hub.upgrade() {
            hub.broadcast(Update::DevicePaired { device: info.clone() });
        }
        Ok(info)
    }

    fn tell_opener(&self, pairing: &Pairing, reason: PairingClosedReason) {
        if let Some(hub) = self.hub.upgrade() {
            hub.send_to(pairing.opener, Update::PairingClosed { id: pairing.id, reason });
        }
    }

    // ------------------------------------------------------------ devices

    pub fn devices(&self) -> Vec<DeviceInfo> {
        self.devices.lock().unwrap().records.iter().map(DeviceRecord::info).collect()
    }

    /// Forgets the device and ends its connections at once (MB4).
    pub fn revoke(&self, fingerprint: &str) -> Result<(), CallError> {
        let Some(fingerprint) = Fingerprint::parse(fingerprint) else {
            return Err(CallError::new(ErrorCode::Unsupported).with_message("a fingerprint is 64 hex digits"));
        };
        {
            let mut devices = self.devices.lock().unwrap();
            let before = devices.records.len();
            devices.records.retain(|r| r.fingerprint() != Some(fingerprint));
            if devices.records.len() == before {
                return Err(CallError::refused(RefusedReason::NoSuchDevice));
            }
            devices.save();
        }
        tracing::info!(fingerprint = %fingerprint.short(), "revoked");
        if let Some(hub) = self.hub.upgrade() {
            hub.close_peers(|peer| peer == fingerprint);
        }
        Ok(())
    }
}

/// An entry of `net.listen` not listened on: about its row on the Devices
/// page, which is where it is turned off or changed (D330).
fn listen_condition(listen: String, entry: &str, detail: String) -> Condition {
    Condition {
        kind: molf_proto::ConditionKind::NetListen { listen, detail },
        level: molf_proto::Level::Attention,
        about: Some(molf_proto::About {
            file: molf_proto::ConfigFile::Daemon,
            key: vec!["net".into(), "listen".into(), entry.to_string()],
            place: None,
        }),
        remedies: vec![molf_proto::Remedy::ShowSetting],
    }
}

/// Without its key no phone is let in at all: an error, not a warning.
/// Nothing for a button to do — the file is the person's to look at.
fn identity_condition(path: std::path::PathBuf, error: &dyn std::fmt::Display) -> Condition {
    Condition {
        kind: molf_proto::ConditionKind::NetIdentity { path: WirePath::new(path), detail: error.to_string() },
        level: molf_proto::Level::Error,
        about: Some(molf_proto::About { file: molf_proto::ConfigFile::Daemon, key: vec!["net".into()], place: None }),
        remedies: Vec::new(),
    }
}
