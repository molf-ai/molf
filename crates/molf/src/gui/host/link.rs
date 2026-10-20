//! The link to one host's daemon, as the window carries it out: what
//! comes back from the link is turned into events of the link's core
//! (`molf_core::link`), and what the core answers is done here — a try
//! started, a timer set, the seat or the list asked for, a window opened,
//! molf quit. The calls answered in their place among the updates (A5) and
//! what the daemon said of itself are kept here too; every decision about
//! the link is the core's.

use std::{collections::HashMap, time::Duration};

use futures::StreamExt as _;
use gpui_kit::Context;
use molf_core::{
    layout::OnList,
    link::{
        self as common, Timer,
        window::{Effect, Event, Seat},
    },
};
use molf_proto::{Call, CallResult, DaemonProblem, DaemonState, Machine, RefusedReason, SettingEdit, WirePath};

pub use molf_core::link::LinkState;

use crate::gui::{
    host::{
        driver::{self, Backend, Driver, DriverEvent},
        reach::Reach,
    },
    shell::{Shell, settings::DaemonView},
    table::{HostId, LOCAL},
};

pub(in crate::gui) type Reply = Box<dyn FnOnce(&mut Shell, CallResult, &mut Context<Shell>)>;

/// The link to one host's daemon.
pub(in crate::gui) struct Link {
    /// Where it goes: this machine, or another by `ssh`.
    pub(in crate::gui) reach: Reach,
    /// What it decides: where it stands, when it is tried, and why not.
    pub(in crate::gui) core: molf_core::link::window::Link,
    pub(in crate::gui) driver: Driver,
    /// Its daemon has voice input on (V8, `DaemonState::voice`).
    pub(in crate::gui) voice: bool,
    /// The daemon's machine, as its hello said (spec/remote.md RM7).
    pub(in crate::gui) machine: Machine,
    /// Calls answered in order with the updates (`Link::request`).
    pub(in crate::gui) replies: HashMap<u64, Reply>,
    next_token: u64,
    /// What is wrong with the daemon's own files, as it last said: the
    /// whole set each time.
    pub(in crate::gui) problems: Vec<DaemonProblem>,
    /// Its Claude Code (D295) and Codex (D370) accounts as its daemon last
    /// said; `None` while not connected.
    pub(in crate::gui) accounts: Option<molf_proto::Accounts>,
    pub(in crate::gui) codex_accounts: Option<molf_proto::Accounts>,
    /// Survives disconnects and manual choices, so repeated state is quiet.
    pub(in crate::gui) automatic_seen: [Option<molf_proto::AutomaticSwitch>; 2],
    pub(in crate::gui) project_limits_seen: [Vec<molf_proto::ProjectAccountLimit>; 2],
    /// Its integrations as its daemon last said (D400); empty while not
    /// connected.
    pub(in crate::gui) integrations: Vec<molf_proto::IntegrationInfo>,
    /// `daemon.json` as the daemon last said it (C13). Asked for when the
    /// settings window first opens on this connection, and kept up to date
    /// by the daemon from then on.
    pub(in crate::gui) daemon_settings: Option<DaemonView>,
    /// Counts the daemon's word on `daemon.json`: a page that asks the
    /// daemon more after a change can tell one happened.
    pub(in crate::gui) daemon_settings_revision: u64,
    pub(in crate::gui) settings_asked: bool,
}

/// What a link is made of: which host, how it is reached, and over
/// what.
pub(in crate::gui) struct Parts {
    pub host: HostId,
    pub reach: Reach,
    /// A host being tried before it joins `hosts`.
    pub trial: bool,
    /// What `uname -sm` says here (`Reach::policy`).
    pub platform: Option<String>,
    pub backend: Box<dyn Backend>,
    pub machine: Machine,
}

