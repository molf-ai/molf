//! What a pty says on its own — output, title, bell, folder, clipboard,
//! exit — and the look at the foreground processes that stands in for a
//! shell that says nothing (T14).

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use molf_proto::{SessionMeta, Update};
use molf_session::{Clipboard, Event};

use super::{
    Hub,
    agents::name_from_agent,
    sessions::{canonical, is_shell},
};
use crate::{agent::Rest, cwd::ProcReading, entry::Entry, registry::Removed};

/// A reported folder is believed once it has stayed put this long: a script
/// that `cd`s through five folders must not repaint the list five times (T14).
const CWD_SETTLE: Duration = Duration::from_millis(500);

impl Hub {
    pub(super) fn on_session_event(self: &Arc<Self>, entry: &Arc<Entry>, incarnation: u32, event: Event) {
        let id = entry.id;
        match event {
            // The hot path: every chunk a program prints. No lock but the
            // pump's flag.
            Event::Output => {
                entry.mark_active();
                entry.dirty.store(true, Ordering::Release);
                entry.activity.store(true, Ordering::Release);
                self.request_pump();
                self.touch_history(entry);
                self.arm_proc_poll();
                self.arm_ports();
            }
            Event::Title(title) => {
                let names_from_agent = self.config.read().unwrap().agents.names_from_agent;
                let renamed = {
                    let mut meta = entry.meta.lock().unwrap();
                    meta.title = title.clone();
                    // What its glyph says of the turn (D457), whether or
                    // not the name changed.
                    let busy = meta.agent.running().and_then(|agent| agent.busy_from_title(&title));
                    meta.agent.title_busy(busy);
                    name_from_agent(&mut meta, names_from_agent)
                };
                // The title itself is never a name (S4): it goes out as Meta,
                // and the list is not repainted for it. Only the name the
                // current agent put into it is (D106).
                self.registry.lock().unwrap().broadcast(Update::Meta(SessionMeta {
                    session: id,
                    incarnation,
                    title: Some(title),
                    ..Default::default()
                }));
                if renamed {
                    self.changed(entry);
                }
            }
            Event::Bell => {
                self.registry.lock().unwrap().broadcast(Update::Meta(SessionMeta {
                    session: id,
                    incarnation,
                    bell: true,
                    ..Default::default()
                }));
            }
            Event::Pwd(Some(path)) => self.cwd_reported(entry, path),
            // To the machine of whoever typed here last, when that was a
            // window from another one: a copy belongs where the person is,
            // not in the buffer of a machine they are not at (herdr does the
            // same, research/remote-ssh §4). Otherwise to this machine's
            // window. No window, no clipboard: a copy made while none runs is
            // lost, as it would be in a terminal that is closed.
            Event::Clipboard { clipboard, text } => {
                let registry = self.registry.lock().unwrap();
                let typist = entry.last_typist.load(Ordering::Acquire);
                let to = if registry.is_window_afar(typist) { Some(typist) } else { registry.gui() };
                if let Some(to) = to {
                    let primary = clipboard == Clipboard::Primary;
                    registry.send_to(to, Update::Clipboard { session: id, primary, text });
                }
            }
            Event::Pwd(None) | Event::Notification { .. } => {}
            // The leading process ended on its own: the session goes, with
            // its output and its tab (DM10).
            Event::Exited(_) => {
                let mut registry = self.registry.lock().unwrap();
                // Shutdown's SIGHUP is not a natural exit: every client has
                // heard `ShuttingDown`, and a removal per session on top of it
                // would only make windows close tabs one by one.
                if registry.shutting_down {
                    return;
                }
                self.note_closed(entry);
                entry.meta.lock().unwrap().agent.exited();
                if !entry.meta.lock().unwrap().queue.items.is_empty() {
                    entry.meta.lock().unwrap().lifecycle = molf_proto::Lifecycle::Ended;
                    drop(registry);
                    self.changed(entry);
                    self.keep();
                    entry.wake_watchers();
                    return;
                }
                if registry.remove(id) == Removed::Listed {
                    registry.broadcast(Update::SessionRemoved { session: id });
                }
                drop(registry);
                entry.wake_watchers();
                self.uploads.forget(id);
                // Ended by its own program — `exit` typed — is closed: it
                // does not come back (D296).
                self.keep();
                self.consider_idle_exit();
            }
        }
    }

    /// The shell said where it is (OSC 7). Believed after it has stayed put.
    fn cwd_reported(self: &Arc<Self>, entry: &Arc<Entry>, path: PathBuf) {
        let generation = entry.meta.lock().unwrap().cwd.reported(path);
        let (hub, entry) = (Arc::downgrade(self), Arc::downgrade(entry));
        self.clock.after(CWD_SETTLE, move || {
            let (Some(hub), Some(entry)) = (hub.upgrade(), entry.upgrade()) else { return };
            let settled = entry.meta.lock().unwrap().cwd.settled(generation);
            if let Some(path) = settled {
                hub.apply_cwd(&entry, path);
            }
        });
    }

