//! The sessions as the daemons last said them (S2–S11): the table, one
//! terminal view per session, what the list does to them, and the
//! attention of an agent — "seen", and the desktop's notification.

use std::path::PathBuf;

use futures::StreamExt as _;
use gpui_kit::{AppContext as _, Context, Entity};
use molf_layout::Place;
use molf_proto::{Call, CallResult, SessionInfo, Spawn, WirePath};
use molf_settings::gui::Sound;

use molf_core::{
    attention::Ask,
    sessions,
    window::{Close, CloseRefused},
};
use molf_proto::Update;

use crate::{
    gui::{
        notify::{self, Desktop},
        shell::Shell,
        table::{Change, HostId, Key, key, wire},
        terminal::{TerminalEvent, TerminalView},
    },
    t,
};

impl Shell {
    /// Every session as the list shows them: the pinned first, in the
    /// person's order (D115, D210).
    pub fn sessions(&self) -> Vec<(Key, &SessionInfo)> {
        self.table.all()
    }

    /// One host's sessions, in its daemon's order.
    pub fn sessions_of(&self, host: HostId) -> &[SessionInfo] {
        self.table.of(host)
    }

    pub fn session(&self, key: Key) -> Option<&SessionInfo> {
        self.table.get(key)
    }

    /// Every session, the most recently looked at first (S6).
    pub fn sessions_by_recency(&self) -> Vec<(Key, &SessionInfo)> {
        self.table.by_recency()
    }

    /// A bell rang in this session since its tab was last looked at (T10).
    pub fn bell(&self, session: Key) -> bool {
        self.table.bell(session)
    }

    pub fn view(&self, session: Key) -> Option<&Entity<TerminalView>> {
        self.views.get(&session).map(|(view, _)| view)
    }

    /// The list's pinned rows are its first this many (D115).
    pub fn pinned_count(&self) -> usize {
        self.table.pinned_count()
    }

    /// What Stop does to this session: asks first when an agent ends with
    /// it (S2); `None` when it is gone.
    pub fn stop_of(&self, session: Key) -> Option<sessions::Stop> {
        self.table.sessions().stop(&session)
    }

    /// The hosts a new session can open on, this one first (S5).
    pub fn spawn_targets(&self) -> Vec<HostId> {
        self.table.sessions().spawn_targets(self.hosts())
    }

    /// A new session on `host` in `cwd`, shown at `place` once its
    /// daemon has it.
    pub fn spawn_at(&mut self, host: HostId, cwd: PathBuf, place: Place, cx: &mut Context<Self>) {
        self.spawn(host, cwd, (None, Vec::new()), place, cx);
    }

    pub(in crate::gui) fn spawn(
        &mut self,
        host: HostId,
        cwd: PathBuf,
        (program, args): (Option<String>, Vec<String>),
        place: Place,
        cx: &mut Context<Self>,
    ) {
        if !self.connected_to(host) {
            return;
        }
        let look = self.look(cx);
        let request = Spawn {
            cwd: WirePath::new(cwd),
            program,
            args,
            cols: 80,
            rows: 24,
            name: None,
            colors: Some((look.colors.foreground, look.colors.background)),
            palette: Some(look.colors.palette),
        };
        // Answered in its place among the updates: a session that ends at
        // once is removed after it was shown, never shown after it was
        // removed.
        self.request(host, Call::Spawn(request), move |shell, result, cx| match result {
            CallResult::Spawned { session } => shell.show_spawned(host, session, place, cx),
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {}
        });
    }

    fn show_spawned(&mut self, host: HostId, info: SessionInfo, place: Place, cx: &mut Context<Self>) {
        let id = key(host, info.id);
        // Taken in only if the list still holds it. The answer comes after
        // every update the daemon sent before it, so a session missing from
        // the list here has already ended: its removal came first, or a
        // program that exited at once was never listed at all. Taking the
        // answer in would bring back a row nothing removes.
        if !self.table.contains(id) {
            return;
        }
        self.take_list_update(host, Update::SessionChanged { session: info }, cx);
        // The place was chosen when the terminal was asked for; the group may
        // be gone by the time it arrives, and then it goes where the person
        // is now.
        let place = self.layout.model().still_valid(place);
        self.show_at(id, place, cx);
    }