impl Link {
    /// A link over `backend`, its news taken in by the shell every `batch`,
    /// tagged with the host it came from. Not connected yet:
    /// `Event::Start` is.
    pub(in crate::gui) fn new(parts: Parts, batch: Duration, cx: &mut Context<Shell>) -> Self {
        let Parts { host, reach, trial, platform, backend, machine } = parts;
        let (driver, mut events) = Driver::new(backend);
        // The one place a foreign thread's news enters GPUI (A5).
        cx.spawn(async move |this, cx| {
            while let Some(first) = events.next().await {
                let mut gathered = vec![first];
                while let Ok(next) = events.try_recv() {
                    gathered.push(next);
                }
                if this.update(cx, |shell: &mut Shell, cx| shell.on_link_events(host, gathered, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(batch).await;
            }
        })
        .detach();
        let core = molf_core::link::window::Link::new(reach.policy(platform), trial);
        Link {
            reach,
            core,
            driver,
            voice: false,
            machine,
            replies: HashMap::new(),
            next_token: 1,
            problems: Vec::new(),
            accounts: None,
            codex_accounts: None,
            automatic_seen: [None, None],
            project_limits_seen: [Vec::new(), Vec::new()],
            integrations: Vec::new(),
            daemon_settings: None,
            daemon_settings_revision: 0,
            settings_asked: false,
        }
    }
}

impl Shell {
    /// A call to `host`'s daemon whose answer is handled in its place
    /// among that daemon's updates (A5). Without a connection the answer is
    /// "not connected", at once.
    pub fn request(
        &mut self,
        host: HostId,
        call: Call,
        on_reply: impl FnOnce(&mut Shell, CallResult, &mut Context<Shell>) + 'static,
    ) {
        let Some(link) = self.links.get_mut(&host) else { return };
        let token = link.next_token;
        link.next_token += 1;
        link.replies.insert(token, Box::new(on_reply));
        link.driver.request(call, token);
    }

    /// A call whose only answer of interest is a refusal, which is said.
    /// Without a connection nothing is sent: the window already shows that
    /// nothing can be (W28).
    pub(in crate::gui) fn call(&mut self, host: HostId, call: Call, _: &mut Context<Self>) {
        if !self.connected_to(host) {
            return;
        }
        self.request(host, call, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(host, &error, cx);
            }
        });
    }

    /// What the link said, in the order it said it.
    pub(in crate::gui) fn on_link_events(&mut self, host: HostId, batch: Vec<driver::Tagged>, cx: &mut Context<Self>) {
        for (attempt, event) in batch {
            // A host taken out of the window while its news was on the
            // way: nothing of it is wanted any more.
            let Some(link) = self.links.get(&host) else { return };
            // A try given up on for a newer one still reports its end, and
            // the updates of its connection are no news either (D240).
            if attempt.is_some_and(|attempt| !link.core.current(attempt)) {
                tracing::debug!(host, "news of an earlier try, dropped");
                continue;
            }
            let attempt = attempt.unwrap_or(link.core.attempt());
            let now = std::time::SystemTime::now();
            match event {
                DriverEvent::Connected(client, machine) => {
                    let link = self.link_mut(host);
                    link.machine = *machine;
                    link.driver.set_client(client);
                    self.drive(host, common::Event::Reached(attempt), cx);
                }
                DriverEvent::Failed(reason) => {
                    // A restart's next daemon still stepping aside for the
                    // old one is no news.
                    if !link.core.restart_pending() {
                        tracing::warn!(host, "daemon: {reason}");
                    }
                    self.drive(host, common::Event::Failed(attempt, reason, now), cx);
                }
                DriverEvent::Refused(refusal) => {
                    tracing::info!(host, "refused: {refusal:?}");
                    self.drive(host, Event::Refused(attempt, refusal), cx);
                }
                DriverEvent::Installing { sent, size } => self.drive(host, Event::Installing { sent, size }, cx),
                DriverEvent::Installed(outcome) => {
                    if let Err(failure) = &outcome {
                        tracing::warn!(host, "molf-server not put there: {failure}");
                    }
                    self.drive(host, Event::Installed(outcome), cx);
                }
                DriverEvent::Closed { intended } => self.on_closed(host, attempt, intended, cx),
                DriverEvent::Update(update) => self.on_update(host, update, cx),
                DriverEvent::Reply { token, result } => {
                    if let Some(handler) = self.link_mut(host).replies.remove(&token) {
                        handler(self, result, cx);
                    }
                }
            }
        }
    }

    /// An event of `host`'s link, and what its core says to do.
    pub(in crate::gui) fn drive(&mut self, host: HostId, event: impl Into<Event>, cx: &mut Context<Self>) {
        let Some(link) = self.links.get_mut(&host) else { return };
        let effects = link.core.apply(event);
        self.carry_out(host, effects, cx);
    }

