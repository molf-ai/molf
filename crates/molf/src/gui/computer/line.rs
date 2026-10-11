//! The line to one computer's daemon (PR7, PR16): how it stands, the calls
//! answered in their place among the updates, the seat (A4), the list of
//! sessions, and what happens when the line is lost.

use std::{collections::HashMap, sync::Arc, time::Duration};

use futures::StreamExt as _;
use gpui_kit::Context;
use molf_client::Client;
use molf_proto::{Call, CallResult, DaemonProblem, Machine, RefusedReason, SessionInfo, WirePath};

use crate::{
    gui::{
        computer::{
            link::{self, Backend, Link},
            origin::{Origin, Seat},
            reconnect::{Next, Reconnect},
        },
        shell::{Shell, settings::DaemonView},
        table::{Computer, HERE},
    },
    t,
};

/// Where the line to the daemon stands (PR7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Connected,
    /// Lost; the next attempt is on its way.
    Reconnecting,
    Failed(link::Failure),
    /// After a reconnect another window process holds the daemon's seat
    /// (A4): this one no longer hears of changes.
    SeatTaken,
    /// Connected, but the daemon did not send its list of sessions; the
    /// reason as words.
    NoSessionList(String),
    /// Another computer's daemon was stopped on purpose; it is not started
    /// again from here by itself (PR16).
    Stopped,
    /// Another computer cannot be served as it is: no server of this build
    /// there, or a daemon of another build (D202, D204). Waits for the
    /// person.
    Refused(link::Refusal),
    /// `ssh` was not let in — a refused key or password, a host key not
    /// trusted, a question answered no — with what `ssh` said last. Not
    /// tried again by itself: the next try would ask, or fail, the same
    /// way (D213).
    SignInFailed(link::Failure),
    /// This build's server is being put over there (D212): how much of it,
    /// and what the computer said before, should the copy fail.
    Installing {
        done: u8,
        missing: link::Refusal,
    },
    /// The copy of the server did not get there: why, and what it was to
    /// settle. Try again puts it there again.
    InstallFailed {
        failure: link::Failure,
        missing: link::Refusal,
    },
}

pub(in crate::gui) type Reply = Box<dyn FnOnce(&mut Shell, CallResult, &mut Context<Shell>)>;

/// The line to one computer's daemon.
pub(in crate::gui) struct Line {
    /// Where it goes: this machine, or another by `ssh`.
    pub(in crate::gui) origin: Origin,
    pub(in crate::gui) link: Link,
    /// Where it stands, and how it is kept (PR16, D222).
    pub(in crate::gui) reconnect: Reconnect,
    /// Its daemon has voice input on (V8, `Update::Voice`).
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
    /// The name given in "Add a computer", for its `daemon.json`: kept
    /// until a daemon there answers, since a computer that only needs molf
    /// is added before there is anyone to tell (D221).
    pub(in crate::gui) name_to_give: Option<String>,
    /// A daemon of another build with no sessions may still be replaced
    /// without a question (D223): only until this line first reaches a
    /// daemon, and only once, so two builds' windows cannot take turns
    /// replacing each other's.
    quiet_replace: bool,
}

