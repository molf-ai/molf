//! The computers of the window (D201): this machine and every other one
//! `computers` names, each with a line to its daemon. Here the shell carries
//! out what `molf_core::computers` decides of the list — follows
//! `computers`, tries a new one, takes one out — and names them; the files
//! beside say how one is reached (`link`), how
//! the window carries out its line (`line`; what the line decides is
//! `molf_core::line`), which policy it has (`origin`), how it stands in
//! words (`status`), what its `ssh` asks (`ask`), and the dialog that adds
//! one (`add`).

pub(crate) mod add;
pub(crate) mod ask;
pub(crate) mod line;
pub(crate) mod link;
pub(crate) mod origin;
pub(crate) mod status;

use std::path::{Path, PathBuf};

use gpui_kit::Context;
use molf_core::{
    computers,
    line::{Event, window},
    provider::{self, Candidate, Capability},
};
use molf_proto::Machine;
use molf_settings::Edit;

use crate::gui::{
    computer::{
        line::{Line, LinkState},
        origin::Origin,
    },
    shell::Shell,
    table::{Computer, HERE},
};

impl Shell {
    pub(in crate::gui) fn line(&self, computer: Computer) -> &Line {
        // `HERE` is never taken out, and every other computer's line lives
        // as long as its sessions do: a key names a computer that has one.
        &self.lines[&computer]
    }

    pub(in crate::gui) fn line_mut(&mut self, computer: Computer) -> &mut Line {
        self.lines.get_mut(&computer).expect("a line for every computer a key names")
    }

    /// The computer `ssh` knows by `name`, if the window has it.
    pub(in crate::gui) fn computer_named(&self, name: &str) -> Option<Computer> {
        self.lines.iter().find(|(_, line)| line.origin.host() == Some(name)).map(|(c, _)| *c)
    }

    /// Every computer the window has, this machine first.
    pub fn computers(&self) -> Vec<Computer> {
        self.lines.iter().filter(|(_, line)| !line.core.trial()).map(|(c, _)| *c).collect()
    }

    /// A computer's machine, as its daemon's hello said.
    pub fn machine_of(&self, computer: Computer) -> &Machine {
        &self.line(computer).machine
    }

    /// A daemon's home — what `~` means in its sessions' folders. Not the
    /// window's own: the two differ for a daemon on another machine.
    pub fn home_of(&self, computer: Computer) -> Option<&Path> {
        self.line(computer).machine.home.as_ref().map(|home| home.as_path())
    }

    /// Where a terminal opens when nothing better is known
    /// (`molf_core::window::home_or_root`).
    pub(in crate::gui) fn home_or_root(&self, computer: Computer) -> PathBuf {
        molf_core::window::home_or_root(self.home_of(computer))
    }

    /// What a computer is called (D218): the name its daemon gives itself,
    /// the same in every window and on every phone; before its hello, the
    /// name it is known by.
    pub fn computer_name(&self, computer: Computer) -> String {
        let named = &self.machine_of(computer).name;
        if named.is_empty() { self.computer_key(computer) } else { named.clone() }
    }

    /// How `computer` stands, in the words every place says it in.
    pub fn status(&self, computer: Computer) -> status::Status {
        let line = self.line(computer);
        let (name, log) = (self.computer_name(computer), self.dirs.daemon_log());
        let several = self.computers().len() > 1;
        let facts = status::Context { name: &name, several, sessions: self.sessions_of(computer), daemon_log: &log };
        status::of(&line.core, &facts)
    }

    /// A computer's name when it is another one than this: what a
    /// sentence about it names (D211, D217). `None` for this machine,
    /// which goes without saying.
    pub fn far_name(&self, computer: Computer) -> Option<String> {
        self.lines.get(&computer).filter(|line| !line.origin.is_here()).map(|_| self.computer_name(computer))
    }

    /// A computer's name where a sentence about its daemon has to say
    /// which (D258): while the window has more than one computer, this
    /// machine's too. `None` with one — "the daemon" says it all.
    pub fn daemon_named(&self, computer: Computer) -> Option<String> {
        (self.computers().len() > 1).then(|| self.computer_name(computer))
    }

    /// "The daemon is not connected", naming it when there are several
    /// (D258).
    pub fn disconnected(&self, computer: Computer) -> String {
        match self.daemon_named(computer) {
            Some(name) => crate::t!("palette-disconnected-on", computer = name.as_str()),
            None => crate::t!("palette-disconnected"),
        }
    }

