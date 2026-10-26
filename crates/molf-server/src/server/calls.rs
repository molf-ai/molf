//! A request and its answer. `call` only says which kind a call is; the
//! calls about one showing are in `screen`, speech in `voice`, worktrees in
//! `worktrees`, integrations in `integrations`, a conversation deleted in
//! `conversations`, and the rest —
//! the list, the daemon, its settings, the phones — are short enough to stay
//! here.

use std::sync::{Arc, atomic::Ordering};

use molf_proto::{Call, CallError, CallResult, RefusedReason, SessionId, Theme};

use super::Connection;
use crate::net::Peer;

fn ok(result: Result<(), CallError>) -> CallResult {
    match result {
        Ok(()) => CallResult::Ok,
        Err(error) => CallResult::Error(error),
    }
}

impl Connection {
    /// `None` means the reply is sent later by whoever finishes the work.
    pub(super) fn call(&mut self, id: u32, call: Call) -> Option<CallResult> {
        let hub = self.hub.clone();
        Some(match call {
            Call::ConnectionStats => {
                let (pending_messages, high_water_messages) = self.outbox.stats();
                CallResult::ConnectionStats { pending_messages, high_water_messages }
            }

            // The list and what is done to a session as a whole.
            Call::ListSessions => CallResult::Sessions { sessions: hub.snapshot() },
            Call::Subscribe => {
                hub.subscribe(self.client, id);
                return None;
            }
            Call::Spawn(spawn) => match hub.spawn(spawn, self.theme.map(|theme| (self.client, theme))) {
                Ok(session) => CallResult::Spawned { session },
                Err(error) => CallResult::Error(error),
            },
            Call::Rename { session, name } => ok(hub.rename(session, name)),
            Call::SetPinned { session, pinned } => ok(hub.set_pinned(session, pinned)),
            Call::Kill { session, incarnation, if_idle } => self.kill(session, incarnation, if_idle),
            Call::MarkSeen { session } => ok(hub.mark_seen(session)),
            Call::StopPort { session, port } => return self.stop_port(id, session, port),
            Call::Enqueue { session, incarnation, text, attachments } => {
                if self.attachments.get(&session).is_some_and(|a| a.observer) {
                    CallResult::Error(molf_proto::CallError::refused(molf_proto::RefusedReason::Observer))
                } else {
                    match hub.enqueue(session, incarnation, text, attachments) {
                        Ok(id) => CallResult::Enqueued { id },
                        Err(error) => CallResult::Error(error),
                    }
                }
            }
            Call::Dequeue { session, id } => {
                if self.attachments.get(&session).is_some_and(|a| a.observer) {
                    CallResult::Error(molf_proto::CallError::refused(molf_proto::RefusedReason::Observer))
                } else {
                    ok(hub.dequeue(session, id))
                }
            }
            Call::Submit { session, incarnation, text, attachments } => {
                return self.submit(id, session, incarnation, text, attachments);
            }
            Call::Upload(piece) => self.upload(piece),

            // The chat (D292, D293).
            Call::ChatAttach { session } => ok(hub.chat_attach(self.client, session)),
            Call::ChatDetach { session } => {
                hub.chat_detach(self.client, session);
                CallResult::Ok
            }
            Call::ChatAnswer { session, ask, allow } => ok(hub.chat_answer(session, &ask, allow)),
            Call::SetTheme(theme) => {
                self.set_theme(theme);
                CallResult::Ok
            }

            // One showing of a session: `screen`.
            Call::Attach { session, cols, rows, interval_ms, observer, overscan } => {
                match self.attach(session, cols, rows, interval_ms, observer, overscan) {
                    Ok(result) => result,
                    Err(error) => CallResult::Error(error),
                }
            }
            Call::Detach { session } => self.detach(session),
            Call::Resize { session, cols, rows, overscan } => ok(self.resize(session, cols, rows, overscan)),
            Call::Scroll { session, to } => ok(self.scroll(session, to)),
            Call::Search { session, incarnation, query, query_revision, direction } => {
                self.search(session, incarnation, &query, query_revision, direction)
            }
            Call::SearchClose { session } => ok(self.search_close(session)),
            Call::ReadSelection { session, incarnation, history_revision, start, end } => {
                self.read_selection(session, incarnation, history_revision, start, end)
            }

            // The daemon itself.
            Call::RegisterGui => ok(hub.register_gui(self.client)),
            Call::OpenWindow { request_id, cwd } => return hub.open_window(self.client, id, request_id, cwd),
            Call::WindowOpened { request_id } => {
                hub.window_opened(&request_id);
                CallResult::Ok
            }

            // The tray (D411, D412).
            Call::FeedTray(feed) => ok(hub.feed_tray(self.client, feed)),
            Call::WatchTrayFeed => ok(hub.watch_tray_feed(self.client)),
            Call::ShowInWindow { what } => ok(hub.show_in_window(self.client, what)),
            Call::Shutdown => {
                tracing::info!("shutting down on request");
                // The answer means "heard"; the end itself is announced to
                // everyone and happens once the ptys are gone (DM4).
                let hub = Arc::clone(&hub);
                std::thread::spawn(move || hub.shutdown());
                CallResult::Ok
            }

            // The settings window (C13).
            Call::SubscribeDaemonSettings => {
                hub.subscribe_settings(self.client, id);
                return None;
            }
            Call::EditDaemonSettings { edits } => ok(hub.settings().edit(edits)),
            Call::Agents { rescan: false } => CallResult::Agents { agents: hub.agents() },
            Call::Agents { rescan: true } => {
                // `--version` of a node CLI takes a while: answered from the
                // thread that asks it.
                let outbox = self.outbox.clone();
                hub.rescan_agents(move |agents| outbox.reply(id, CallResult::Agents { agents }));
                return None;
            }
            Call::NetStatus => CallResult::NetStatus(hub.net_status()),
            // Transcripts on a disk, tens of megabytes some of them: read
            // on a thread of their own, as the agents' rescan is.
            Call::Conversations { folders, limit } => {
                let outbox = self.outbox.clone();
                let home = hub.dirs.home.clone();
                std::thread::spawn(move || {
                    let folders: Vec<std::path::PathBuf> = folders.into_iter().map(|folder| folder.0).collect();
                    // Other programs' files: a shape not foreseen ends the
                    // list, not the daemon (D343).
                    let conversations = home
                        .and_then(|home| {
                            crate::contain::contain("conversations", || {
                                crate::conversations::list(&home, &folders, usize::from(limit))
                            })
                        })
                        .unwrap_or_default();
                    outbox.reply(id, CallResult::Conversations { conversations });
                });
                return None;
            }
            // Deleted for good, and the Undo (D444): `conversations`.
            call @ (Call::DeleteConversation { .. } | Call::RestoreConversation { .. }) => return self.trash(id, call),

            // The phones (MB4).
            Call::OpenPairing => match hub.net().open_pairing(self.client) {
                Ok(result) => result,
                Err(error) => CallResult::Error(error),
            },
            // A paired phone that has forgotten this host pairs again
            // through the window like anyone else: the code is the proof, and
            // the daemon remembering the phone is no reason to strand it
            // (D130). The window itself has nothing to pair.
            Call::Pair { secret, name } => match self.peer {
                Some(Peer::Device(fingerprint)) => ok(hub.net().pair(fingerprint, &secret, name).map(drop)),
                _ => CallResult::Error(CallError::refused(RefusedReason::PairingClosed)),
            },
            Call::ListDevices => CallResult::Devices { devices: hub.devices() },
            Call::RevokeDevice { fingerprint } => ok(hub.net().revoke(&fingerprint)),

            // Speech: `voice`.
            Call::Transcribe { audio } => return self.transcribe(id, audio),
            Call::PrepareTranscribe => return self.prepare_transcribe(id),

            // A session's repository (D300): `git`.
            call @ (Call::GitStatus { .. }
            | Call::GitWatch { .. }
            | Call::GitDiff { .. }
            | Call::GitCommit { .. }
            | Call::GitPush { .. }
            | Call::GitPrDraft { .. }
            | Call::GitPr { .. }
            | Call::GitSuggest { .. }) => return self.git(id, call),

            // The agents' accounts (D295, D370, D372).
            Call::RefreshUsage => {
                hub.refresh_usage();
                CallResult::Ok
            }
            Call::SetAccount { dir, provider } => ok(hub.set_account(provider, dir.as_path())),
            Call::SetProjectAccount { provider, folder, account } => {
                ok(hub.set_project_account(provider, folder.as_path(), account.as_ref().map(|a| a.as_path())))
            }
            Call::AddAccount { provider, name, title, cols, rows } => {
                let theme = self.theme.map(|theme| (self.client, theme));
                match hub.add_account(provider, &name, title, (cols, rows), theme) {
                    Ok(session) => CallResult::Spawned { session },
                    Err(error) => CallResult::Error(error),
                }
            }
            // Claude Code on OpenRouter's key (D459); not a phone's (gate).
            call @ Call::SpawnOpenRouter { .. } => self.spawn_openrouter(call),

            // Worktrees (D315, D317, D332, D351): `worktrees`.
            worktree @ (Call::WorktreeBases { .. }
            | Call::CreateWorktree(_)
            | Call::WorktreeState { .. }
            | Call::RemoveWorktree(_)
            | Call::Worktrees { .. }
            | Call::WorktreeFacts { .. }) => return self.worktree(id, worktree),

            // Integrations (D400): `integrations`.
            call @ (Call::ListIntegrations
            | Call::ConnectIntegration { .. }
            | Call::DisconnectIntegration { .. }
            | Call::PublishPaste { .. }) => return self.integration(id, call),
            Call::ReadFile { session, path } => return self.read_file(id, session, path),
        })
    }

