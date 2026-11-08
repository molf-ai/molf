//! The hosts of the window (D201): this machine and every other one
//! `hosts` names, each with a link to its daemon. Here the shell carries
//! out what `molf_core::hosts` decides of the list — follows
//! `hosts`, tries a new one, takes one out — and names them; the files
//! beside say how one is reached (`driver`), how
//! the window carries out its link (`link`; what the link decides is
//! `molf_core::link`), which way it goes (`reach`), how it stands in
//! words (`status`), what its `ssh` asks (`ask`), and the dialog that adds
//! one (`add`).

pub(crate) mod add;
pub(crate) mod ask;
pub(crate) mod driver;
pub(crate) mod link;
pub(crate) mod reach;
pub(crate) mod status;

use std::path::{Path, PathBuf};

use gpui_kit::Context;
use molf_core::{
    hosts,
    link::{Event, window},
    provider::{self, Candidate, Capability},
};
use molf_proto::Machine;
use molf_settings::Edit;

use crate::gui::{
    host::{
        link::{Link, LinkState},
        reach::Reach,
    },
    shell::Shell,
    table::{HostId, LOCAL},
};

impl Shell {
    pub(in crate::gui) fn link(&self, host: HostId) -> &Link {
        // `LOCAL` is never taken out, and every other host's link lives
        // as long as its sessions do: a key names a host that has one.
        &self.links[&host]
    }

    pub(in crate::gui) fn link_mut(&mut self, host: HostId) -> &mut Link {
        self.links.get_mut(&host).expect("a link for every host a key names")
    }

    /// The host `ssh` knows by `name`, if the window has it.
    pub(in crate::gui) fn host_named(&self, name: &str) -> Option<HostId> {
        self.links.iter().find(|(_, link)| link.reach.destination() == Some(name)).map(|(c, _)| *c)
    }

    /// Every host the window has, this machine first.
    pub fn hosts(&self) -> Vec<HostId> {
        self.links.iter().filter(|(_, link)| !link.core.trial()).map(|(c, _)| *c).collect()
    }

    /// A host's machine, as its daemon's hello said.
    pub fn machine_of(&self, host: HostId) -> &Machine {
        &self.link(host).machine
    }

    /// A daemon's home — what `~` means in its sessions' folders. Not the
    /// window's own: the two differ for a daemon on another machine.
    pub fn home_of(&self, host: HostId) -> Option<&Path> {
        self.link(host).machine.home.as_ref().map(|home| home.as_path())
    }

    /// Where a terminal opens when nothing better is known
    /// (`molf_core::window::home_or_root`).
    pub(in crate::gui) fn home_or_root(&self, host: HostId) -> PathBuf {
        molf_core::window::home_or_root(self.home_of(host))
    }

    /// What a host is called (D218): the name its daemon gives itself,
    /// the same in every window and on every phone; before its hello, the
    /// name it is known by.
    pub fn host_name(&self, host: HostId) -> String {
        let named = &self.machine_of(host).name;
        if named.is_empty() { self.host_key(host) } else { named.clone() }
    }

    /// How `host` stands, in the words every place says it in.
    pub fn status(&self, host: HostId) -> status::Status {
        let link = self.link(host);
        let (name, log) = (self.host_name(host), self.dirs.daemon_log());
        let several = self.hosts().len() > 1;
        let facts = status::Context {
            name: &name,
            several,
            sessions: self.sessions_of(host),
            daemon_log: &log,
            keyring_wait: link.keyring_wait,
        };
        status::of(&link.core, &facts)
    }

    /// A host's name when it is another one than this: what a
    /// sentence about it names (D211, D217). `None` for this machine,
    /// which goes without saying.
    pub fn far_name(&self, host: HostId) -> Option<String> {
        self.links.get(&host).filter(|link| !link.reach.is_local()).map(|_| self.host_name(host))
    }

    /// A host's name where a sentence about its daemon has to say
    /// which (D258): while the window has more than one host, this
    /// machine's too. `None` with one — "the daemon" says it all.
    pub fn daemon_named(&self, host: HostId) -> Option<String> {
        (self.hosts().len() > 1).then(|| self.host_name(host))
    }

    /// "The daemon is not connected", naming it when there are several
    /// (D258).
    pub fn disconnected(&self, host: HostId) -> String {
        match self.daemon_named(host) {
            Some(name) => crate::t!("palette-disconnected-on", host = name.as_str()),
            None => crate::t!("palette-disconnected"),
        }
    }

    /// What a host is known by in this window's files — `hosts`,
    /// `voice.host`, `windows.json`: the name `ssh` knows it under, this
    /// machine's hostname. A rename does not change it.
    pub fn host_key(&self, host: HostId) -> String {
        match self.link(host).reach.destination() {
            Some(destination) => destination.to_string(),
            None => self.machine_of(host).hostname.clone(),
        }
    }

    /// How the link to this machine's daemon stands. The tests read the
    /// state itself; every view reads `status`.
    #[cfg(test)]
    pub fn link_state(&self) -> &LinkState {
        self.link(LOCAL).core.state()
    }