    /// What the link's core said, in its order.
    pub(in crate::gui) fn carry_out(&mut self, host: HostId, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for effect in effects {
            let Some(link) = self.links.get(&host) else { return };
            match effect {
                Effect::Link(common::Effect::Connect { attempt, replace }) => {
                    if replace {
                        link.driver.replace_next();
                    }
                    link.driver.connect(attempt);
                }
                Effect::Link(common::Effect::Schedule(timer, wait)) => self.schedule(host, timer, wait, cx),
                Effect::Link(common::Effect::Disconnect) => self.let_go(host, cx),
                Effect::Link(common::Effect::Subscribe(attempt)) => self.subscribe(host, attempt),
                Effect::Link(common::Effect::Changed) => {
                    let online = link.core.connected();
                    let changes = self.table.set_online(host, online);
                    self.carry_out_table(changes, cx);
                }
                Effect::TakeSeat(attempt) => self.take_seat(attempt),
                Effect::Install(path) => {
                    tracing::info!(host, "putting this build's molf-server at {path}");
                    link.driver.install(path);
                }
                Effect::GiveName(name) => self.give_name(host, name),
                Effect::HandOver => self.hand_over(),
                Effect::OpenWindow(request) => self.on_open_window(request.request_id, request.cwd, cx),
                Effect::Quit => self.quit(cx),
                Effect::ShowWindow { list } => {
                    // What is asked is said at the foot of the list (D211),
                    // so the window opens with its list showing.
                    if list && let Some(window) = self.layout.model().windows().first().map(|w| w.id) {
                        let edge = self.list_edge();
                        let _ = self.apply(cx, |ws| ws.show_list(window, edge));
                    }
                    self.show_first_window(cx);
                }
                Effect::CloseQuestions => self.close_questions(host),
                Effect::Ask => self.show_question(host),
                Effect::Decline => self.decline_question(),
                Effect::Asking(open) => link.driver.asking(open),
                // What ended the link is known to the daemon, not here: it
                // dropped the connection, and its log says why.
                Effect::SeatLost => tracing::warn!(
                    "daemon: the link went down before the seat was answered; reconnecting. See {}",
                    self.dirs().daemon_log().display()
                ),
            }
        }
    }

