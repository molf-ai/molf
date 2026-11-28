//! The stand-in daemon (TS2): the daemon as the window sees it, in memory.

use super::*;

/// An answer the stand-in holds back.
pub(super) type Reply = Box<dyn FnOnce(CallResult) + Send>;

/// A picture the stand-in has: width, height, how its bytes are to be
/// read, and the bytes.
pub(super) type Picture = (u32, u32, molf_proto::ImageFormat, Vec<u8>);

/// The daemon as the window sees it, in memory: sessions named by their
/// number, and every call answered the daemon's way — the update it causes,
/// then its answer, through the one channel.
#[derive(Default)]
pub(super) struct StandIn {
    pub(super) events: RefCell<Option<Events>>,
    pub(super) sessions: RefCell<Vec<SessionInfo>>,
    pub(super) next: RefCell<u64>,
    /// Spawned programs exit before the daemon lists them.
    pub(super) exit_at_once: std::cell::Cell<bool>,
    /// What `RegisterGui` is answered with, when not the seat.
    pub(super) register: RefCell<Option<CallResult>>,
    /// News sent ahead of the answer to `Subscribe`: what reaches the
    /// window between taking the seat and having the list.
    pub(super) before_list: RefCell<Vec<Update>>,
    /// Every call, in the order it was made.
    pub(super) calls: RefCell<Vec<Call>>,
    /// Sessions with a program in the foreground: `Kill` with `if_idle` is
    /// refused for them (D289).
    pub(super) busy: RefCell<std::collections::HashSet<u64>>,
    /// What `OpenPairing` is answered with (MB4); `None` is a plain Ok
    /// that the dialog cannot show.
    pub(super) pairing: RefCell<Option<CallResult>>,
    /// The paired phones `ListDevices` lists; `RevokeDevice` takes one out.
    pub(super) devices: RefCell<Vec<molf_proto::DeviceInfo>>,
    /// `voice.enabled` off in this daemon's json (V8); on by default here,
    /// so that the dictation tests have a key that does something.
    pub(super) voice_off: std::cell::Cell<bool>,
    /// `daemon.json`'s values as this daemon holds them (C13): the
    /// defaults until an edit arrives.
    pub(super) daemon_json: RefCell<Option<serde_json::Value>>,
    /// What this daemon's hello says of its machine; `None` is the
    /// window's own machine, as a daemon it started would say.
    pub(super) machine: RefCell<Option<molf_proto::Machine>>,
    /// Why it cannot be reached: what `ssh` says, or molf's own reason.
    pub(super) unreachable: RefCell<Option<crate::gui::host::driver::Failure>>,
    /// ssh lets molf in, and molf itself is not there.
    pub(super) bare: std::cell::Cell<bool>,
    /// A daemon of another build runs, until a connection replaces it
    /// (D204, DM20).
    pub(super) other_build: std::cell::Cell<bool>,
    /// The next connection replaces a daemon of another build.
    pub(super) replace: std::cell::Cell<bool>,
    /// How many times one was replaced.
    pub(super) replaced: std::cell::Cell<u32>,
    /// A try says nothing until the test does, through `events`: `ssh`
    /// waiting on a question.
    pub(super) hang: std::cell::Cell<bool>,
    /// A copy goes on until stopped, rather than failing.
    pub(super) slow_install: std::cell::Cell<bool>,
    /// Copies of the server asked for (D212); each one fails, the disk
    /// over there full — unless `slow_install` keeps it going.
    pub(super) installs: std::cell::Cell<u32>,
    /// How many copies were stopped (D345).
    pub(super) installs_stopped: std::cell::Cell<u32>,
    /// What the window last said of its questions (`Backend::asking`).
    pub(super) asking: std::cell::Cell<bool>,
    /// How many times it was asked to stop (`Backend::stop`): of the
    /// master, not by a call (D319).
    pub(super) stops: std::cell::Cell<u32>,
    /// Pieces of a file are taken and not answered: an upload that goes on
    /// until the test lets it.
    pub(super) slow_files: std::cell::Cell<bool>,
    /// Pieces of a file are refused: the connection lost under an upload.
    pub(super) refuse_files: std::cell::Cell<bool>,
    pub(super) unanswered: RefCell<Vec<Reply>>,
    /// The pictures this daemon has, by key (D363): their size, how their
    /// bytes are to be read, and the bytes.
    pub(super) pictures: RefCell<std::collections::HashMap<u64, Picture>>,
    /// Calls about pictures are held back, each with its answer, until the
    /// test lets them go (`let_pictures`): a slow link.
    pub(super) slow_pictures: std::cell::Cell<bool>,
    pub(super) held_pictures: RefCell<std::collections::VecDeque<(Reply, CallResult)>>,
}

impl StandIn {
    pub(super) fn machine(&self) -> molf_proto::Machine {
        self.machine
            .borrow()
            .clone()
            .unwrap_or_else(|| molf_client::machine::local(&molf_platform::Dirs::new("/c", "/s", "/r")))
    }

