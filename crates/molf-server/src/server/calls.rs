//! A request and its answer. `call` only says which kind a call is; the
//! calls about one showing are in `screen`, speech in `voice`, files sent
//! into sessions in `files`, the pixels of pictures in `pictures`, and the
//! rest — the list, the daemon, its
//! settings, the phones — are short enough to stay here.

use molf_proto::{Call, CallError, CallResult, RefusedReason, SessionId, Theme};

use super::{Connection, screen::sane_size};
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
                let queued = self.outbox.stats();
                CallResult::ConnectionStats {
                    pending_messages: queued.pending,
                    high_water_messages: queued.high_water,
                }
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
            Call::Kill { session, incarnation, if_idle } => self.kill(session, incarnation, if_idle),
            Call::MarkSeen { session } => ok(hub.mark_seen(session)),
            Call::Active => {
                hub.active(self.client);
                CallResult::Ok
            }
            Call::SetTheme(theme) => {
                self.set_theme(theme);
                CallResult::Ok
            }

            // One showing of a session: `screen`.
            Call::Attach { session, cols, rows, interval_ms, observer, overscan, cell } => {
                match self.attach(session, sane_size(cols, rows, cell), interval_ms, observer, overscan) {
                    Ok(result) => result,
                    Err(error) => CallResult::Error(error),
                }
            }
            Call::Detach { session } => self.detach(session),
            Call::Resize { session, cols, rows, overscan, cell } => {
                ok(self.resize(session, sane_size(cols, rows, cell), overscan))
            }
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
            Call::OpenWindow { request_id, cwd, stop_all } => {
                return hub.open_window(self.client, id, request_id, cwd, stop_all);
            }
            Call::WindowOpened { request_id } => {
                hub.window_opened(&request_id);
                CallResult::Ok
            }
            // A question, never the stop: that is asked of the master,
            // and a yes is then the person's, with the program
            // named.
            Call::RunningPrograms => match hub.programs_running() {
                Some((count, program)) => CallResult::RunningPrograms { count, program: Some(program) },
                None => CallResult::RunningPrograms { count: 0, program: None },
            },
            Call::Desktop => CallResult::Desktop { desktop: hub.launcher().desktop() },

            // The settings window.
            Call::SubscribeDaemonSettings => {
                hub.subscribe_settings(self.client, id);
                return None;
            }
            Call::EditDaemonSettings { edits } => ok(hub.settings().edit(edits)),
            Call::NetStatus => CallResult::NetStatus(hub.net_status()),

            // The phones.
            Call::OpenPairing => match hub.net().open_pairing(self.client) {
                Ok(result) => result,
                Err(error) => CallResult::Error(error),
            },
            // A paired phone that has forgotten this host pairs again
            // through the window like anyone else: the code is the proof, and
            // the daemon remembering the phone is no reason to strand it.
            // The window itself has nothing to pair.
            Call::Pair { secret, name } => match self.peer {
                Some(Peer::Device(fingerprint)) => ok(hub.net().pair(fingerprint, &secret, name).map(drop)),
                _ => CallResult::Error(CallError::refused(RefusedReason::PairingClosed)),
            },
            Call::ListDevices => CallResult::Devices { devices: hub.devices() },
            Call::RevokeDevice { fingerprint } => ok(hub.net().revoke(&fingerprint)),

            // Speech: `voice`.
            Call::AudioBegin { size } => self.audio_begin(size),
            Call::Transcribe { audio } => return self.transcribe(id, audio),

            // Files sent into sessions: `files`.
            Call::FileBegin { name, size } => self.file_begin(&name, size),
            Call::FileChunk { file, offset, data } => ok(self.file_chunk(file, offset, &data)),
            Call::FileEnd { file } => ok(self.file_end(file)),
            Call::FileCancel { file } => {
                self.uploads.remove(&file);
                CallResult::Ok
            }

            // The pixels of a screen's pictures: `pictures`.
            Call::ImageBegin { session, image } => return self.image_begin(id, session, image),
            Call::ImageCancel { session, image } => ok(self.image_cancel(session, image)),
            Call::ImageChunk { session, image, offset, len } => {
                return self.image_chunk(id, session, image, (offset, len));
            }
        })
    }

    /// A new theme answers wherever this client answered already.
    /// Sessions others typed into last keep theirs.
    fn set_theme(&mut self, theme: Theme) {
        self.theme = Some(theme);
        for entry in self.hub.entries() {
            if entry.theme_owner() == self.client {
                self.hub.set_theme(&entry, self.client, theme);
            }
        }
    }

    fn kill(&mut self, session: SessionId, incarnation: u32, if_idle: bool) -> CallResult {
        // Refused before anything is let go: the session lives on, and so
        // does what this client watches of it.
        if if_idle && let Err(error) = self.hub.refuse_if_busy(session, incarnation) {
            return CallResult::Error(error);
        }
        if let Some(attachment) = self.attachments.remove(&session) {
            attachment.entry.remove_watcher(self.client);
        }
        ok(self.hub.kill(session, incarnation))
    }
}