    pub(in crate::gui) fn ensure_view(&mut self, session: Key, cx: &mut Context<Self>) {
        if self.views.contains_key(&session) {
            return;
        }
        let Some(info) = self.session(session).cloned() else { return };
        let look = self.look(cx);
        let client = self.link(session.host).driver.client().clone();
        let view = cx.new(|cx| TerminalView::new(session.host, client, info, look, cx));
        // Kept with the view, so it goes when the view goes.
        let subscription =
            cx.subscribe(&view, move |shell, _, event: &TerminalEvent, cx| shell.on_terminal_event(session, event, cx));
        self.views.insert(session, (view, subscription));
    }

    fn on_terminal_event(&mut self, session: Key, event: &TerminalEvent, cx: &mut Context<Self>) {
        match event {
            // Typing into it is looking at it (S10).
            TerminalEvent::Typed => self.mark_seen(session, cx),
            // Start or try again; another build is never replaced from a
            // terminal — its page asks, with the count of what closes.
            TerminalEvent::Reconnect => self.retry_host(session.host, false, cx),
            TerminalEvent::Problem(text) => self.notice(text.clone(), cx),
        }
    }

    /// An update of `host`'s list — a session added, changed, gone, or
    /// its title — taken in by the table, and what it says done.
    pub(in crate::gui) fn take_list_update(&mut self, host: HostId, update: Update, cx: &mut Context<Self>) {
        // What the person looks at now decides whether news is a note or
        // already seen.
        self.mark_seen_if_looked_at(cx);
        let changes = self.table.update(host, &update);
        match update {
            Update::SessionAdded { session } | Update::SessionChanged { session } => {
                let id = key(host, session.id);
                if let (Some(info), Some((view, _))) = (self.session(id).cloned(), self.views.get(&id)) {
                    view.update(cx, |view, cx| view.set_info(info, cx));
                }
            }
            Update::SessionRemoved { session } => {
                let session = key(host, session);
                self.views.remove(&session);
                // The tab goes with it, in any window (DM10); the list loses
                // its row whether or not there was a tab.
                self.apply(cx, |ws| ws.remove_session(session));
            }
            _ => {}
        }
        self.carry_out_table(changes, cx);
    }

    /// What the table's automata said, in their order.
    pub(in crate::gui) fn carry_out_table(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) {
        let (mut arranged, mut order) = (false, false);
        for change in changes {
            match change {
                Change::Sessions(sessions::Effect::SetPinned { key, pinned }) => {
                    self.call(key.host, Call::SetPinned { session: wire(key), pinned }, cx)
                }
                Change::Sessions(sessions::Effect::Arranged) => arranged = true,
                Change::Sessions(sessions::Effect::OrderChanged) => order = true,
                // The window draws the list from the table as it is, and a
                // refused drop never moved the row here.
                Change::Sessions(sessions::Effect::Rows(_) | sessions::Effect::Refused(_)) => {}
                Change::Attention(molf_core::attention::Effect::Note(session, ask)) => self.note(session, ask, cx),
                Change::Attention(molf_core::attention::Effect::Retract(session)) => {
                    if let Some(desktop) = &self.desktop {
                        desktop.retract(session);
                    }
                    #[cfg(windows)]
                    cx.dismiss_system_notification(&note_tag(session));
                }
                Change::Attention(molf_core::attention::Effect::MarkSeen(session)) => {
                    self.call(session.host, Call::MarkSeen { session: wire(session) }, cx)
                }
            }
        }
        // Wherever a row went, every strip shows its sessions in the list's
        // order (D123).
        if arranged {
            self.apply(cx, |_| ());
        }
        // The order is in `windows.json`, though no layout changed.
        if order {
            self.save(cx);
        }
        cx.notify();
    }

    /// A name of the person's; `None` gives the automatic one back (S4).
    pub fn rename(&mut self, session: Key, name: Option<String>, cx: &mut Context<Self>) {
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.call(session.host, Call::Rename { session: wire(session), name }, cx);
    }

    /// The row put at `index` of the list — counted once it is taken out
    /// — into the section `pinned` names (S3, D115). The place is this
    /// window's (D210) and goes into `windows.json`; a pin is the session's,
    /// and its daemon is told; across the link only with the link to it
    /// (D244).
    pub fn reorder(&mut self, session: Key, index: usize, pinned: bool, cx: &mut Context<Self>) {
        let changes = self.table.place(session, index, pinned);
        self.carry_out_table(changes, cx);
    }