    /// A wait the link asked for, fired back at it.
    fn schedule(&self, host: HostId, timer: Timer, wait: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |shell, cx| {
                shell.drive(host, common::Event::Fired(timer, std::time::SystemTime::now()), cx)
            });
        })
        .detach();
    }

    /// The seat first (A4): of two window processes started at the same
    /// moment, one keeps the windows and the other hands its request over
    /// and leaves.
    fn take_seat(&mut self, attempt: molf_core::link::Attempt) {
        self.request(LOCAL, Call::RegisterGui, move |shell, result, cx| {
            let seat = match result {
                CallResult::Ok => Seat::Taken,
                // Only the daemon's own refusal means another process holds
                // the seat; any other failure is the link itself going down.
                CallResult::Error(error) if error.reason() != Some(RefusedReason::GuiAlreadyRegistered) => {
                    tracing::debug!("seat not answered: {error}");
                    Seat::LineDown
                }
                _ => Seat::HeldElsewhere { restored: shell.layout.core.restored() },
            };
            shell.drive(LOCAL, Event::Seat(attempt, seat), cx);
        });
    }

    /// Another window process has the seat and this one shows nothing yet:
    /// its start is handed over, and it leaves.
    fn hand_over(&mut self) {
        // Windows lets a process bring its window to the front only when the
        // one in front lets it: this process was started by the person — a
        // terminal, the tray, a shortcut — and passes that on to the window
        // process, which would otherwise only flash in the taskbar. Any
        // process, for the moment this one has left: it does not know
        // which process holds the seat.
        #[cfg(windows)]
        // SAFETY: a plain call.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                windows_sys::Win32::UI::WindowsAndMessaging::ASFW_ANY,
            );
        }
        let request = Call::OpenWindow { request_id: request_id(), cwd: self.launch.cwd.clone().map(WirePath::new) };
        // Whatever comes back, this process is done: a lost answer is not
        // asked again.
        self.request(LOCAL, request, |_, _, cx| cx.quit());
    }

    /// The daemon's state and what follows it. Answered in order with the
    /// updates (D240): nothing that follows the snapshot is taken in before
    /// it.
    fn subscribe(&mut self, host: HostId, attempt: molf_core::link::Attempt) {
        self.request(host, Call::Subscribe, move |shell, result, cx| {
            let (state, synced) = match result {
                CallResult::State(state) => (Some(state), Ok(())),
                CallResult::Error(error) => (None, Err(Some(error))),
                _ => (None, Err(None)),
            };
            let Some(link) = shell.links.get_mut(&host) else { return };
            let current = link.core.current(attempt);
            let effects = link.core.apply(common::Event::Synced(attempt, synced, std::time::SystemTime::now()));
            if current && let Some(state) = state {
                // Ahead of whatever the snapshot sets off: a session spawned
                // or attached from here answers in this window's theme (T11).
                shell.send_theme(host, cx);
                shell.on_snapshot(host, state, cx);
            }
            shell.carry_out(host, effects, cx);
        });
    }

    /// The name given in "Add a host" goes to the daemon there.
    fn give_name(&mut self, host: HostId, name: String) {
        let edit = SettingEdit { path: vec!["name".into()], value: Some(serde_json::json!(name)) };
        self.request(host, Call::EditDaemonSettings { edits: vec![edit] }, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(host, &error, cx);
            }
        });
    }

    /// A consistent picture of one daemon, and from here on only what
    /// follows it.
    fn on_snapshot(&mut self, host: HostId, state: DaemonState, cx: &mut Context<Self>) {
        // The extra keys are a phone's; a window is never given them.
        if host == LOCAL {
            // A daemon newly reached has no feed for its tray (D411).
            self.tray_forget_sent();
        }
        let link = self.link_mut(host);
        link.problems = state.problems.clone();
        // A snapshot's last switch is history, not a new notification.
        for (index, accounts) in [&state.accounts, &state.codex_accounts].into_iter().enumerate() {
            if let Some(event) = accounts.as_ref().and_then(|accounts| accounts.automatic.clone()) {
                link.automatic_seen[index] = Some(event);
            }
        }
        link.accounts = state.accounts.clone();
        link.codex_accounts = state.codex_accounts.clone();
        link.integrations = state.integrations.clone().unwrap_or_default();
        link.voice = state.voice;
        link.machine.name = state.name.clone();
        if let Some(restarted) = &state.restarted {
            self.take_restarted(host, restarted, cx);
        }
        // Online before the list goes in: what the list says to tell its
        // daemon ("seen") waits for the link (D244).
        let mut changes = self.table.set_online(host, true);
        changes.extend(self.table.replace(host, state));
        // A pinned account at its limit still needs attention when the
        // window reconnects. The historical automatic switch was seeded above.
        for provider in molf_proto::Provider::ALL {
            if let Some(accounts) = self.accounts_of(host, provider).cloned() {
                self.take_accounts(host, provider, accounts, cx);
            }
        }
        if self.settings_window.is_some() && host == self.settings_host {
            self.ask_daemon_settings();
        }
        match self.layout.core.on_list(self.link(host).core.policy().local) {
            OnList::Restore => self.restore(cx),
            // A host heard from for the first time this run kept the
            // tabs the saved layout gave it until now; those of sessions it
            // no longer has go, as after any reconnect.
            OnList::Reconcile => self.reconcile_after_reconnect(host, cx),
            OnList::Wait => {}
        }
        // After the layout is this run's: an order kept before the restore
        // would write an empty `windows.json` over the saved one. Notes
        // answered while the link was down go; the session in front is seen.
        self.carry_out_table(changes, cx);
        self.mark_seen_if_looked_at(cx);
        self.ask_conversations(Some(host), true, cx);
        self.ask_worktrees(Some(host), true, cx);
        // A new master, perhaps: the forwards asked of it again (D331).
        self.reforward(host, cx);
        self.follow_ports(host, cx);
        cx.notify();
    }

    fn on_closed(&mut self, host: HostId, attempt: molf_core::link::Attempt, intended: bool, cx: &mut Context<Self>) {
        self.let_go(host, cx);
        let at = std::time::SystemTime::now();
        self.drive(host, common::Event::Closed { attempt, intended, at }, cx);
    }

    /// The connection is gone, closed by itself or let go by the link: its
    /// own close, then, is stale and never comes here.
    fn let_go(&mut self, host: HostId, cx: &mut Context<Self>) {
        let link = self.link_mut(host);
        link.driver.set_client(None);
        // Said by a daemon that is gone; the next one says its own.
        link.problems.clear();
        link.accounts = None;
        link.codex_accounts = None;
        link.integrations.clear();
        link.settings_asked = false;
        for (_, (view, _)) in self.views.iter().filter(|(k, _)| k.host == host) {
            view.update(cx, |view, cx| view.connection_changed(false, cx));
        }
    }
}

fn request_id() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    )
}