    pub(super) fn daemon_settings(&self) -> molf_proto::DaemonSettingsState {
        let mut json = self.daemon_json.borrow_mut();
        let values = json
            .get_or_insert_with(|| {
                molf_settings::document::defaults::<molf_settings::DaemonSettings>(molf_platform::Platform::Linux)
            })
            .clone();
        molf_proto::DaemonSettingsState { values, overridden: Vec::new() }
    }

    pub(super) fn edit_daemon_settings(&self, edits: Vec<molf_proto::SettingEdit>) {
        self.daemon_settings();
        let mut json = self.daemon_json.borrow_mut();
        let root = json.as_mut().unwrap();
        for edit in edits {
            let (last, parents) = edit.path.split_last().unwrap();
            let mut node = &mut *root;
            for part in parents {
                node = node.as_object_mut().unwrap().entry(part.clone()).or_insert(serde_json::json!({}));
            }
            node.as_object_mut().unwrap().insert(last.clone(), edit.value.unwrap_or(serde_json::Value::Null));
        }
    }
}

impl StandIn {
    pub(super) fn answer(&self, call: Call) -> (CallResult, Vec<Update>) {
        let mut sessions = self.sessions.borrow_mut();
        let changed = |info: &SessionInfo| vec![Update::SessionChanged { session: info.clone() }];
        self.calls.borrow_mut().push(call.clone());
        match call {
            Call::RegisterGui => (self.register.borrow().clone().unwrap_or(CallResult::Ok), Vec::new()),
            Call::Subscribe => {
                let state = molf_proto::DaemonState {
                    sessions: sessions.clone(),
                    voice: !self.voice_off.get(),
                    name: self.machine().name,
                    ..Default::default()
                };
                (CallResult::State(state), std::mem::take(&mut *self.before_list.borrow_mut()))
            }
            Call::Spawn(spawn) => {
                let mut next = self.next.borrow_mut();
                *next += 1;
                let info = SessionInfo {
                    id: molf_proto::SessionId(*next),
                    incarnation: 1,
                    name: format!("session {next}"),
                    user_name: None,
                    cwd: spawn.cwd,
                    title: String::new(),
                    cols: 80,
                    rows: 24,
                    lifecycle: molf_proto::Lifecycle::Running,
                    agent: None,
                    notice: None,
                };
                if self.exit_at_once.get() {
                    return (CallResult::Spawned { session: info }, Vec::new());
                }
                sessions.push(info.clone());
                (CallResult::Spawned { session: info.clone() }, vec![Update::SessionAdded { session: info }])
            }
            Call::Rename { session, name } => match sessions.iter_mut().find(|s| s.id == session) {
                Some(info) => {
                    info.name = name.clone().unwrap_or_else(|| format!("session {}", session.0));
                    info.user_name = name;
                    (CallResult::Ok, changed(info))
                }
                None => {
                    (CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::NoSuchSession)), Vec::new())
                }
            },
            Call::Kill { session, if_idle, .. } => {
                if if_idle && self.busy.borrow().contains(&session.0) {
                    let error = molf_proto::CallError::program_running("vim");
                    return (CallResult::Error(error), Vec::new());
                }
                sessions.retain(|s| s.id != session);
                (CallResult::Ok, vec![Update::SessionRemoved { session }])
            }
            // What Shut down daemon would end (D302).
            Call::RunningPrograms => {
                let count = self.busy.borrow().len() as u32;
                (CallResult::RunningPrograms { count, program: (count > 0).then(|| "claude".into()) }, Vec::new())
            }
            Call::MarkSeen { session } => match sessions.iter_mut().find(|s| s.id == session) {
                Some(info) => {
                    if let Some(agent) = info.agent.as_mut() {
                        agent.seen = true;
                    }
                    (CallResult::Ok, changed(info))
                }
                None => (CallResult::Ok, Vec::new()),
            },
            Call::OpenPairing => (self.pairing.borrow().clone().unwrap_or(CallResult::Ok), Vec::new()),
            Call::ListDevices => (CallResult::Devices { devices: self.devices.borrow().clone() }, Vec::new()),
            Call::RevokeDevice { fingerprint } => {
                self.devices.borrow_mut().retain(|d| d.fingerprint != fingerprint);
                (CallResult::Ok, Vec::new())
            }
            Call::SubscribeDaemonSettings => (CallResult::DaemonSettings(self.daemon_settings()), Vec::new()),
            Call::EditDaemonSettings { edits } => {
                self.edit_daemon_settings(edits);
                (CallResult::Ok, vec![Update::DaemonSettings(self.daemon_settings())])
            }
            Call::NetStatus => (
                CallResult::NetStatus(molf_proto::NetStatus {
                    listening: Vec::new(),
                    connected: 0,
                    interfaces: vec![
                        molf_proto::Interface { name: "wlan0".into(), addrs: vec!["192.168.1.40".into()] },
                        molf_proto::Interface { name: "tailscale0".into(), addrs: vec!["100.94.12.7".into()] },
                        molf_proto::Interface { name: "lo".into(), addrs: vec!["127.0.0.1".into()] },
                    ],
                }),
                Vec::new(),
            ),
            // Pieces are kept nowhere — the daemon's own tests see files
            // arrive — and refused while `refuse_files` says so.
            Call::FileChunk { .. } if self.refuse_files.get() => {
                (CallResult::Error(molf_proto::CallError::failed("connection closed")), Vec::new())
            }
            Call::FileBegin { name, .. } => {
                let path = molf_proto::WirePath::new(format!("/r/files/{name}"));
                (CallResult::FileBegun { file: self.calls.borrow().len() as u64, path }, Vec::new())
            }
            Call::AudioBegin { .. } => (CallResult::AudioBegun { audio: self.calls.borrow().len() as u64 }, Vec::new()),
            Call::ImageBegin { image, .. } => match self.pictures.borrow().get(&image) {
                Some((width, height, format, bytes)) => {
                    let (width, height, format, size) = (*width, *height, *format, bytes.len() as u64);
                    (CallResult::ImageBegun { width, height, format, size }, Vec::new())
                }
                None => (CallResult::ImageGone, Vec::new()),
            },
            Call::ImageChunk { image, offset, len, .. } => {
                let pictures = self.pictures.borrow();
                let piece = pictures
                    .get(&image)
                    .and_then(|(.., bytes)| bytes.get(offset as usize..offset as usize + len as usize));
                match piece {
                    Some(data) => (CallResult::ImageChunk { data: data.to_vec() }, Vec::new()),
                    None => (CallResult::ImageGone, Vec::new()),
                }
            }
            _ => (CallResult::Ok, Vec::new()),
        }
    }
}