    /// What a computer is known by in this window's files — `computers`,
    /// `voice.host`, `windows.json`: the name `ssh` knows it under, this
    /// machine's host name. A rename does not change it.
    pub fn computer_key(&self, computer: Computer) -> String {
        match self.line(computer).origin.host() {
            Some(host) => host.to_string(),
            None => self.machine_of(computer).host.clone(),
        }
    }

    /// How the line to this machine's daemon stands. The tests read the
    /// state itself; every view reads `status`.
    #[cfg(test)]
    pub fn link_state(&self) -> &LinkState {
        self.line(HERE).core.state()
    }

    #[cfg(test)]
    pub fn link_state_of(&self, computer: Computer) -> &LinkState {
        self.line(computer).core.state()
    }

    pub fn connected_to(&self, computer: Computer) -> bool {
        self.lines.get(&computer).is_some_and(|line| line.core.connected())
    }

    /// Every computer as the rule of who carries out a service sees it
    /// (`molf_core::provider`), by the key `voice.host` names it with.
    pub fn candidates(&self) -> Vec<Candidate<String>> {
        self.computers()
            .into_iter()
            .map(|c| Candidate {
                key: self.computer_key(c),
                connected: self.connected_to(c),
                voice: self.lines.get(&c).is_some_and(|l| l.voice),
            })
            .collect()
    }

    /// The computer the window knows by `key`, and the name it shows: a
    /// key no computer has any more is shown as written.
    pub fn computer_by_key(&self, key: &str) -> (Option<Computer>, String) {
        let found = self.computers().into_iter().find(|c| self.computer_key(*c) == key);
        (found, found.map_or_else(|| key.to_string(), |c| self.computer_name(c)))
    }

    /// Whose daemon recognises a dictation into a session of `near`: the
    /// rule is the core's and the phone's (`molf_core::provider`), the
    /// choice `voice.host` in `settings.json` (D214). `None`: nobody would.
    pub fn voice_computer(&self, near: Option<Computer>) -> Option<Computer> {
        let near = near.map(|c| self.computer_key(c));
        let chosen = self.settings().voice.host.clone();
        let key = provider::provider(Capability::Voice, chosen.as_ref(), near.as_ref(), &self.candidates())?;
        self.computer_by_key(&key).0
    }

    /// The Runs on row (D255): `None` while there is nothing to choose
    /// from; else what the choice in `voice.host` means now.
    pub fn voice_choice(&self) -> Option<provider::Choice<String>> {
        let chosen = self.settings().voice.host.clone();
        provider::choice(Capability::Voice, chosen.as_ref(), &self.candidates())
    }

    /// A line for every computer `computers` names and none for one it no
    /// longer does, but for the window's own writes not read back yet
    /// (`molf_core::computers`). A computer taken out takes its sessions out
    /// of the window — their tabs, their rows — and nothing else: they run
    /// on.
    pub(in crate::gui) fn follow_computers(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings();
        let configured = computers::Event::Configured {
            computers: settings.computers.clone(),
            voice_host: settings.voice.host.clone(),
        };
        self.drive_computers(configured, cx);
    }

    /// An event of the window's computers, and what the core says to do.
    pub(in crate::gui) fn drive_computers(&mut self, event: computers::Event, cx: &mut Context<Self>) {
        let effects = self.others.apply(event);
        let mut edits = Vec::new();
        for effect in effects {
            match effect {
                computers::Effect::Add { computer, host, trial } => self.add_line(computer, host, trial, cx),
                computers::Effect::Drop(computer) => self.drop_computer(computer, cx),
                computers::Effect::Adopted { computer, name } => {
                    self.drive(computer, window::Event::Adopted { name }, cx)
                }
                computers::Effect::WriteComputers(list) => edits.push(Edit::set(&["computers"], list)),
                computers::Effect::WriteVoiceHost(host) => edits.push(Edit::set(&["voice", "host"], host)),
            }
        }
        // One write for what one change asked.
        if !edits.is_empty() {
            self.edit_settings(edits, cx);
        }
        cx.notify();
    }

