//! The line to one computer's daemon, as the window carries it out: what
//! comes back from the link is turned into events of the line's core
//! (`molf_core::line`), and what the core answers is done here — a try
//! started, a timer set, the seat or the list asked for, a window opened,
//! molf quit. The calls answered in their place among the updates (A5) and
//! what the daemon said of itself are kept here too; every decision about
//! the line is the core's.

use std::{collections::HashMap, time::Duration};

use futures::StreamExt as _;
use gpui_kit::Context;
use molf_core::{
    layout::OnList,
    line::{
        self as common, Timer,
        window::{Effect, Event, Seat},
    },
};
use molf_proto::{Call, CallResult, DaemonProblem, DaemonState, Machine, RefusedReason, SettingEdit, WirePath};

pub use molf_core::line::LinkState;

use crate::gui::{
    computer::{
        link::{self, Backend, Link, LinkEvent},
        origin::Origin,
    },
    shell::{Shell, settings::DaemonView},
    table::{Computer, HERE},
};

pub(in crate::gui) type Reply = Box<dyn FnOnce(&mut Shell, CallResult, &mut Context<Shell>)>;

/// The line to one computer's daemon.
pub(in crate::gui) struct Line {
    /// Where it goes: this machine, or another by `ssh`.
    pub(in crate::gui) origin: Origin,
    /// What it decides: where it stands, when it is tried, and why not.
    pub(in crate::gui) core: molf_core::line::window::Line,
    pub(in crate::gui) link: Link,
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
    /// `daemon.json` as the daemon last said it (C13). Asked for when the
    /// settings window first opens on this connection, and kept up to date
    /// by the daemon from then on.
    pub(in crate::gui) daemon_settings: Option<DaemonView>,
    /// Counts the daemon's word on `daemon.json`: a page that asks the
    /// daemon more after a change can tell one happened.
    pub(in crate::gui) daemon_settings_revision: u64,
    pub(in crate::gui) settings_asked: bool,
}

/// What a line is made of: which computer, how it is reached, and over
/// what.
pub(in crate::gui) struct Parts {
    pub computer: Computer,
    pub origin: Origin,
    /// A computer being tried before it joins `computers`.
    pub trial: bool,
    /// What `uname -sm` says here (`Origin::policy`).
    pub platform: Option<String>,
    pub backend: Box<dyn Backend>,
    pub machine: Machine,
}

impl Line {
    /// A line over `backend`, its news taken in by the shell every `batch`,
    /// tagged with the computer it came from. Not connected yet:
    /// `Event::Start` is.
    pub(in crate::gui) fn new(parts: Parts, batch: Duration, cx: &mut Context<Shell>) -> Self {
        let Parts { computer, origin, trial, platform, backend, machine } = parts;
        let (link, mut events) = Link::new(backend);
        // The one place a foreign thread's news enters GPUI (A5).
        cx.spawn(async move |this, cx| {
            while let Some(first) = events.next().await {
                let mut gathered = vec![first];
                while let Ok(next) = events.try_recv() {
                    gathered.push(next);
                }
                if this.update(cx, |shell: &mut Shell, cx| shell.on_link_events(computer, gathered, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(batch).await;
            }
        })
        .detach();
        let core = molf_core::line::window::Line::new(origin.policy(platform), trial);
        Line {
            origin,
            core,
            link,
            voice: false,
            machine,
            replies: HashMap::new(),
            next_token: 1,
            problems: Vec::new(),
            daemon_settings: None,
            daemon_settings_revision: 0,
            settings_asked: false,
        }
    }
}

impl Shell {
    /// A call to `computer`'s daemon whose answer is handled in its place
    /// among that daemon's updates (A5). Without a connection the answer is
    /// "not connected", at once.
    pub fn request(
        &mut self,
        computer: Computer,
        call: Call,
        on_reply: impl FnOnce(&mut Shell, CallResult, &mut Context<Shell>) + 'static,
    ) {
        let Some(line) = self.lines.get_mut(&computer) else { return };
        let token = line.next_token;
        line.next_token += 1;
        line.replies.insert(token, Box::new(on_reply));
        line.link.request(call, token);
    }

    /// A call whose only answer of interest is a refusal, which is said.
    /// Without a connection nothing is sent: the window already shows that
    /// nothing can be (W28).
    pub(in crate::gui) fn call(&mut self, computer: Computer, call: Call, _: &mut Context<Self>) {
        if !self.connected_to(computer) {
            return;
        }
        self.request(computer, call, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(computer, &error, cx);
            }
        });
    }

