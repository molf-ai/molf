//! What a pty says on its own — output, title, bell, folder, clipboard,
//! a program's status, a prompt, exit — and the look at the foreground
//! processes that stands in for a shell that says nothing (T14).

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
use crate::{cwd::ProcReading, entry::Entry, registry::Removed};

/// A reported folder is believed once it has stayed put this long: a script
/// that `cd`s through five folders must not repaint the list five times (T14).
const CWD_SETTLE: Duration = Duration::from_millis(500);

/// The fastest a session's program notices are taken.
const NOTICE_EVERY: Duration = Duration::from_secs(1);

impl Hub {
    pub(super) fn on_session_event(self: &Arc<Self>, entry: &Arc<Entry>, incarnation: u32, event: Event) {
        let id = entry.id;
        // Every event moves what the holder should keep: how far output was
        // read, the title, the agent's state.
        if !matches!(event, Event::Exited(_)) {
            self.note_later(entry);
        }
        match event {
            // The hot path: every chunk a program prints. No lock but the
            // pump's flag.
            Event::Output => {
                entry.kept_output();
                entry.dirty.store(true, Ordering::Release);
                entry.activity.store(true, Ordering::Release);
                self.request_pump();
                self.touch_history(entry);
                self.arm_proc_poll();
            }
            Event::Title(title) => {
                let names_from_agent = self.config.read().unwrap().agents.names_from_agent;
                let renamed = {
                    let mut meta = entry.meta.lock().unwrap();
                    meta.title = title.clone();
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
            Event::Status(report) => self.agent_status(entry, &report),
            Event::Prompt => self.prompt_began(entry),
            Event::Notification { title, body } => self.notice(entry, &title, &body),
            Event::Pwd(None) => {}
            // The timer's note would come within the second; a worker that
            // crashes inside it left the next daemon to answer the same
            // query again, from the holder's tail (DM18). Before the
            // session is live this finds none, and the note written once
            // it is live covers the answer: both go through the `live`
            // lock, after the chunk was counted.
            Event::Answered => self.note_now(entry),
            // The leading process ended on its own: the session goes, with
            // its output and its tab (DM10).
            Event::Exited(_) => {
                // Before the look at a stop: during one the writer keeps
                // the record anyway, and outside one it goes after the
                // grace (restore.md, step 4).
                self.keeping.exited(entry);
                let mut registry = self.registry.lock().unwrap();
                // A stop's SIGHUP is not a natural exit: every client has
                // heard `ShuttingDown`, and a removal per session on top of it
                // would only make windows close tabs one by one.
                if registry.shutting_down {
                    return;
                }
                entry.meta.lock().unwrap().agent.reset();
                // The holder waits for a word after the program's end.
                if let Some(session) = entry.live() {
                    session.release();
                }
                if registry.remove(id) == Removed::Listed {
                    registry.broadcast(Update::SessionRemoved { session: id });
                }
                drop(registry);
                entry.wake_watchers();
                self.consider_idle_exit();
            }
        }
    }

    /// A program asked for a notification (OSC 9, OSC 777, D300). It stays
    /// on the session until someone looks; a newer one replaces it. Said at
    /// most once a second per session, as ghostty does: a loop that prints
    /// them must not become a stream of notes on every device. What comes
    /// within the second replaces the one held and goes out when the second
    /// is up — "build started" then "build done" ends on "done", not on the
    /// older words.
    fn notice(self: &Arc<Self>, entry: &Arc<Entry>, title: &str, body: &str) {
        let config = self.config();
        // An empty text is in every notice: it filters nothing rather
        // than everything.
        let filtered = config
            .terminal
            .notification_filters
            .iter()
            .filter(|f| !f.is_empty())
            .any(|f| title.contains(f.as_str()) || body.contains(f.as_str()));
        if !config.terminal.notifications || filtered {
            return;
        }
        let Some(notice) = crate::names::notice(title, body) else { return };
        let now = std::time::Instant::now();
        let held = {
            let mut meta = entry.meta.lock().unwrap();
            if meta.notice.as_ref() == Some(&notice) {
                return;
            }
            meta.notice = Some(notice);
            match meta.notice_at.map(|at| now.duration_since(at)).filter(|since| *since < NOTICE_EVERY) {
                // The end of this second is set already, and says the newest.
                Some(_) if meta.notice_held => return,
                Some(since) => {
                    meta.notice_held = true;
                    Some(NOTICE_EVERY - since)
                }
                None => {
                    meta.notice_at = Some(now);
                    None
                }
            }
        };
        let Some(wait) = held else {
            self.changed(entry);
            return;
        };
        let (hub, entry) = (Arc::downgrade(self), Arc::downgrade(entry));
        self.clock.after(wait, move || {
            let (Some(hub), Some(entry)) = (hub.upgrade(), entry.upgrade()) else { return };
            {
                let mut meta = entry.meta.lock().unwrap();
                meta.notice_held = false;
                meta.notice_at = Some(std::time::Instant::now());
            }
            hub.changed(&entry);
        });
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
            entry.kept_changed();
            self.changed(entry);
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
    fn poll_proc(&self) -> bool {
        let config = self.config();
        let configured_shell = config.terminal.shell.as_ref().map(|shell| shell.as_str());
        let mut again = false;
        for entry in self.entries() {
            let active = entry.activity.swap(false, Ordering::AcqRel);
            let waiting = entry.meta.lock().unwrap().cwd.awaits_proc();
            if !(active || waiting) || !entry.has_process() {
                continue;
            }
            // The program that reported died without a word: the shell
            // printing behind it is what brought this look (D301).
            let died =
                entry.meta.lock().unwrap().agent.process().is_some_and(|pid| !molf_platform::process::alive(pid));
            if died && entry.meta.lock().unwrap().agent.gone() {
                self.changed(&entry);
            }
            let Some(foreground) = entry.live().and_then(|s| s.foreground()) else { continue };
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
}