impl Line {
    /// A line over `backend`, its news taken in by the shell, tagged with
    /// the computer it came from. Not connected yet.
    pub(in crate::gui) fn new(
        origin: Origin,
        backend: Box<dyn Backend>,
        machine: Machine,
        batch: Duration,
        computer: Computer,
        cx: &mut Context<Shell>,
    ) -> Self {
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
        Line {
            origin,
            link,
            reconnect: Reconnect::default(),
            voice: false,
            machine,
            replies: HashMap::new(),
            next_token: 1,
            problems: Vec::new(),
            daemon_settings: None,
            daemon_settings_revision: 0,
            settings_asked: false,
            name_to_give: None,
            quiet_replace: true,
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

    /// The line could not be made: said, and tried again or not by
    /// whose line it is (`Reconnect::failed`).
    pub(in crate::gui) fn on_failed(
        &mut self,
        computer: Computer,
        reason: link::Failure,
        said_no: bool,
        cx: &mut Context<Self>,
    ) {
        let line = self.line_mut(computer);
        // A restart's next daemon still stepping aside for the old one is
        // no news. Otherwise the reason is a diagnostic; the sentence is
        // ours.
        if !line.reconnect.restart_pending() {
            tracing::warn!(computer, "daemon: {reason}");
        }
        let next = line.reconnect.failed(&line.origin, reason, said_no, std::time::SystemTime::now());
        self.carry_out(computer, next, cx);
        cx.notify();
    }

    /// What `Reconnect` said comes next.
    fn carry_out(&mut self, computer: Computer, next: Next, cx: &mut Context<Self>) {
        match next {
            Next::RetryIn(wait) => self.connect_later(computer, wait, cx),
            Next::Quit => self.quit(cx),
            Next::ShowWindow => self.show_first_window(cx),
            Next::Nothing => {}
        }
    }

    /// The computer answered and cannot be served as it is (D202, D204).
    pub(in crate::gui) fn on_refused(&mut self, computer: Computer, refusal: link::Refusal, cx: &mut Context<Self>) {
        if self.install_missing(computer, &refusal, cx) {
            return;
        }
        // A daemon of another build with no sessions, before this
        // line first reached a daemon — here as the window starts,
        // or on another computer: nothing of the person's goes with
        // it, so it is replaced without a question and the start
        // goes on — the terminal `molf DIR` asked for included
        // (D223).
        if matches!(refusal, link::Refusal::OtherBuild { sessions: Some(0), .. }) && self.line(computer).quiet_replace {
            tracing::info!(computer, "a daemon of another build with no sessions: replaced");
            self.line_mut(computer).quiet_replace = false;
            return self.retry_computer(computer, true, cx);
        }
        tracing::warn!(computer, "refused: {refusal:?}");
        let line = self.line_mut(computer);
        line.reconnect.set(LinkState::Refused(refusal));
        // This machine's: there is no window yet to ask in, and
        // what is asked is said at the foot of the list (D211),
        // so the window opens with its list showing.
        if line.origin.failure_shows_window() {
            if let Some(window) = self.layout.model.windows().first().map(|w| w.id) {
                let edge = self.list_edge();
                let _ = self.apply(cx, |ws| ws.show_list(window, edge));
            }
            self.show_first_window(cx);
        }
        cx.notify();
    }

    /// Another attempt at `computer`'s line after `wait`, unless something
    /// else has happened to it meanwhile.
    fn connect_later(&self, computer: Computer, wait: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |shell, _| {
                if let Some(line) = shell.lines.get(&computer)
                    && line.reconnect.retry_due()
                {
                    line.link.connect();
                }
            });
        })
        .detach();
    }

    /// The line is up: its client is kept, and the seat or the list is
    /// asked for.
    pub(in crate::gui) fn on_connected(&mut self, computer: Computer, client: Option<Arc<Client>>) {
        self.line(computer).link.set_client(client);
        let line = self.line_mut(computer);
        line.reconnect.connected();
        if !line.origin.takes_seat() {
            self.give_name(computer);
            // A window on another machine takes no seat there (D206): the
            // list at once.
            return self.subscribe(computer);
        }
        // The seat first (A4): of two window processes started at the same
        // moment, one keeps the windows and the other hands its request over
        // and leaves.
        self.request(HERE, Call::RegisterGui, |shell, result, cx| shell.on_registered(result, cx));
    }

    fn on_registered(&mut self, result: CallResult, cx: &mut Context<Self>) {
        match result {
            CallResult::Ok => self.seat().told_register_lost = false,
            // Only the daemon's own refusal means another process holds the
            // seat. Any other failure is the line itself going down, and its
            // `Closed` — before or after this answer — brings the reconnect;
            // reading it as a lost seat would stop the reconnecting for good.
            CallResult::Error(error) if error.reason() != Some(RefusedReason::GuiAlreadyRegistered) => {
                if !std::mem::replace(&mut self.seat().told_register_lost, true) {
                    // What ended the line is known to the daemon, not here:
                    // it dropped the connection, and its log says why.
                    tracing::warn!(
                        "daemon: the line went down before the seat was answered ({}); reconnecting. See {}",
                        error.message.as_deref().unwrap_or("no reason given"),
                        self.dirs().daemon_log().display()
                    );
                }
                return;
            }
            _ => return self.on_seat_taken(cx),
        }
        self.subscribe(HERE);
    }

    /// The list and what follows it. Answered in order with the updates:
    /// nothing that follows the snapshot is taken in before it.
    pub(in crate::gui) fn subscribe(&mut self, computer: Computer) {
        self.request(computer, Call::SubscribeSessions, move |shell, result, cx| {
            let reason = match result {
                CallResult::Sessions { sessions } => {
                    shell.on_snapshot(computer, sessions, cx);
                    return shell.open_waiting(cx);
                }
                CallResult::Error(error) => crate::errors::describe(&error),
                _ => t!("error-unsupported"),
            };
            let line = shell.line_mut(computer);
            line.reconnect.set(LinkState::NoSessionList(reason));
            if line.origin.takes_seat() {
                shell.show_first_window(cx);
                shell.open_waiting(cx);
            }
            cx.notify();
        });
    }

    fn on_seat_taken(&mut self, cx: &mut Context<Self>) {
        if self.launch.restored {
            // Lost the seat while away: another window process has it now,
            // and this one would no longer hear of anything.
            self.line_mut(HERE).reconnect.set(LinkState::SeatTaken);
            cx.notify();
        } else {
            let request =
                Call::OpenWindow { request_id: request_id(), cwd: self.launch.cwd.clone().map(WirePath::new) };
            // Whatever comes back, this process is done: a lost answer is
            // not asked again.
            self.request(HERE, request, |_, _, cx| cx.quit());
        }
    }

    /// A consistent picture of one daemon, and from here on only what
    /// follows it.
    fn on_snapshot(&mut self, computer: Computer, sessions: Vec<SessionInfo>, cx: &mut Context<Self>) {
        self.table.replace(computer, sessions);
        let line = self.line_mut(computer);
        line.reconnect.set(LinkState::Connected);
        line.quiet_replace = false;
        let seat = line.origin.takes_seat();
        if self.settings_window.is_some() && computer == self.settings_computer {
            self.ask_daemon_settings();
        }
        if seat && !self.launch.restored {
            self.restore(cx);
        } else if self.launch.restored {
            // A computer heard from for the first time this run kept the
            // tabs the saved layout gave it until now; those of sessions it
            // no longer has go, as after any reconnect.
            self.reconcile_after_reconnect(computer, cx);
        }
        cx.notify();
    }

    pub(in crate::gui) fn on_closed(&mut self, computer: Computer, intended: bool, cx: &mut Context<Self>) {
        self.line(computer).link.set_client(None);
        let line = self.line_mut(computer);
        // Said by a daemon that is gone; the next one says its own.
        line.problems.clear();
        line.settings_asked = false;
        for (_, (view, _)) in self.views.iter().filter(|(k, _)| k.computer == computer) {
            view.update(cx, |view, cx| view.connection_changed(false, cx));
        }
        if self.quitting {
            return;
        }
        let line = self.line_mut(computer);
        let next = line.reconnect.closed(&line.origin, intended, std::time::SystemTime::now());
        self.carry_out(computer, next, cx);
        cx.notify();
    }

    /// This machine's seat (A4).
    fn seat(&mut self) -> &mut Seat {
        self.line_mut(HERE).origin.seat_mut().expect("this machine's line holds the seat")
    }
}

fn request_id() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    )
}