    /// What the link said, in the order it said it.
    pub(in crate::gui) fn on_link_events(
        &mut self,
        computer: Computer,
        batch: Vec<link::Tagged>,
        cx: &mut Context<Self>,
    ) {
        for (attempt, event) in batch {
            // A computer taken out of the window while its news was on the
            // way: nothing of it is wanted any more.
            let Some(line) = self.lines.get(&computer) else { return };
            // A try given up on for a newer one still reports its end, and
            // the updates of its connection are no news either (D240).
            if attempt.is_some_and(|attempt| !line.core.current(attempt)) {
                tracing::debug!(computer, "news of an earlier try, dropped");
                continue;
            }
            let attempt = attempt.unwrap_or(line.core.attempt());
            let now = std::time::SystemTime::now();
            match event {
                LinkEvent::Connected(client, machine) => {
                    let line = self.line_mut(computer);
                    line.machine = *machine;
                    line.link.set_client(client);
                    self.drive(computer, common::Event::Reached(attempt), cx);
                }
                LinkEvent::Failed(reason) => {
                    // A restart's next daemon still stepping aside for the
                    // old one is no news.
                    if !line.core.restart_pending() {
                        tracing::warn!(computer, "daemon: {reason}");
                    }
                    self.drive(computer, common::Event::Failed(attempt, reason, now), cx);
                }
                LinkEvent::Refused(refusal) => {
                    tracing::info!(computer, "refused: {refusal:?}");
                    self.drive(computer, Event::Refused(attempt, refusal), cx);
                }
                LinkEvent::Installing { sent, size } => self.drive(computer, Event::Installing { sent, size }, cx),
                LinkEvent::Installed(outcome) => {
                    if let Err(failure) = &outcome {
                        tracing::warn!(computer, "molf-server not put there: {failure}");
                    }
                    self.drive(computer, Event::Installed(outcome), cx);
                }
                LinkEvent::Closed { intended } => self.on_closed(computer, attempt, intended, cx),
                LinkEvent::Update(update) => self.on_update(computer, update, cx),
                LinkEvent::Reply { token, result } => {
                    if let Some(handler) = self.line_mut(computer).replies.remove(&token) {
                        handler(self, result, cx);
                    }
                }
            }
        }
    }

    /// An event of `computer`'s line, and what its core says to do.
    pub(in crate::gui) fn drive(&mut self, computer: Computer, event: impl Into<Event>, cx: &mut Context<Self>) {
        let Some(line) = self.lines.get_mut(&computer) else { return };
        let effects = line.core.apply(event);
        self.carry_out(computer, effects, cx);
    }

    /// What the line's core said, in its order.
    pub(in crate::gui) fn carry_out(&mut self, computer: Computer, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for effect in effects {
            let Some(line) = self.lines.get(&computer) else { return };
            match effect {
                Effect::Line(common::Effect::Connect { attempt, replace }) => {
                    if replace {
                        line.link.replace_next();
                    }
                    line.link.connect(attempt);
                }
                Effect::Line(common::Effect::Schedule(timer, wait)) => self.schedule(computer, timer, wait, cx),
                Effect::Line(common::Effect::Disconnect) => self.let_go(computer, cx),
                Effect::Line(common::Effect::Subscribe(attempt)) => self.subscribe(computer, attempt),
                Effect::Line(common::Effect::Changed) => {
                    let online = line.core.connected();
                    let changes = self.table.set_online(computer, online);
                    self.carry_out_table(changes, cx);
                }
                Effect::TakeSeat(attempt) => self.take_seat(attempt),
                Effect::Install(path) => {
                    tracing::info!(computer, "putting this build's molf-server at {path}");
                    line.link.install(path);
                }
                Effect::GiveName(name) => self.give_name(computer, name),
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
                Effect::CloseQuestions => self.close_questions(computer),
                Effect::Ask => self.show_question(computer),
                Effect::Decline => self.decline_question(),
                Effect::Asking(open) => line.link.asking(open),
                // What ended the line is known to the daemon, not here: it
                // dropped the connection, and its log says why.
                Effect::SeatLost => tracing::warn!(
                    "daemon: the line went down before the seat was answered; reconnecting. See {}",
                    self.dirs().daemon_log().display()
                ),
            }
        }
    }