    /// The row dragged to `to` of the list — counted with the row still
    /// there — and let go, into the section `pinned` names (S3, D115).
    pub fn move_row(&mut self, session: Key, to: usize, pinned: bool, cx: &mut Context<Self>) {
        let changes = self.table.move_row(session, to, pinned);
        self.carry_out_table(changes, cx);
    }

    /// Pinned: to the end of the pinned rows; unpinned: to the head of the
    /// others (D115). Not without the link to it (D244).
    pub fn set_pinned(&mut self, session: Key, pinned: bool, cx: &mut Context<Self>) {
        let changes = self.table.pin(session, pinned);
        self.carry_out_table(changes, cx);
    }

    pub fn toggle_pin(&mut self, session: Key, cx: &mut Context<Self>) {
        if let Some(pinned) = self.session(session).map(|s| s.pinned) {
            self.set_pinned(session, !pinned, cx);
        }
    }

    /// Whether closing `tab` only hides it — what its close button says,
    /// asked of the same rule that closes it, so the dash and the cross
    /// never disagree with what a click does.
    pub fn closing_hides(&self, tab: molf_layout::TabId) -> bool {
        molf_core::window::close_tab(&self.layout.core, self.table.sessions(), tab, false) == Close::Hide
    }

    /// Closing a tab (D115). The list's tab and a pinned session's are
    /// hidden; any other session ends — at once when only a shell at its
    /// prompt goes with it, after a question otherwise. The daemon checks,
    /// not the window: it is the one that knows what runs, at the moment it
    /// would end it. Without the daemon nothing can end, and the tab is
    /// only hidden.
    pub fn close_tab(&mut self, tab: molf_layout::TabId, cx: &mut Context<Self>) {
        let confirm = self.settings().terminal.confirm_close;
        match molf_core::window::close_tab(&self.layout.core, self.table.sessions(), tab, confirm) {
            Close::Hide => self.apply(cx, |ws| drop(ws.close_tab(tab))),
            Close::Kill { session, incarnation, if_idle } => {
                let call = Call::Kill { session: wire(session), incarnation, if_idle };
                self.request(session.host, call, move |shell, result, cx| {
                    let CallResult::Error(error) = result else { return };
                    match molf_core::window::close_refused(&error) {
                        CloseRefused::Ask { program } => shell.ask_close(session, incarnation, program, cx),
                        CloseRefused::Say => shell.fail(session.host, &error, cx),
                    }
                });
            }
        }
    }