    /// `SpawnOpenRouter`: the terminal, with this connection's colours.
    fn spawn_openrouter(&self, call: Call) -> CallResult {
        let Call::SpawnOpenRouter { cwd, model, small_model, flags, cols, rows, name } = call else {
            return CallResult::Error(CallError::failed("not SpawnOpenRouter"));
        };
        let request = crate::hub::openrouter::Request { cwd, model, small_model, flags, cols, rows, name };
        let theme = self.theme.map(|theme| (self.client, theme));
        match self.hub.spawn_openrouter(request, theme) {
            Ok(session) => CallResult::Spawned { session },
            Err(error) => CallResult::Error(error),
        }
    }

    /// A file a terminal names, for the window's panel (D449), read on a
    /// thread of its own: a folder on a network mount may take its time,
    /// and the connection's thread goes on carrying keystrokes meanwhile.
    fn read_file(&self, id: u32, session: SessionId, path: String) -> Option<CallResult> {
        let entry = match self.hub.find(session) {
            Ok(entry) => entry,
            Err(error) => return Some(CallResult::Error(error)),
        };
        // The folder as of the call, as the terminal showed the path.
        let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
        let home = self.hub.dirs.home.clone();
        let outbox = self.outbox.clone();
        let spawned = std::thread::Builder::new().name("read-file".into()).spawn(move || {
            let result = match crate::files::read(&path, &cwd, home.as_deref()) {
                Ok(text) => CallResult::File(text),
                Err(failure) => {
                    tracing::debug!(session = %session, ?failure, "file not read");
                    CallResult::FileRefused(failure)
                }
            };
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }

    /// A new theme answers wherever this client answered already (T11).
    /// Sessions others typed into last keep theirs.
    fn set_theme(&mut self, theme: Theme) {
        self.theme = Some(theme);
        for entry in self.hub.entries() {
            if entry.theme_of.load(Ordering::Acquire) == self.client {
                self.hub.set_theme(&entry, self.client, theme);
            }
        }
    }

    /// The × on a port's chip (D432), on a thread of its own: a server is
    /// given seconds to leave, and the connection's thread goes on carrying
    /// keystrokes meanwhile. `None`: the thread answers.
    fn stop_port(&self, id: u32, session: SessionId, port: u16) -> Option<CallResult> {
        let hub = Arc::clone(&self.hub);
        let outbox = self.outbox.clone();
        let spawned = std::thread::Builder::new().name("stop-port".into()).spawn(move || {
            // `/proc` and `lsof` read: a shape not foreseen ends the call,
            // not the daemon (D343).
            let result = crate::contain::contain("stop-port", || ok(hub.stop_port(session, port)))
                .unwrap_or_else(|| CallResult::Error(CallError::failed("the daemon failed at stopping the port")));
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }

    pub(super) fn kill(&mut self, session: SessionId, incarnation: u32, if_idle: bool) -> CallResult {
        // Refused before anything is let go: the screen stays attached for
        // the question the window asks next.
        if if_idle && let Err(error) = self.hub.refuse_if_busy(session, incarnation) {
            return CallResult::Error(error);
        }
        if let Some(attachment) = self.attachments.remove(&session) {
            attachment.entry.remove_watcher(self.client);
        }
        ok(self.hub.kill(session, incarnation))
    }
}