    /// A wait the line asked for, fired back at it.
    fn schedule(&self, computer: Computer, timer: Timer, wait: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |shell, cx| {
                shell.drive(computer, common::Event::Fired(timer, std::time::SystemTime::now()), cx)
            });
        })
        .detach();
    }

    /// The seat first (A4): of two window processes started at the same
    /// moment, one keeps the windows and the other hands its request over
    /// and leaves.
    fn take_seat(&mut self, attempt: molf_core::line::Attempt) {
        self.request(HERE, Call::RegisterGui, move |shell, result, cx| {
            let seat = match result {
                CallResult::Ok => Seat::Taken,
                // Only the daemon's own refusal means another process holds
                // the seat; any other failure is the line itself going down.
                CallResult::Error(error) if error.reason() != Some(RefusedReason::GuiAlreadyRegistered) => {
                    tracing::debug!("seat not answered: {error}");
                    Seat::LineDown
                }
                _ => Seat::HeldElsewhere { restored: shell.layout.core.restored() },
            };
            shell.drive(HERE, Event::Seat(attempt, seat), cx);
        });
    }

    /// Another window process has the seat and this one shows nothing yet:
    /// its start is handed over, and it leaves.
    fn hand_over(&mut self) {
        let request = Call::OpenWindow { request_id: request_id(), cwd: self.launch.cwd.clone().map(WirePath::new) };
        // Whatever comes back, this process is done: a lost answer is not
        // asked again.
        self.request(HERE, request, |_, _, cx| cx.quit());
    }

    /// The daemon's state and what follows it. Answered in order with the
    /// updates (D240): nothing that follows the snapshot is taken in before
    /// it.
    fn subscribe(&mut self, computer: Computer, attempt: molf_core::line::Attempt) {
        self.request(computer, Call::Subscribe, move |shell, result, cx| {
            let (state, synced) = match result {
                CallResult::State(state) => (Some(state), Ok(())),
                CallResult::Error(error) => (None, Err(Some(error))),
                _ => (None, Err(None)),
            };
            let Some(line) = shell.lines.get_mut(&computer) else { return };
            let current = line.core.current(attempt);
            let effects = line.core.apply(common::Event::Synced(attempt, synced, std::time::SystemTime::now()));
            if current && let Some(state) = state {
                shell.on_snapshot(computer, state, cx);
            }
            shell.carry_out(computer, effects, cx);
        });
    }

    /// The name given in "Add a computer" goes to the daemon there.
    fn give_name(&mut self, computer: Computer, name: String) {
        let edit = SettingEdit { path: vec!["name".into()], value: Some(serde_json::json!(name)) };
        self.request(computer, Call::EditDaemonSettings { edits: vec![edit] }, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(computer, &error, cx);
            }
        });
    }

    /// A consistent picture of one daemon, and from here on only what
    /// follows it.
    fn on_snapshot(&mut self, computer: Computer, state: DaemonState, cx: &mut Context<Self>) {
        // The extra keys are a phone's; a window is never given them.
        let line = self.line_mut(computer);
        line.problems = state.problems.clone();
        line.voice = state.voice;
        line.machine.name = state.name.clone();
        // Online before the list goes in: what the list says to tell its
        // daemon ("seen") waits for the line (D244).
        let mut changes = self.table.set_online(computer, true);
        changes.extend(self.table.replace(computer, state));
        if self.settings_window.is_some() && computer == self.settings_computer {
            self.ask_daemon_settings();
        }
        match self.layout.core.on_list(self.line(computer).core.policy().local) {
            OnList::Restore => self.restore(cx),
            // A computer heard from for the first time this run kept the
            // tabs the saved layout gave it until now; those of sessions it
            // no longer has go, as after any reconnect.
            OnList::Reconcile => self.reconcile_after_reconnect(computer, cx),
            OnList::Wait => {}
        }
        // After the layout is this run's: an order kept before the restore
        // would write an empty `windows.json` over the saved one. Notes
        // answered while the line was down go; the session in front is seen.
        self.carry_out_table(changes, cx);
        self.mark_seen_if_looked_at(cx);
        cx.notify();
    }

    fn on_closed(
        &mut self,
        computer: Computer,
        attempt: molf_core::line::Attempt,
        intended: bool,
        cx: &mut Context<Self>,
    ) {
        self.let_go(computer, cx);
        let at = std::time::SystemTime::now();
        self.drive(computer, common::Event::Closed { attempt, intended, at }, cx);
    }

    /// The connection is gone, closed by itself or let go by the line: its
    /// own close, then, is stale and never comes here.
    fn let_go(&mut self, computer: Computer, cx: &mut Context<Self>) {
        let line = self.line_mut(computer);
        line.link.set_client(None);
        // Said by a daemon that is gone; the next one says its own.
        line.problems.clear();
        line.settings_asked = false;
        for (_, (view, _)) in self.views.iter().filter(|(k, _)| k.computer == computer) {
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
