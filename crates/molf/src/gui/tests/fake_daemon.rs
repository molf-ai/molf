//! The stand-in daemon (TS2): the daemon as the window sees it, in memory.

use super::*;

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
    pub(super) restarted: RefCell<Vec<molf_proto::RestartedSession>>,
    /// Every call, in the order it was made.
    pub(super) calls: RefCell<Vec<Call>>,
    /// Sessions with a program in the foreground, and its command line:
    /// `Kill` with `if_idle` is refused for them (D115).
    pub(super) busy: RefCell<std::collections::HashMap<u64, String>>,
    /// What `OpenPairing` is answered with (MB4); `None` is a plain Ok
    /// that the dialog cannot show.
    pub(super) pairing: RefCell<Option<CallResult>>,
    /// The paired phones `ListDevices` lists; `RevokeDevice` takes one out.
    pub(super) devices: RefCell<Vec<molf_proto::DeviceInfo>>,
    /// `voice.enabled` off in this daemon's json (V8); on by default here,
    /// so that the dictation tests have a key that does something.
    pub(super) voice_off: std::cell::Cell<bool>,
    pub(super) transcription: RefCell<Option<CallResult>>,
    pub(super) hold_transcription: std::cell::Cell<bool>,
    pub(super) transcription_replies: RefCell<Vec<Box<dyn FnOnce()>>>,
    pub(super) refuse_queue: std::cell::Cell<bool>,
    next_queued: std::cell::Cell<u64>,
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
    /// A daemon of another build runs, with this many sessions, until a
    /// connection replaces it (D204, D223).
    pub(super) other_build: RefCell<Option<Option<usize>>>,
    /// The next connection replaces a daemon of another build.
    pub(super) replace: std::cell::Cell<bool>,
    /// How many times one was replaced.
    pub(super) replaced: std::cell::Cell<u32>,
    /// A try says nothing until the test does, through `events`: `ssh`
    /// waiting on a question.
    pub(super) hang: std::cell::Cell<bool>,
    /// Copies of the server asked for (D212); each one fails, the disk
    /// over there full.
    pub(super) installs: std::cell::Cell<u32>,
    /// What the window last said of its questions (`Backend::asking`).
    pub(super) asking: std::cell::Cell<bool>,
    /// The host's Claude Code accounts (D295); `SetAccount` moves `active`.
    pub(super) accounts: RefCell<Option<molf_proto::Accounts>>,
    /// Its Codex accounts (D370), likewise.
    pub(super) codex_accounts: RefCell<Option<molf_proto::Accounts>>,
    /// The agents' past conversations `Conversations` answers with, all of
    /// them whatever folders are asked about (S13).
    pub(super) conversations: RefCell<Vec<molf_proto::Conversation>>,
    /// The conversation each session's agent is in, by session: what
    /// "Stop and delete" deletes (D444).
    pub(super) in_session: RefCell<std::collections::HashMap<u64, String>>,
    /// Conversations `DeleteConversation` moved, by the name it gave them;
    /// `RestoreConversation` lists them again.
    pub(super) trash: RefCell<Vec<(String, molf_proto::Conversation)>>,
    /// Why `DeleteConversation` deletes nothing; `None` deletes.
    pub(super) refuse_delete: RefCell<Option<molf_proto::ConversationFailure>>,
    /// What `WorktreeBases` answers (D315); `None` is a folder in no
    /// repository.
    pub(super) bases: RefCell<Option<molf_proto::WorktreeBases>>,
    /// A refusal `CreateWorktree` answers with instead of making one.
    pub(super) refuse_worktree: RefCell<Option<molf_proto::WorktreeFailure>>,
    /// What `WorktreeState` answers (D317), whatever the path.
    pub(super) worktree_state: RefCell<Option<molf_proto::WorktreeState>>,
    /// What `Worktrees` answers (D332): each listing whose folder is asked.
    pub(super) worktrees: RefCell<Vec<molf_proto::RepoWorktrees>>,
    /// What `WorktreeFacts` answers (D351), those asked for of it; `None`
    /// is a folder in no repository. A worktree `RemoveWorktree` removes
    /// goes from it, and from `worktrees`, unless `worktree_state` says
    /// what to remove.
    pub(super) worktree_facts: RefCell<Option<molf_proto::RepoFacts>>,
    /// Hold removal replies so tests can close or replace a sheet while
    /// the host's answer is still in flight.
    pub(super) hold_removals: std::cell::Cell<bool>,
    pub(super) removal_replies: RefCell<std::collections::VecDeque<Box<dyn FnOnce()>>>,
    /// The forwards asked of this host's `ssh` (D331): here, there, and
    /// whether it was a cancel; a thread's, so behind a lock.
    pub(super) forwards: std::sync::Arc<std::sync::Mutex<Vec<(u16, u16, bool)>>>,
    /// What `ssh -O forward` says when it refuses; `None` makes it.
    pub(super) refuse_forward: RefCell<Option<String>>,
    /// Every `Upload` is refused, as a disk that is full would.
    pub(super) refuse_upload: std::cell::Cell<bool>,
    /// Why `StopPort` stops nothing, whatever the port (D432); `None`
    /// stops a port the session lists.
    pub(super) refuse_stop: RefCell<Option<molf_proto::PortFailure>>,

    /// Hold `Upload` replies: a picture still on its way to a far host
    /// while the person writes on.
    pub(super) hold_uploads: std::cell::Cell<bool>,
    pub(super) upload_replies: RefCell<Vec<Box<dyn FnOnce()>>>,
    /// An upload destination with spaces or shell metacharacters.
    pub(super) upload_path: RefCell<Option<String>>,

    /// paste.dev.su as this host has it (D400): `None` is not connected.
    /// The stand-in speaks no HTTP: any token connects.
    pub(super) pastedev: RefCell<Option<molf_proto::IntegrationInfo>>,
    /// OpenRouter as this host has it (D459), the same way.
    pub(super) openrouter: RefCell<Option<molf_proto::IntegrationInfo>>,

    /// The files `ReadFile` reads (D449), by absolute path; a relative
    /// path is read in the session's folder, as the daemon reads it.
    pub(super) files: RefCell<std::collections::HashMap<PathBuf, String>>,
    /// Hold `ReadFile` replies: the daemon reads each on a thread of its
    /// own, and they come back in any order, after the person moved on.
    pub(super) hold_reads: std::cell::Cell<bool>,
    pub(super) read_replies: RefCell<std::collections::VecDeque<Box<dyn FnOnce()>>>,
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
    /// `ReadFile` (D449): one of `files`, by the path the terminal showed.
    fn read_file(&self, session: molf_proto::SessionId, path: &str) -> CallResult {
        let Some(cwd) = self.sessions.borrow().iter().find(|s| s.id == session).map(|s| s.cwd.clone()) else {
            return CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::NoSuchSession));
        };
        let path = cwd.as_path().join(path);
        match self.files.borrow().get(&path) {
            Some(text) => {
                CallResult::File(molf_proto::FileText { path: molf_proto::WirePath::new(path), text: text.clone() })
            }
            None => {
                CallResult::FileRefused(molf_proto::FileFailure::NotFound { path: molf_proto::WirePath::new(path) })
            }
        }
    }

    /// The integrations as this daemon tells them: both, connected or not.
    pub(super) fn integrations(&self) -> Vec<molf_proto::IntegrationInfo> {
        let none = |id: &str| molf_proto::IntegrationInfo {
            id: id.into(),
            connected: false,
            account: None,
            base_url: None,
            unverified: false,
            problem: None,
        };
        vec![
            self.pastedev.borrow().clone().unwrap_or_else(|| none(molf_proto::PASTEDEV)),
            self.openrouter.borrow().clone().unwrap_or_else(|| none(molf_proto::OPENROUTER)),
        ]
    }

    /// The integration of `id` as this daemon holds it.
    fn integration_of(&self, id: &str) -> &RefCell<Option<molf_proto::IntegrationInfo>> {
        match id {
            molf_proto::OPENROUTER => &self.openrouter,
            _ => &self.pastedev,
        }
    }

    /// What an integration call does here, and the change it tells.
    fn integration(&self, call: Call) -> (CallResult, Vec<Update>) {
        let told = |list: Vec<molf_proto::IntegrationInfo>| {
            let change = molf_proto::StateChange { integrations: Some(list.clone()), ..Default::default() };
            (CallResult::Integrations { list }, vec![Update::StateChanged(change)])
        };
        match call {
            Call::ConnectIntegration { id, base_url, .. } => {
                let usual =
                    if id == molf_proto::OPENROUTER { "https://openrouter.ai/api" } else { "https://paste.dev.su" };
                *self.integration_of(&id).borrow_mut() = Some(molf_proto::IntegrationInfo {
                    id: id.clone(),
                    connected: true,
                    account: Some("tester".into()),
                    base_url: Some(base_url.unwrap_or_else(|| usual.into())),
                    unverified: false,
                    problem: None,
                });
                told(self.integrations())
            }
            Call::DisconnectIntegration { id } => {
                *self.integration_of(&id).borrow_mut() = None;
                told(self.integrations())
            }
            Call::PublishPaste { .. } if self.pastedev.borrow().is_some() => {
                (CallResult::Published { url: "http://127.0.0.1:1/c/abc".into() }, Vec::new())
            }
            Call::PublishPaste { .. } => (
                CallResult::Error(molf_proto::CallError::integration(molf_proto::IntegrationFailure::NotConnected)),
                Vec::new(),
            ),
            _ => (CallResult::Integrations { list: self.integrations() }, Vec::new()),
        }
    }

    pub(super) fn answer(&self, call: Call) -> (CallResult, Vec<Update>) {
        let mut sessions = self.sessions.borrow_mut();
        let changed = |info: &SessionInfo| vec![Update::SessionChanged { session: info.clone() }];
        self.calls.borrow_mut().push(call.clone());
        match call {
            Call::RegisterGui => (self.register.borrow().clone().unwrap_or(CallResult::Ok), Vec::new()),
            Call::Subscribe => {
                let state = molf_proto::DaemonState {
                    sessions: sessions.clone(),
                    restarted: Some(Box::new(self.restarted.borrow().clone())),
                    voice: !self.voice_off.get(),
                    name: self.machine().name,
                    accounts: self.accounts.borrow().clone(),
                    integrations: Some(self.integrations()),
                    codex_accounts: self.codex_accounts.borrow().clone(),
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
                    pinned: false,
                    repo: None,
                    ports: None,
                    port_details: None,
                    queued: Vec::new(),
                    last_reply: None,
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
                if if_idle && let Some(program) = self.busy.borrow().get(&session.0) {
                    let mut error = molf_proto::CallError::refused(molf_proto::RefusedReason::ProgramRunning);
                    error.details.get_or_insert_default().program = Some(program.as_str().into());
                    return (CallResult::Error(error), Vec::new());
                }
                sessions.retain(|s| s.id != session);
                (CallResult::Ok, vec![Update::SessionRemoved { session }])
            }
            Call::SetPinned { session, pinned } => match sessions.iter_mut().find(|s| s.id == session) {
                Some(info) if info.pinned != pinned => {
                    info.pinned = pinned;
                    (CallResult::Ok, changed(info))
                }
                _ => (CallResult::Ok, Vec::new()),
            },
            // What listens there stops (D432); the daemon's look right after
            // takes the port off the row, as this does at once.
            Call::StopPort { session, port } => match sessions.iter_mut().find(|s| s.id == session) {
                _ if self.refuse_stop.borrow().is_some() => {
                    let failure = self.refuse_stop.borrow().clone().expect("checked");
                    (CallResult::Error(molf_proto::CallError::port(failure)), Vec::new())
                }
                Some(info) if info.ports().contains(&port) => {
                    let left: Vec<u16> = info.ports().iter().copied().filter(|p| *p != port).collect();
                    info.ports = (!left.is_empty()).then(|| Box::new(left));
                    (CallResult::Ok, changed(info))
                }
                _ => {
                    (CallResult::Error(molf_proto::CallError::port(molf_proto::PortFailure::NotListening)), Vec::new())
                }
            },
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
            Call::Agents { .. } => (CallResult::Agents { agents: Vec::new() }, Vec::new()),
            // Whisper on a GPU, whatever daemon.json says (D387).
            Call::Transcribe { .. } => (
                self.transcription.borrow().clone().unwrap_or(CallResult::Text { text: "dictated words".into() }),
                Vec::new(),
            ),
            Call::Enqueue { session, incarnation, text, .. } => {
                if self.refuse_queue.get() {
                    return (
                        CallResult::Error(molf_proto::CallError::refused(molf_proto::RefusedReason::QueueFull)),
                        Vec::new(),
                    );
                }
                let Some(info) = sessions.iter_mut().find(|info| info.id == session && info.incarnation == incarnation)
                else {
                    return (CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::Missing)), Vec::new());
                };
                let id = self.next_queued.get() + 1;
                self.next_queued.set(id);
                info.queued.push(molf_proto::QueuedMessage { id, preview: text, delivery_failed: false });
                (CallResult::Enqueued { id }, changed(info))
            }
            Call::Dequeue { session, id } => {
                let Some(info) = sessions.iter_mut().find(|info| info.id == session) else {
                    return (CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::Missing)), Vec::new());
                };
                info.queued.retain(|message| message.id != id);
                (CallResult::Ok, changed(info))
            }
            Call::PrepareTranscribe => {
                let model =
                    self.daemon_settings().values["voice"]["whisper"]["model"].as_str().unwrap_or("").to_string();
                let ready = CallResult::TranscribeReady {
                    model,
                    device: Some("cuda".into()),
                    compute_type: Some("float16".into()),
                };
                (ready, Vec::new())
            }
            Call::SetProjectAccount { provider, folder, account } => {
                let mut accounts = match provider {
                    molf_proto::Provider::Claude => self.accounts.borrow_mut(),
                    molf_proto::Provider::Codex => self.codex_accounts.borrow_mut(),
                };
                let Some(accounts) = accounts.as_mut() else {
                    return (CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::Missing)), Vec::new());
                };
                accounts.folders.projects.retain(|p| p.folder != folder);
                if let Some(account) = account {
                    accounts.folders.projects.push(molf_proto::ProjectAccount { folder, account });
                }
                (
                    CallResult::Ok,
                    vec![Update::StateChanged(molf_proto::StateChange::of_accounts(provider, accounts.clone()))],
                )
            }
            Call::SetAccount { dir, provider } => {
                let mut accounts = match provider {
                    molf_proto::Provider::Claude => self.accounts.borrow_mut(),
                    molf_proto::Provider::Codex => self.codex_accounts.borrow_mut(),
                };
                let Some(accounts) = accounts.as_mut().filter(|a| a.list.iter().any(|account| account.dir == dir))
                else {
                    return (CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::Missing)), Vec::new());
                };
                accounts.active = dir;
                let change = molf_proto::StateChange::of_accounts(provider, accounts.clone());
                (CallResult::Ok, vec![Update::StateChanged(change)])
            }
            // Claude Code on OpenRouter (D459): a terminal in its folder, as
            // `Spawn` answers; the line and the key are the daemon's. Refused
            // as the daemon refuses it on a host without the key.
            Call::SpawnOpenRouter { .. } if self.openrouter.borrow().is_none() => (
                CallResult::Error(molf_proto::CallError::integration(molf_proto::IntegrationFailure::NotConnected)),
                Vec::new(),
            ),
            Call::SpawnOpenRouter { cwd, .. } => {
                let mut next = self.next.borrow_mut();
                *next += 1;
                let info = SessionInfo {
                    id: molf_proto::SessionId(*next),
                    incarnation: 1,
                    name: format!("session {next}"),
                    user_name: None,
                    cwd,
                    title: String::new(),
                    cols: 80,
                    rows: 24,
                    lifecycle: molf_proto::Lifecycle::Running,
                    agent: None,
                    pinned: false,
                    repo: None,
                    ports: None,
                    port_details: None,
                    queued: Vec::new(),
                    last_reply: None,
                };
                sessions.push(info.clone());
                (CallResult::Spawned { session: info.clone() }, vec![Update::SessionAdded { session: info }])
            }
            // A new account's terminal (D372): a shell in home, as `Spawn`
            // answers; the login itself is the daemon's.
            Call::AddAccount { .. } => {
                let mut next = self.next.borrow_mut();
                *next += 1;
                let info = SessionInfo {
                    id: molf_proto::SessionId(*next),
                    incarnation: 1,
                    name: format!("session {next}"),
                    user_name: None,
                    cwd: molf_proto::WirePath::from("/home/u"),
                    title: String::new(),
                    cols: 80,
                    rows: 24,
                    lifecycle: molf_proto::Lifecycle::Running,
                    agent: None,
                    pinned: false,
                    repo: None,
                    ports: None,
                    port_details: None,
                    queued: Vec::new(),
                    last_reply: None,
                };
                sessions.push(info.clone());
                (CallResult::Spawned { session: info.clone() }, vec![Update::SessionAdded { session: info }])
            }
            Call::Conversations { .. } => {
                (CallResult::Conversations { conversations: self.conversations.borrow().clone() }, Vec::new())
            }
            Call::DeleteConversation { conversation } => self.delete_conversation(conversation, &mut sessions),
            Call::RestoreConversation { trashed } => (self.restore_conversation(&trashed), Vec::new()),
            call @ (Call::WorktreeBases { .. }
            | Call::CreateWorktree(_)
            | Call::WorktreeState { .. }
            | Call::RemoveWorktree(_)
            | Call::Worktrees { .. }
            | Call::WorktreeFacts { .. }) => self.worktree(call, &mut sessions),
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
            Call::Upload(piece) => (self.upload(&piece), Vec::new()),
            _ => (CallResult::Ok, Vec::new()),
        }
    }

    /// A conversation into the trash (D444): one listed, by its id; or the
    /// one a session's agent is in, the session stopped first as `Kill`
    /// stops it.
    fn delete_conversation(
        &self,
        which: molf_proto::WhichConversation,
        sessions: &mut Vec<SessionInfo>,
    ) -> (CallResult, Vec<Update>) {
        use molf_proto::{ConversationFailure, DeletedConversation, WhichConversation};
        let (id, updates) = match which {
            WhichConversation::Listed { id, .. } => (Some(id), Vec::new()),
            WhichConversation::Session { session, .. } => {
                sessions.retain(|s| s.id != session);
                (self.in_session.borrow_mut().remove(&session.0), vec![Update::SessionRemoved { session }])
            }
        };
        if let Some(why) = self.refuse_delete.borrow().clone() {
            return (CallResult::ConversationRefused(why), updates);
        }
        let Some(id) = id else {
            return (CallResult::ConversationRefused(ConversationFailure::NoConversation), updates);
        };
        let mut conversations = self.conversations.borrow_mut();
        let Some(at) = conversations.iter().position(|c| c.id == id) else {
            return (CallResult::ConversationRefused(ConversationFailure::NotFound), updates);
        };
        let trashed = format!("1-{id}");
        self.trash.borrow_mut().push((trashed.clone(), conversations.remove(at)));
        (CallResult::ConversationDeleted(DeletedConversation { id, trashed }), updates)
    }

    /// The Undo: listed again.
    fn restore_conversation(&self, trashed: &str) -> CallResult {
        let mut trash = self.trash.borrow_mut();
        let Some(at) = trash.iter().position(|(name, _)| name == trashed) else {
            return CallResult::ConversationRefused(molf_proto::ConversationFailure::NotFound);
        };
        self.conversations.borrow_mut().push(trash.remove(at).1);
        CallResult::Ok
    }

    /// A picture for the agent (D364): each piece taken, the last answered
    /// with where the file is — or every one refused, as a full disk would.
    fn upload(&self, piece: &molf_proto::Upload) -> CallResult {
        if self.refuse_upload.get() {
            return CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::TooLarge));
        }
        if piece.offset + (piece.bytes.len() as u64) < piece.size {
            return CallResult::Ok;
        }
        // Named by the daemon, keeping only the kind the name says.
        let kind = std::path::Path::new(&piece.name).extension().and_then(|kind| kind.to_str()).unwrap_or("bin");
        let path = self
            .upload_path
            .borrow()
            .clone()
            .unwrap_or_else(|| format!("/r/uploads/{}/{}.{kind}", piece.session.0, piece.upload));
        CallResult::Uploaded { path: molf_proto::WirePath::from(path.as_str()) }
    }

    /// Worktrees (D315, D317): made by name, removed with the sessions in
    /// them.
    fn worktree(&self, call: Call, sessions: &mut Vec<SessionInfo>) -> (CallResult, Vec<Update>) {
        match call {
            Call::WorktreeBases { folder } => match self.bases.borrow().clone() {
                Some(bases) => (CallResult::WorktreeBases(bases), Vec::new()),
                None => {
                    let failure = molf_proto::WorktreeFailure::NotARepository { path: folder };
                    (CallResult::WorktreeRefused(failure), Vec::new())
                }
            },
            Call::CreateWorktree(new) => {
                if let Some(refused) = self.refuse_worktree.borrow().clone() {
                    return (CallResult::WorktreeRefused(refused), Vec::new());
                }
                let path = new.path.clone().unwrap_or_else(|| {
                    molf_proto::WirePath::new(molf_proto::worktree::folder_for(new.repo.as_path(), &new.branch))
                });
                let made = molf_proto::MadeWorktree {
                    setup: new.setup.then(|| molf_proto::WirePath::from("/g/app/.git/worktrees/x/flof-setup.sh")),
                    copied: if new.copy_env { vec![".env".into()] } else { Vec::new() },
                    path,
                    branch: new.branch,
                    repo: new.repo,
                    new_branch: true,
                };
                (CallResult::WorktreeCreated(made), Vec::new())
            }
            Call::WorktreeState { .. } => match self.worktree_state.borrow().clone() {
                Some(state) => (CallResult::WorktreeState(state), Vec::new()),
                None => (CallResult::Error(molf_proto::CallError::new(molf_proto::ErrorCode::Missing)), Vec::new()),
            },
            Call::Worktrees { folders } => {
                let repos =
                    self.worktrees.borrow().iter().filter(|repo| folders.contains(&repo.folder)).cloned().collect();
                (CallResult::Worktrees { repos }, Vec::new())
            }
            Call::WorktreeFacts { folder, paths } => match self.worktree_facts.borrow().clone() {
                Some(mut facts) => {
                    facts.worktrees.retain(|w| paths.is_empty() || paths.contains(&w.path));
                    (CallResult::WorktreeFacts(facts), Vec::new())
                }
                None => {
                    let failure = molf_proto::WorktreeFailure::NotARepository { path: folder };
                    (CallResult::WorktreeRefused(failure), Vec::new())
                }
            },
            Call::RemoveWorktree(remove) if self.worktree_state.borrow().is_none() => {
                let mut facts = self.worktree_facts.borrow_mut();
                let Some(repo) = facts.as_mut() else { return (CallResult::Ok, Vec::new()) };
                let Some(at) = repo.worktrees.iter().position(|w| w.path == remove.path) else {
                    let failure = molf_proto::WorktreeFailure::NotARepository { path: remove.path };
                    return (CallResult::WorktreeRefused(failure), Vec::new());
                };
                let gone = repo.worktrees.remove(at);
                if gone.changes.unwrap_or(0) > 0 && !remove.discard {
                    let changes = gone.changes.unwrap_or(0);
                    repo.worktrees.insert(at, gone);
                    return (CallResult::WorktreeRefused(molf_proto::WorktreeFailure::Dirty { changes }), Vec::new());
                }
                for listed in self.worktrees.borrow_mut().iter_mut() {
                    listed.worktrees.retain(|w| w.path != remove.path);
                }
                let removed = molf_proto::RemovedWorktree {
                    path: remove.path,
                    repo: repo.repo.clone(),
                    head: format!("head-of-{}", gone.branch.clone().unwrap_or_default()),
                    branch: gone.branch,
                    branch_deleted: gone.merged,
                    stopped: Vec::new(),
                };
                (CallResult::WorktreeRemoved(removed), Vec::new())
            }
            Call::RemoveWorktree(remove) => {
                let state = self.worktree_state.borrow().clone().expect("a worktree to remove");
                let stopped: Vec<molf_proto::SessionId> = sessions
                    .iter()
                    .filter(|s| s.cwd.as_path().starts_with(remove.path.as_path()))
                    .map(|s| s.id)
                    .collect();
                sessions.retain(|s| !stopped.contains(&s.id));
                let updates = stopped.iter().map(|id| Update::SessionRemoved { session: *id }).collect();
                let removed = molf_proto::RemovedWorktree {
                    path: remove.path,
                    repo: state.repo,
                    branch: state.branch,
                    head: state.head,
                    branch_deleted: state.merged,
                    stopped,
                };
                (CallResult::WorktreeRemoved(removed), updates)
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
}

impl Backend for Daemon {
    fn replace_next(&self) {
        self.0.replace.set(true);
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
        if let Some(sessions) = *self.0.other_build.borrow() {
            if !replace {
                let refusal = crate::gui::host::driver::Refusal::OtherBuild {
                    daemon: "a1b2c3d".into(),
                    this: "test".into(),
                    sessions,
                };
                events.send(DriverEvent::Refused(refusal));
                return;
            }
            self.0.replaced.set(self.0.replaced.get() + 1);
        }
        if replace {
            *self.0.other_build.borrow_mut() = None;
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
        let failure = crate::gui::host::driver::Failure::Copy("No space left on device".into());
        events.send(DriverEvent::Installed(Err(failure)));
    }

    fn forward(&self, local: u16, remote: u16, cancel: bool) -> Option<crate::gui::host::driver::PortJob> {
        let (asked, refused) = (self.0.forwards.clone(), self.0.refuse_forward.borrow().clone());
        Some(Box::new(move || {
            asked.lock().unwrap().push((local, remote, cancel));
            match refused {
                Some(said) if !cancel => Err(crate::gui::host::driver::Failure::Said(said)),
                _ => Ok(()),
            }
        }))
    }

    fn request(&self, call: Call, reply: Box<dyn FnOnce(CallResult) + Send>) {
        let held = self.0.hold_removals.get() && matches!(call, Call::RemoveWorktree(_));
        let transcribing = self.0.hold_transcription.get() && matches!(call, Call::Transcribe { .. });
        let uploading = self.0.hold_uploads.get() && matches!(call, Call::Upload(_));
        let reading = self.0.hold_reads.get() && matches!(call, Call::ReadFile { .. });
        let (result, updates) = match call {
            call @ (Call::ListIntegrations
            | Call::ConnectIntegration { .. }
            | Call::DisconnectIntegration { .. }
            | Call::PublishPaste { .. }) => {
                self.0.calls.borrow_mut().push(call.clone());
                self.0.integration(call)
            }
            Call::ReadFile { session, path } => {
                self.0.calls.borrow_mut().push(Call::ReadFile { session, path: path.clone() });
                (self.0.read_file(session, &path), Vec::new())
            }
            call => self.0.answer(call),
        };
        if let Some(events) = self.0.events.borrow().as_ref() {
            for update in updates {
                events.send(DriverEvent::Update(update));
            }
        }
        if transcribing {
            self.0.transcription_replies.borrow_mut().push(Box::new(move || reply(result)));
        } else if uploading {
            self.0.upload_replies.borrow_mut().push(Box::new(move || reply(result)));
        } else if held {
            self.0.removal_replies.borrow_mut().push_back(Box::new(move || reply(result)));
        } else if reading {
            self.0.read_replies.borrow_mut().push_back(Box::new(move || reply(result)));
        } else {
            reply(result);
        }
    }
}
