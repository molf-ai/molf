//! The sessions as the daemons last said them (S2–S11): the table, one
//! terminal view per session, what the list does to them, and the
//! attention of an agent — "seen", and the desktop's notification.

use std::path::PathBuf;

use futures::StreamExt as _;
use gpui_kit::{AppContext as _, Context, Entity};
use molf_layout::Place;
use molf_proto::{AgentNeed, Call, CallResult, ErrorCode, SessionInfo, Spawn, WirePath};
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
        table::{Change, HostId, Key, LOCAL, key, wire},
        terminal::{TerminalEvent, TerminalView},
    },
    t,
};

impl Shell {
    /// Every session as the list shows them, in the person's order (D210).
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
        _: &mut Context<Self>,
    ) {
        if !self.connected_to(host) {
            return;
        }
        let request = Spawn { cwd: WirePath::new(cwd), program, args, cols: 80, rows: 24, name: None };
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
            // Typing into it is looking at it (S10), and being here (D300).
            TerminalEvent::Typed => {
                self.person_here(cx);
                self.mark_seen(session, cx)
            }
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
                Change::Sessions(sessions::Effect::Arranged) => arranged = true,
                Change::Sessions(sessions::Effect::OrderChanged) => order = true,
                // The window draws the list from the table as it is.
                Change::Sessions(sessions::Effect::Rows(_)) => {}
                Change::Attention(molf_core::attention::Effect::Note(session, ask)) => self.note(session, ask, cx),
                Change::Attention(molf_core::attention::Effect::Retract(session)) => {
                    if let Some(desktop) = &self.desktop {
                        desktop.retract(session, cx);
                    }
                }
                Change::Attention(molf_core::attention::Effect::MarkSeen(session)) => {
                    self.call(session.host, Call::MarkSeen { session: wire(session) }, cx)
                }
                Change::Attention(molf_core::attention::Effect::Wait(session, wait)) => {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(molf_core::attention::DELAY).await;
                        let _ = this.update(cx, |shell: &mut Shell, cx| {
                            let changes = shell.table.due(session, wait);
                            shell.carry_out_table(changes, cx);
                        });
                    })
                    .detach();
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

    /// The row put at `index` of the list, counted once it is taken out
    /// (S3). The place is this window's (D210) and goes into
    /// `windows.json`.
    pub fn reorder(&mut self, session: Key, index: usize, cx: &mut Context<Self>) {
        let changes = self.table.place(session, index);
        self.carry_out_table(changes, cx);
    }

    /// The row dragged to `to` of the list — counted with the row still
    /// there — and let go (S3).
    pub fn move_row(&mut self, session: Key, to: usize, cx: &mut Context<Self>) {
        let changes = self.table.move_row(session, to);
        self.carry_out_table(changes, cx);
    }

    /// Whether closing `tab` only hides it whatever runs there — what its
    /// close button says, asked of the same rule that closes it, so the
    /// dash and the cross never disagree with what a click does.
    pub fn closing_hides(&self, tab: molf_layout::TabId) -> bool {
        molf_core::window::close_tab(&self.layout.core, self.table.sessions(), tab) == Close::Hide
    }

    /// Closing a tab (D289). The list's tab is hidden; a session ends when
    /// only a shell at its prompt goes with it, and with a program running
    /// its tab is hidden and the program goes on. The daemon checks, not
    /// the window: it is the one that knows what runs, at the moment it
    /// would end it. Without the daemon nothing can end, and the tab is
    /// only hidden.
    pub fn close_tab(&mut self, tab: molf_layout::TabId, cx: &mut Context<Self>) {
        match molf_core::window::close_tab(&self.layout.core, self.table.sessions(), tab) {
            Close::Hide => self.apply(cx, |ws| drop(ws.close_tab(tab))),
            Close::Kill { session, incarnation } => {
                let call = Call::Kill { session: wire(session), incarnation, if_idle: true };
                self.request(session.host, call, move |shell, result, cx| {
                    let CallResult::Error(error) = result else { return };
                    match molf_core::window::close_refused(&error) {
                        CloseRefused::Hide => {
                            shell.apply(cx, |ws| ws.tab_of(session).map(|tab| drop(ws.close_tab(tab))));
                        }
                        CloseRefused::Say => shell.fail(session.host, &error, cx),
                    }
                });
            }
        }
    }

    /// Stop from the list (S2, D302): a shell at its prompt ends at once;
    /// with a program running the daemon refuses, naming it, and `window`
    /// asks the person. The daemon checks, not the window, as for a tab:
    /// it is the one that knows what runs, at the moment it would end it.
    pub fn stop(&mut self, session: Key, window: gpui_kit::AnyWindowHandle, _: &mut Context<Self>) {
        let Some(incarnation) = self.table.sessions().incarnation(&session) else { return };
        if !self.connected_to(session.host) {
            return;
        }
        let call = Call::Kill { session: wire(session), incarnation, if_idle: true };
        self.request(session.host, call, move |shell, result, cx| {
            let CallResult::Error(error) = result else { return };
            let Some(program) = sessions::stop_refused(&error) else {
                shell.fail(session.host, &error, cx);
                return;
            };
            let name = shell.session(session).map(|s| s.name.clone()).unwrap_or_default();
            let _ = cx.update_window(window, |_, window, cx| {
                crate::gui::sessions::ask_stop(session, incarnation, &name, &program, window, cx);
            });
        });
    }

    /// Stop exactly the process the person was asked about, whatever runs
    /// there now (S2, DM10): a shell that replaced it meanwhile lives on. A
    /// session that ended or was replaced while the question was open is
    /// what Stop wanted, or what it must not touch — neither is an error.
    pub fn stop_incarnation(&mut self, session: Key, incarnation: u32, _: &mut Context<Self>) {
        let call = Call::Kill { session: wire(session), incarnation, if_idle: false };
        self.request(session.host, call, move |shell, result, cx| {
            if let CallResult::Error(error) = result
                && !matches!(error.code, ErrorCode::NoSuchSession | ErrorCode::StaleIncarnation)
            {
                shell.fail(session.host, &error, cx);
            }
        });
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

    /// The person is at this window (D300): the hosts it reaches hear so,
    /// as `molf_core::presence` paces it.
    pub(in crate::gui) fn person_here(&mut self, cx: &mut Context<Self>) {
        self.presence.set_notifies(self.notifies());
        let online: Vec<HostId> = self.hosts().into_iter().filter(|h| self.connected_to(*h)).collect();
        for host in self.presence.here(std::time::Instant::now(), online) {
            self.call(host, Call::Active, cx);
        }
    }

    /// Whether this window shows notes at all: a desktop that takes them,
    /// and a person who wants some. One that does not never claims the
    /// person, or the device that can would stay quiet.
    pub(in crate::gui) fn notifies(&self) -> bool {
        self.desktop.is_some() && self.settings().agent.notify != molf_settings::gui::Notify::Never
    }

    /// One system notification per transition into "waiting" or "finished"
    /// (S11). The mark in the list and on the tab stays whether or not the
    /// desktop shows it.
    fn note(&mut self, session: Key, ask: Ask, cx: &mut Context<Self>) {
        let Some(info) = self.session(session) else { return };
        let folder = info.cwd.display_from(self.home_of(session.host));
        let agent = info.agent.as_ref();
        let agent_words = agent.and_then(|a| a.message.as_deref()).map(notify::shorten);
        let (status, detail) = match (ask, agent.map(|a| (a.state, a.need)), &info.notice) {
            (Ask::Waiting, Some((_, Some(AgentNeed::Permission))), _) => (t!("notify-permission"), agent_words),
            (Ask::Waiting, Some((_, Some(AgentNeed::Question))), _) => (t!("notify-question"), agent_words),
            (Ask::Waiting, Some((_, Some(AgentNeed::Auth))), _) => (t!("notify-auth"), agent_words),
            (Ask::Waiting, ..) => (t!("notify-waiting"), agent_words),
            (Ask::Failed, ..) => (t!("notify-failed"), agent_words),
            (Ask::Done, ..) => (t!("notify-done"), agent_words),
            // A program's own words, its title first when it gave one
            // (D300); nothing of the catalogue's is needed.
            (Ask::Notice, _, Some(notice)) if !notice.title.is_empty() => {
                (notify::shorten(&notice.title), Some(notify::shorten(&notice.body)))
            }
            (Ask::Notice, _, Some(notice)) => (notify::shorten(&notice.body), None),
            (Ask::Notice, _, None) => return,
        };
        // A session of another machine says which (D301): two hosts may
        // well have a session of the same name.
        let title = if session.host == LOCAL {
            info.name.clone()
        } else {
            t!("notify-title-host", session = info.name.as_str(), host = self.host_name(session.host))
        };
        let agent_settings = &self.settings().agent;
        // D301: a finished turn — the most frequent of them — is quiet
        // unless every note is to sound.
        let sounds = match ask {
            Ask::Done => agent_settings.sound == Sound::Done,
            _ => agent_settings.sound != Sound::Never,
        };
        let attention = ask == Ask::Waiting && agent_settings.attention;
        let note = notify::Note { title, status, detail: detail.unwrap_or(folder), quiet: !sounds };
        if let Some(desktop) = &self.desktop {
            desktop.show(session, note, cx);
        }
        if attention {
            self.ask_for_attention(session, cx);
        }
    }

    /// The Dock icon, the taskbar button (D301): once per request, and only
    /// while no window of molf has the focus — the person at one sees the
    /// dot.
    fn ask_for_attention(&self, session: Key, cx: &mut Context<Self>) {
        if cx.active_window().is_some() {
            return;
        }
        let window = self.window_of_session(session).unwrap_or(self.layout.model().active_window());
        if let Some(handle) = self.handle(window) {
            let _ = handle.update(cx, |_, window, _| window.request_attention());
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

    /// The desktop's clicks come from wherever it hears them — a thread of
    /// its own on Linux; they enter GPUI here.
    pub(in crate::gui) fn connect_desktop(&mut self, cx: &mut Context<Self>) {
        let (sender, mut clicks) = futures::channel::mpsc::unbounded();
        self.desktop = Desktop::connect(
            move |session| {
                let _ = sender.unbounded_send(session);
            },
            cx,
        );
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