/// Shared with the shell, which owns its backend: the test keeps a handle to
/// change what the daemon knows.
#[derive(Clone, Default)]
pub(super) struct Daemon(pub(super) Rc<StandIn>);

impl Daemon {
    pub(super) fn machine(&self) -> molf_proto::Machine {
        self.0.machine()
    }

    /// Answers the `count` oldest calls about pictures held back.
    pub(super) fn let_pictures(&self, count: usize) {
        for _ in 0..count {
            let held = self.0.held_pictures.borrow_mut().pop_front();
            let Some((reply, result)) = held else { return };
            reply(result);
        }
    }
}

impl Backend for Daemon {
    fn replace_next(&self) {
        self.0.replace.set(true);
    }

    fn stop(&self) -> std::io::Result<()> {
        self.0.stops.set(self.0.stops.get() + 1);
        Ok(())
    }

    fn asking(&self, open: bool) {
        self.0.asking.set(open);
    }

    fn connect(&self, events: Events) {
        if self.0.hang.get() {
            *self.0.events.borrow_mut() = Some(events);
            return;
        }
        let replace = self.0.replace.replace(false);
        if self.0.other_build.get() {
            if !replace {
                let refusal =
                    crate::gui::host::driver::Refusal::OtherBuild { daemon: "a1b2c3d".into(), this: "test".into() };
                events.send(DriverEvent::Refused(refusal));
                return;
            }
            self.0.replaced.set(self.0.replaced.get() + 1);
        }
        if replace {
            self.0.other_build.set(false);
        }
        if let Some(said) = self.0.unreachable.borrow().clone() {
            events.send(DriverEvent::Failed(said));
            return;
        }
        if self.0.bare.get() {
            events.send(DriverEvent::Refused(crate::gui::host::driver::Refusal::ServerMissing {
                build: "test".into(),
                platform: "Plan9 mips".into(),
                path: "/home/u/.molf/server/test/molf-server".into(),
            }));
            return;
        }
        events.send(DriverEvent::Connected(None, Box::new(self.machine())));
        *self.0.events.borrow_mut() = Some(events);
    }

    fn install(&self, _: String, events: Events) {
        self.0.installs.set(self.0.installs.get() + 1);
        if self.0.slow_install.get() {
            events.send(DriverEvent::Installing { sent: 50, size: 100 });
            return;
        }
        let failure = crate::gui::host::driver::Failure::Copy("No space left on device".into());
        events.send(DriverEvent::Installed(Err(failure)));
    }

    fn stop_install(&self) {
        self.0.installs_stopped.set(self.0.installs_stopped.get() + 1);
    }

    fn request(&self, call: Call, reply: Box<dyn FnOnce(CallResult) + Send>) {
        let piece = matches!(call, Call::FileChunk { .. });
        let picture = matches!(call, Call::ImageBegin { .. } | Call::ImageChunk { .. });
        let (result, updates) = self.0.answer(call);
        if piece && self.0.slow_files.get() {
            self.0.unanswered.borrow_mut().push(reply);
            return;
        }
        if picture && self.0.slow_pictures.get() {
            self.0.held_pictures.borrow_mut().push_back((reply, result));
            return;
        }
        if let Some(events) = self.0.events.borrow().as_ref() {
            for update in updates {
                events.send(DriverEvent::Update(update));
            }
        }
        reply(result);
    }
}