    #[cfg(test)]
    pub fn link_state_of(&self, host: HostId) -> &LinkState {
        self.link(host).core.state()
    }

    pub fn connected_to(&self, host: HostId) -> bool {
        self.links.get(&host).is_some_and(|link| link.core.connected())
    }

    /// Every host as the rule of who carries out a service sees it
    /// (`molf_core::provider`), by the key `voice.host` names it with.
    pub fn candidates(&self) -> Vec<Candidate<String>> {
        self.hosts()
            .into_iter()
            .map(|c| Candidate {
                key: self.host_key(c),
                connected: self.connected_to(c),
                voice: self.links.get(&c).is_some_and(|l| l.voice),
            })
            .collect()
    }

    /// The host the window knows by `key`, and the name it shows: a
    /// key no host has any more is shown as written.
    pub fn host_by_key(&self, key: &str) -> (Option<HostId>, String) {
        let found = self.hosts().into_iter().find(|c| self.host_key(*c) == key);
        (found, found.map_or_else(|| key.to_string(), |c| self.host_name(c)))
    }

    /// Whose daemon recognises a dictation into a session of `near`: the
    /// rule is the core's and the phone's (`molf_core::provider`), the
    /// choice `voice.host` in `settings.json` (D214). `None`: nobody would.
    pub fn voice_host(&self, near: Option<HostId>) -> Option<HostId> {
        let near = near.map(|c| self.host_key(c));
        let chosen = self.settings().voice.host.clone();
        let key = provider::provider(Capability::Voice, chosen.as_ref(), near.as_ref(), &self.candidates())?;
        self.host_by_key(&key).0
    }

    /// The Runs on row (D255): `None` while there is nothing to choose
    /// from; else what the choice in `voice.host` means now.
    pub fn voice_choice(&self) -> Option<provider::Choice<String>> {
        let chosen = self.settings().voice.host.clone();
        provider::choice(Capability::Voice, chosen.as_ref(), &self.candidates())
    }

    /// A link for every host `hosts` names and none for one it no
    /// longer does, but for the window's own writes not read back yet
    /// (`molf_core::hosts`). A host taken out takes its sessions out
    /// of the window — their tabs, their rows — and nothing else: they run
    /// on.
    pub(in crate::gui) fn follow_hosts(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings();
        let configured =
            hosts::Event::Configured { hosts: settings.hosts.clone(), voice_host: settings.voice.host.clone() };
        self.drive_hosts(configured, cx);
    }

    /// An event of the window's hosts, and what the core says to do.
    pub(in crate::gui) fn drive_hosts(&mut self, event: hosts::Event, cx: &mut Context<Self>) {
        let effects = self.others.apply(event);
        let mut edits = Vec::new();
        for effect in effects {
            match effect {
                hosts::Effect::Add { host, destination, trial } => self.add_link(host, destination, trial, cx),
                hosts::Effect::Drop(host) => self.drop_host(host, cx),
                hosts::Effect::Adopted { host, name } => self.drive(host, window::Event::Adopted { name }, cx),
                hosts::Effect::WriteHosts(list) => edits.push(Edit::set(&["hosts"], list)),
                hosts::Effect::WriteVoiceHost(destination) => edits.push(Edit::set(&["voice", "host"], destination)),
            }
        }
        // One write for what one change asked.
        if !edits.is_empty() {
            self.edit_settings(edits, cx);
        }
        cx.notify();
    }

    /// A link to another host, `ssh` knowing it as `destination`, connecting;
    /// with `trial`, not one of `hosts` yet.
    fn add_link(&mut self, host: HostId, destination: String, trial: bool, cx: &mut Context<Self>) {
        let backend = (self.remote_backend)(&destination, &self.dirs, self.encoding);
        let machine = driver::unknown(&destination);
        let platform = self.platform.clone();
        let parts = link::Parts { host, reach: Reach::Ssh { destination }, trial, platform, backend, machine };
        let link = Link::new(parts, self.batch, cx);
        self.links.insert(host, link);
        self.drive(host, Event::Start, cx);
    }

    fn drop_host(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.close_questions(host);
        // Its link goes first: nothing it still says is taken in.
        self.links.remove(&host);
        let changes = self.table.drop_host(host);
        self.carry_out_table(changes, cx);
        self.views.retain(|key, _| key.host != host);
        if self.settings_host == host {
            self.settings_host = LOCAL;
        }
        self.drop_tabs_of(host, cx);
        self.sync_activity(cx);
    }

    /// "Add a host" (D221): a link to `destination` that is not in `hosts`
    /// yet. `None` when the window already has it.
    pub fn try_host(&mut self, destination: String, cx: &mut Context<Self>) -> Option<HostId> {
        let before = self.links.len();
        self.drive_hosts(hosts::Event::Try(destination.clone()), cx);
        (self.links.len() > before).then(|| self.others.named(destination.trim())).flatten()
    }

    /// How a host being tried came out, once it has: in, or out with
    /// why (`molf_core::link::Link::trial_outcome`).
    pub fn trial_outcome(&self, host: HostId) -> Option<Result<(), driver::Failure>> {
        let link = self.links.get(&host).filter(|link| link.core.trial())?;
        Some(link.core.trial_outcome()?.map_err(Clone::clone))
    }