    fn apply_cwd(&self, entry: &Entry, reported: PathBuf) {
        // Canonical once, on the way in (A11). A folder that cannot be
        // resolved is not a folder we were told about: the last good one stays.
        let Some(cwd) = canonical(&reported) else { return };
        // The folder is the name unless a prompt or a person gave another
        // (S4), so the list hears of every settled move.
        if entry.meta.lock().unwrap().cwd.set(cwd) {
            self.changed(entry);
            // A restart brings it back where it is now (D296).
            self.keep();
        }
    }

    /// Schedules one look at the foreground processes.
    ///
    /// Driven by output, not by a timer of its own: a program that starts or
    /// a shell that changes folder prints something, and a daemon whose
    /// sessions are silent has nothing to look for and does not wake (A8).
    pub(super) fn arm_proc_poll(self: &Arc<Self>) {
        if self.proc_poll_armed.swap(true, Ordering::AcqRel) {
            return;
        }
        let hub = Arc::downgrade(self);
        self.clock.after(self.timing.proc_poll, move || {
            let Some(hub) = hub.upgrade() else { return };
            hub.proc_poll_armed.store(false, Ordering::Release);
            if hub.poll_proc() {
                hub.arm_proc_poll();
            }
        });
    }

    /// Returns whether another look is already known to be needed: a folder
    /// read once waits for its second, equal reading (T14).
    fn poll_proc(self: &Arc<Self>) -> bool {
        let config = self.config();
        let configured_shell = config.terminal.shell.as_ref().map(|shell| shell.as_str());
        let mut again = false;
        for entry in self.entries() {
            let active = entry.activity.swap(false, Ordering::AcqRel);
            let (waiting, resting) = {
                let meta = entry.meta.lock().unwrap();
                (meta.cwd.awaits_proc(), meta.agent.may_rest())
            };
            if !(active || waiting || resting) || !entry.has_process() {
                continue;
            }
            if entry.meta.lock().unwrap().agent.reap(molf_platform::process::gone) {
                self.changed(&entry);
                self.chat_follow_agent(&entry, None);
            }
            if resting {
                again |= self.look_at_rest(&entry);
            }
            if active && self.refresh_background(&entry) {
                self.changed(&entry);
            }
            let Some(foreground) = entry.live().and_then(|s| s.foreground()) else { continue };
            // An adapter's CLI name is also its process name: the shim `exec`s it.
            if entry.meta.lock().unwrap().agent.presence(molf_agents::Agent::from_name(&foreground.comm)) {
                self.changed(&entry);
            }
            let is_shell = is_shell(&foreground.comm, configured_shell);
            let reading = {
                let mut meta = entry.meta.lock().unwrap();
                // A shell that has reported its folder itself is not
                // second-guessed.
                if meta.cwd.believes_shell() {
                    continue;
                }
                meta.cwd.proc_read(foreground.cwd.filter(|_| is_shell))
            };
            match reading {
                ProcReading::Accepted(cwd) => self.apply_cwd(&entry, cwd),
                ProcReading::Again => again = true,
                ProcReading::Nothing => {}
            }
        }
        again
    }

    /// A turn stopped with Esc ends without a hook (D457): Claude Code's
    /// empty input line on the screen through two looks, under a title
    /// glyph at rest or after the Esc on record, ends "working" instead.
    /// Returns whether to look again.
    fn look_at_rest(self: &Arc<Self>, entry: &Arc<Entry>) -> bool {
        let rest = {
            // Lock order as in `refresh_background`: meta, then the screen.
            let mut meta = entry.meta.lock().unwrap();
            let Some(session) = entry.live() else { return false };
            let rest =
                meta.agent.rest(|| crate::accounts::startup::prompt(&session), crate::accounts::startup::stopped);
            if rest == Rest::Ended {
                forget_stopped_turn(&mut meta);
            }
            rest
        };
        match rest {
            Rest::No => false,
            Rest::Again => true,
            Rest::Ended => {
                tracing::info!(session = %entry.id, "turn over without a hook: Claude Code is at its prompt");
                self.refresh_background(entry);
                self.changed(entry);
                // What a hook's end of "working" sets going (`agent_event`):
                // a move that waited for it, the chat, the queue.
                self.revisit_move(entry, false);
                self.chat_follow_agent(entry, None);
                self.drain_queue(entry);
                false
            }
        }
    }
}

/// A turn that ended without its `Stop` was stopped by the person, not by a
/// limit: an automatic move that waited for it must not continue it (D453,
/// D457). A limit's cut is still found on record (`startup::interrupted`).
pub(super) fn forget_stopped_turn(meta: &mut crate::entry::Meta) {
    if meta.move_working_run.is_some() && meta.move_working_run.as_deref() == meta.agent.run() {
        meta.move_working_run = None;
    }
}
