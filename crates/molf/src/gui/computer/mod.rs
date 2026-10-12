//! The computers of the window (D201): this machine and every other one
//! `computers` names, each with a line to its daemon. Here the shell keeps
//! the list of them — follows `computers`, tries a new one, takes one out,
//! names them — and the files beside say how one is reached (`link`), how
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
use molf_core::line::Event;
use molf_proto::Machine;
use molf_settings::Edit;

use crate::gui::{
    computer::{
        line::{Line, LinkState},
        origin::Origin,
    },
    shell::Shell,
    table::{Computer, HERE, Key},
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

    /// Where a terminal opens when nothing better is known: the daemon's
    /// home, or the root, a folder that surely exists.
    pub(in crate::gui) fn home_or_root(&self, computer: Computer) -> PathBuf {
        self.home_of(computer).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"))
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
        let (host, log) = (self.computer_name(computer), self.dirs.daemon_log());
        let facts = status::Context { host: &host, sessions: self.sessions_of(computer), daemon_log: &log };
        status::of(&line.core, &facts)
    }

    /// A computer's name when it is another one than this: what a
    /// sentence about it names (D211, D217). `None` for this machine,
    /// which goes without saying.
    pub fn far_name(&self, computer: Computer) -> Option<String> {
        self.lines.get(&computer).filter(|line| !line.origin.is_here()).map(|_| self.computer_name(computer))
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

    /// Whether `computer` is on the line and recognises speech: a
    /// dictation could go there (D203).
    pub fn hears(&self, computer: Computer) -> bool {
        self.lines.get(&computer).is_some_and(|l| l.voice && l.core.connected())
    }

    /// Whose daemon recognises a dictation into a session of `near`
    /// (D203): the one `voice.host` names, when it is on the line and has
    /// voice on; without a name, `near` when it has, else the first
    /// computer that has. `None`: nobody would. The rule is the phone's
    /// too (`molf_core::voice::hearer`).
    pub fn voice_host(&self, near: Option<Computer>) -> Option<Computer> {
        // Chosen by name in `voice.host`: a name no computer has is a
        // computer nobody hears on.
        let chosen = self
            .settings()
            .voice
            .host
            .as_deref()
            .map(|name| self.computers().into_iter().find(|c| self.computer_key(*c) == name));
        let hears = |c: &Option<Computer>| c.is_some_and(|c| self.hears(c));
        molf_core::voice::hearer(chosen, near.map(Some), self.computers().into_iter().map(Some), hears).flatten()
    }

    /// A line for every computer `computers` names and none for one it no
    /// longer does. A computer taken out takes its sessions out of the
    /// window — their tabs, their rows — and nothing else: they run on.
    pub(in crate::gui) fn follow_computers(&mut self, cx: &mut Context<Self>) {
        let mut wanted: Vec<String> = Vec::new();
        for name in &self.settings().computers {
            let name = name.trim().to_string();
            if !name.is_empty() && !wanted.contains(&name) {
                wanted.push(name);
            }
        }
        let gone: Vec<Computer> = self
            .lines
            .iter()
            .filter(|(_, line)| {
                !line.core.trial() && line.origin.host().is_some_and(|host| !wanted.iter().any(|w| w == host))
            })
            .map(|(c, _)| *c)
            .collect();
        for computer in gone {
            self.drop_computer(computer, cx);
        }
        for name in wanted {
            if self.computer_named(&name).is_some() {
                continue;
            }
            self.add_line(name, false, cx);
        }
    }

    /// A line to another computer, `ssh` knowing it as `host`, numbered
    /// anew and connecting; with `trial`, not one of `computers` yet.
    fn add_line(&mut self, host: String, trial: bool, cx: &mut Context<Self>) -> Computer {
        let computer = self.next_computer;
        self.next_computer += 1;
        let backend = (self.remote_backend)(&host, &self.dirs, self.encoding);
        let machine = link::unknown(&host);
        let platform = self.platform.clone();
        let line = Line::new(Origin::Ssh { host }, trial, platform, backend, machine, self.batch, computer, cx);
        self.lines.insert(computer, line);
        self.drive(computer, Event::Start, cx);
        computer
    }

    pub(in crate::gui) fn drop_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        self.close_questions(computer);
        // Its line goes first: nothing it still says is taken in.
        self.lines.remove(&computer);
        self.table.drop_computer(computer);
        self.views.retain(|key, _| key.computer != computer);
        if self.settings_computer == computer {
            self.settings_computer = HERE;
        }
        // Before the list has come, the layout is not this run's yet.
        if self.launch.restored {
            let mine: Vec<Key> = self.layout.model.sessions().into_iter().filter(|s| s.computer == computer).collect();
            self.apply(cx, |ws| {
                for session in mine {
                    ws.remove_session(session);
                }
            });
        }
    }

    /// "Add a computer" (D221): a line to `host` that is not in `computers`
    /// yet. `None` when the window already has it.
    pub fn try_computer(&mut self, host: String, cx: &mut Context<Self>) -> Option<Computer> {
        let host = host.trim().to_string();
        if host.is_empty() || self.computer_named(&host).is_some() {
            return None;
        }
        let computer = self.add_line(host, true, cx);
        cx.notify();
        Some(computer)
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
        let Some(line) = self.lines.get(&computer).filter(|line| line.core.trial()) else { return };
        let Some(host) = line.origin.host().map(str::to_string) else { return };
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.drive(computer, Event::Adopted { name }, cx);
        let mut list = self.settings().computers.clone();
        match replacing.and_then(|old| self.lines.get(&old)).and_then(|line| line.origin.host().map(str::to_string)) {
            Some(old) => {
                for entry in &mut list {
                    if entry.trim() == old {
                        *entry = host.clone();
                    }
                }
                let mut edits = vec![Edit::set(&["computers"], list)];
                if self.settings().voice.host.as_deref() == Some(old.as_str()) {
                    edits.push(Edit::set(&["voice", "host"], host.clone()));
                }
                if let Some(old) = replacing {
                    self.drop_computer(old, cx);
                }
                self.edit_settings(edits, cx);
            }
            None => {
                list.push(host);
                self.edit_settings(vec![Edit::set(&["computers"], list)], cx);
            }
        }
        cx.notify();
    }

    /// The person gave up on a computer being tried: its line goes.
    pub fn drop_trial(&mut self, computer: Computer, cx: &mut Context<Self>) {
        if self.lines.get(&computer).is_some_and(|line| line.core.trial()) {
            self.drop_computer(computer, cx);
            cx.notify();
        }
    }

    /// "Remove" in a computer's menu: out of `computers`, which takes it out
    /// of the window. A computer already gone — taken out of
    /// `settings.json` while a picker that named it was open — is nothing
    /// to do.
    pub fn remove_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        let Some(name) = self.lines.get(&computer).and_then(|line| line.origin.host()).map(str::to_string) else {
            return;
        };
        let left: Vec<String> = self.settings().computers.iter().filter(|n| n.trim() != name).cloned().collect();
        self.edit_settings(vec![Edit::set(&["computers"], left)], cx);
    }

    /// Try again, Start, Restart: a try now and the quick tries again
    /// (D222); with `replace`, a daemon of another build there is stopped
    /// for this build's (D204).
    pub fn retry_computer(&mut self, computer: Computer, replace: bool, cx: &mut Context<Self>) {
        self.drive(computer, Event::TryNow { replace }, cx);
        cx.notify();
    }
}