    /// How a host being tried stands, while it is one.
    pub fn trial_state(&self, host: HostId) -> Option<&LinkState> {
        self.links.get(&host).filter(|link| link.core.trial()).map(|link| link.core.state())
    }

    /// The host tried answered: into `hosts` — in the place of
    /// `replacing`, when it is a new way to reach that one — and, with a
    /// `name`, so called in its own `daemon.json` (D218, D221).
    pub fn adopt_trial(
        &mut self,
        host: HostId,
        name: Option<String>,
        replacing: Option<HostId>,
        cx: &mut Context<Self>,
    ) {
        self.drive_hosts(hosts::Event::Adopt { host, replacing, name }, cx);
    }

    /// The person gave up on a host being tried: its link goes.
    pub fn drop_trial(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.drive_hosts(hosts::Event::GiveUp(host), cx);
    }

    /// "Remove" in a host's menu: out of `hosts`, which takes it out
    /// of the window. A host already gone — taken out of
    /// `settings.json` while a picker that named it was open — is nothing
    /// to do.
    pub fn remove_host(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.drive_hosts(hosts::Event::Remove(host), cx);
    }

    /// Try again, Start, Restart with this build: a try now and the quick
    /// tries again (D222); with `replace`, a daemon of another build there
    /// is replaced by this build's, its sessions kept (D204, DM20).
    pub fn retry_host(&mut self, host: HostId, replace: bool, cx: &mut Context<Self>) {
        self.drive(host, Event::TryNow { replace }, cx);
        cx.notify();
    }

    /// This machine's daemon waits at its start for the person at the
    /// keyring's password window (D337).
    pub fn keyring_waiting(&self) -> bool {
        self.links.get(&LOCAL).is_some_and(|link| link.keyring_wait)
    }

    /// The person goes on without history rather than answer a password
    /// window they may not even find: the daemon's wait reads this word as
    /// a closed window (D337).
    pub fn skip_keyring_wait(&mut self) {
        if let Err(error) = std::fs::write(self.dirs.keyring_skip(), b"") {
            tracing::warn!("the daemon is not told to go on without history: {error}");
        }
    }

    /// The action a host's status offers, wherever it is offered.
    pub fn act_on(&mut self, host: HostId, action: molf_core::status::Action, cx: &mut Context<Self>) {
        match action {
            molf_core::status::Action::Reopen => self.reopen(cx),
            action => self.retry_host(host, action.replaces(), cx),
        }
    }

    /// This machine's daemon is of another build that this window did not
    /// replace: the window starts again as that build — the window beside
    /// the daemon's own program, as its lock names it — and the layout goes
    /// with it through `windows.json` (W12). A button, never by itself: on
    /// Wayland a window started anew loses its place (DM13–DM20). A
    /// window that cannot start says so and stays: quitting would leave the
    /// person with no window at all.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        let molf_platform::running::Daemon::Running { exe: Some(exe), .. } =
            molf_platform::running::daemon(self.dirs())
        else {
            tracing::warn!("not reopened: no daemon's record names its program");
            return self.tell(molf_core::activity::Kind::Failure, crate::t!("window-reopen-missing"), cx);
        };
        let window = exe.with_file_name(format!("molf{}", std::env::consts::EXE_SUFFIX));
        if !window.is_file() {
            tracing::warn!(path = %window.display(), "not reopened: no window beside the daemon");
            return self.tell(molf_core::activity::Kind::Failure, crate::t!("window-reopen-missing"), cx);
        }
        // Written down before the next window reads it.
        self.save(cx);
        self.flush();
        let started =
            std::process::Command::new(&window).args(self.dirs().as_args()).stdin(std::process::Stdio::null()).spawn();
        match started {
            Ok(_) => self.quit(cx),
            Err(error) => {
                tracing::warn!(path = %window.display(), "not reopened: {error}");
                self.tell(
                    molf_core::activity::Kind::Failure,
                    crate::t!("window-reopen-failed", reason = error.to_string()),
                    cx,
                );
            }
        }
    }
}

/// "Disconnect a host…": another host out of the window (D211).
pub(crate) fn disconnect_picker(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let choices = {
        let shell = crate::gui::shell::shell(cx);
        let shell = shell.read(cx);
        let sessions = shell.sessions();
        shell
            .hosts()
            .into_iter()
            .filter(|c| *c != crate::gui::table::LOCAL)
            .map(|c| crate::gui::picker::Choice {
                label: shell.host_name(c),
                detail: Some(if shell.connected_to(c) {
                    let count = sessions.iter().filter(|(k, _)| k.host == c).count();
                    crate::t!("host-sessions-count", count = count)
                } else {
                    shell.status(c).word
                }),
                value: c.to_string(),
            })
            .collect()
    };
    crate::gui::picker::open(
        choices,
        crate::t!("host-disconnect-placeholder"),
        crate::t!("host-disconnect-none"),
        |value, cx| {
            let Ok(host) = value.parse() else { return };
            crate::gui::shell::later(cx, move |shell, cx| shell.remove_host(host, cx))
        },
        window,
        cx,
    );
}