    /// A line to another computer, `ssh` knowing it as `host`, connecting;
    /// with `trial`, not one of `computers` yet.
    fn add_line(&mut self, computer: Computer, host: String, trial: bool, cx: &mut Context<Self>) {
        let backend = (self.remote_backend)(&host, &self.dirs, self.encoding);
        let machine = link::unknown(&host);
        let platform = self.platform.clone();
        let parts = line::Parts { computer, origin: Origin::Ssh { host }, trial, platform, backend, machine };
        let line = Line::new(parts, self.batch, cx);
        self.lines.insert(computer, line);
        self.drive(computer, Event::Start, cx);
    }

    fn drop_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        self.close_questions(computer);
        // Its line goes first: nothing it still says is taken in.
        self.lines.remove(&computer);
        let changes = self.table.drop_computer(computer);
        self.carry_out_table(changes, cx);
        self.views.retain(|key, _| key.computer != computer);
        if self.settings_computer == computer {
            self.settings_computer = HERE;
        }
        self.drop_tabs_of(computer, cx);
    }

    /// "Add a computer" (D221): a line to `host` that is not in `computers`
    /// yet. `None` when the window already has it.
    pub fn try_computer(&mut self, host: String, cx: &mut Context<Self>) -> Option<Computer> {
        let before = self.lines.len();
        self.drive_computers(computers::Event::Try(host.clone()), cx);
        (self.lines.len() > before).then(|| self.others.named(host.trim())).flatten()
    }

    /// How a computer being tried came out, once it has: in, or out with
    /// why (`molf_core::line::Line::trial_outcome`).
    pub fn trial_outcome(&self, computer: Computer) -> Option<Result<(), link::Failure>> {
        let line = self.lines.get(&computer).filter(|line| line.core.trial())?;
        Some(line.core.trial_outcome()?.map_err(Clone::clone))
    }

    /// How a computer being tried stands, while it is one.
    pub fn trial_state(&self, computer: Computer) -> Option<&LinkState> {
        self.lines.get(&computer).filter(|line| line.core.trial()).map(|line| line.core.state())
    }

    /// The computer tried answered: into `computers` — in the place of
    /// `replacing`, when it is a new way to reach that one — and, with a
    /// `name`, so called in its own `daemon.json` (D218, D221).
    pub fn adopt_trial(
        &mut self,
        computer: Computer,
        name: Option<String>,
        replacing: Option<Computer>,
        cx: &mut Context<Self>,
    ) {
        self.drive_computers(computers::Event::Adopt { computer, replacing, name }, cx);
    }

    /// The person gave up on a computer being tried: its line goes.
    pub fn drop_trial(&mut self, computer: Computer, cx: &mut Context<Self>) {
        self.drive_computers(computers::Event::GiveUp(computer), cx);
    }

    /// "Remove" in a computer's menu: out of `computers`, which takes it out
    /// of the window. A computer already gone — taken out of
    /// `settings.json` while a picker that named it was open — is nothing
    /// to do.
    pub fn remove_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        self.drive_computers(computers::Event::Remove(computer), cx);
    }

    /// Try again, Start, Restart: a try now and the quick tries again
    /// (D222); with `replace`, a daemon of another build there is stopped
    /// for this build's (D204).
    pub fn retry_computer(&mut self, computer: Computer, replace: bool, cx: &mut Context<Self>) {
        self.drive(computer, Event::TryNow { replace }, cx);
        cx.notify();
    }
}

/// "Disconnect a computer…": another computer out of the window (D211).
pub(crate) fn disconnect_picker(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let choices = {
        let shell = crate::gui::shell::shell(cx);
        let shell = shell.read(cx);
        let sessions = shell.sessions();
        shell
            .computers()
            .into_iter()
            .filter(|c| *c != crate::gui::table::HERE)
            .map(|c| crate::gui::picker::Choice {
                label: shell.computer_name(c),
                detail: Some(if shell.connected_to(c) {
                    let count = sessions.iter().filter(|(k, _)| k.computer == c).count();
                    crate::t!("computer-sessions-count", count = count)
                } else {
                    shell.status(c).word
                }),
                value: c.to_string(),
            })
            .collect()
    };
    crate::gui::picker::open(
        choices,
        crate::t!("computer-disconnect-placeholder"),
        crate::t!("computer-disconnect-none"),
        |value, cx| {
            let Ok(computer) = value.parse() else { return };
            crate::gui::shell::later(cx, move |shell, cx| shell.remove_computer(computer, cx))
        },
        window,
        cx,
    );
}