    /// The question of a close that would end a program (D115), in the
    /// window that shows the session.
    fn ask_close(&mut self, session: Key, incarnation: u32, program: String, cx: &mut Context<Self>) {
        let Some(name) = self.session(session).map(|s| s.name.clone()) else { return };
        let window = self.window_of_session(session).unwrap_or(self.layout.model().active_window());
        let Some(handle) = self.handle(window) else { return };
        // Outside the shell's update: the dialog reads the shell as it draws.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                crate::gui::sessions::confirm_close(session, incarnation, name, program, window, cx)
            });
        });
    }

    /// "Pin & hide" from that question: the session stays, out of sight.
    pub fn pin_and_hide(&mut self, session: Key, cx: &mut Context<Self>) {
        self.set_pinned(session, true, cx);
        self.apply(cx, |ws| ws.tab_of(session).map(|tab| ws.close_tab(tab)));
    }

    /// Stop exactly this process: the session leaves the list (S2, DM10): a question answered after the shell was
    /// replaced does not end the new one.
    pub fn stop_incarnation(&mut self, session: Key, incarnation: u32, cx: &mut Context<Self>) {
        self.call(session.host, Call::Kill { session: wire(session), incarnation, if_idle: false }, cx);
    }

    /// "Open in new window": the session's tab, wherever it was or wasn't,
    /// in a window of its own.
    pub fn open_in_new_window(&mut self, session: Key, cx: &mut Context<Self>) {
        self.show_at(session, Place::NewWindow { bounds: None }, cx);
    }

    /// "Finished" and "waiting" hold until the person has seen the session
    /// (S10): it is on view in the focused window, or they typed into it.
    pub fn mark_seen_if_looked_at(&mut self, cx: &mut Context<Self>) {
        let front = self.layout.model().front_session().filter(|s| self.in_front_focused(*s, cx));
        let changes = self.table.looking(front, self.settings().agent.notify);
        self.carry_out_table(changes, cx);
    }

    fn mark_seen(&mut self, session: Key, cx: &mut Context<Self>) {
        let changes = self.table.looked(session);
        self.carry_out_table(changes, cx);
    }

    /// One system notification per transition into "waiting" or "finished"
    /// (S11). The mark in the list and on the tab stays whether or not the
    /// desktop shows it.
    fn note(&mut self, session: Key, ask: Ask, cx: &mut Context<Self>) {
        let Some(info) = self.session(session) else { return };
        let note = notify::Note {
            title: info.name.clone(),
            status: match ask {
                Ask::Waiting => t!("notify-waiting"),
                Ask::Done => t!("notify-done"),
            },
            folder: info.cwd.display_from(self.home_of(session.host)),
            quiet: self.settings().agent.sound == Sound::None,
        };
        if let Some(desktop) = &self.desktop {
            desktop.show(session, note);
            return;
        }
        // Windows: the shell's own toast through GPUI, which there can take
        // one back (`Hide`) — tagged with the session, so a newer note
        // replaces its older one and a seen or ended session takes it away,
        // as on Linux. A note the Kit pushes stays until it times out, and a
        // toast left on screen is what the shell gives the front to when a
        // window goes (seen on the stand).
        #[cfg(windows)]
        cx.show_system_notification(gpui_kit::SystemNotification {
            tag: note_tag(session).into(),
            title: note.title.clone().into(),
            body: note.body().into(),
            actions: Vec::new(),
        });
        #[cfg(not(windows))]
        {
            let Some(handle) = self.handle(self.layout.model().active_window()) else { return };
            let _ = handle.update(cx, |_, window, cx| {
                use gpui_kit::component::WindowExt as _;
                let note = gpui_kit::component::notification::Notification::info(note.body())
                    .title(note.title)
                    .in_app_and_system()
                    .on_click(move |_, _, cx| {
                        crate::gui::shell::later(cx, move |shell, cx| shell.open_from_note(session, cx))
                    });
                window.push_notification(note, cx);
            });
        }
    }

    /// The notification's session shown, by its id: one that ended meanwhile
    /// opens nothing.
    fn open_from_note(&mut self, session: Key, cx: &mut Context<Self>) {
        if self.session(session).is_some() {
            let window = self.window_of_session(session).unwrap_or(self.layout.model().active_window());
            self.reveal(session, window, cx);
        }
    }

    /// The desktop's clicks come from its own thread; they enter GPUI here.
    /// On Windows they come from GPUI's toasts, by tag.
    pub(in crate::gui) fn connect_desktop(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            let shell = cx.entity().downgrade();
            cx.on_system_notification_response(move |response, cx| {
                if let Some(session) = session_of_tag(&response.tag) {
                    let _ = shell.update(cx, |shell, cx| shell.open_from_note(session, cx));
                }
            });
        }
        let (sender, mut clicks) = futures::channel::mpsc::unbounded();
        self.desktop = Desktop::connect(move |session| {
            let _ = sender.unbounded_send(session);
        });
        cx.spawn(async move |this, cx| {
            while let Some(session) = clicks.next().await {
                if this.update(cx, |shell: &mut Shell, cx| shell.open_from_note(session, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

/// A session's note on the Windows shell: its tag, and the session back from
/// it when the note is clicked.
#[cfg(any(windows, test))]
fn note_tag(session: Key) -> String {
    format!("session-{}-{}", session.host, session.id)
}

#[cfg(any(windows, test))]
fn session_of_tag(tag: &str) -> Option<Key> {
    let (host, id) = tag.strip_prefix("session-")?.split_once('-')?;
    Some(Key::new(host.parse().ok()?, id.parse().ok()?))
}

#[cfg(test)]
mod note_tags {
    use super::*;

    #[test]
    fn a_note_s_tag_names_its_session_back() {
        let session = Key::new(3, 4_503_599_627_370_495);
        assert_eq!(session_of_tag(&note_tag(session)), Some(session));
        assert_eq!(session_of_tag("session-x-1"), None);
        assert_eq!(session_of_tag("other"), None);
    }
}
