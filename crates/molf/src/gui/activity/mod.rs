//! Everything the window tells a person beside a terminal's own content,
//! drawn from one list (D342, `molf_core::activity`): the button in the
//! top bar and its list (`view`), the toasts that pop out of it (`toast`),
//! the same entry beside a setting, on a host's page, in the window's empty
//! area — each by one row component in three sizes (`row`). What an entry
//! says is worded in one place (`words`); what its buttons do is carried
//! out in one place ([`carry_out`]).
//!
//! The shell feeds the list: a host's link, a daemon's conditions and the
//! window's own files are sources it recomputes whenever they may have
//! moved ([`Shell::sync_activity`]) — each source replaces its set, so a
//! call too many changes nothing; a task, a refusal, a dictation put their
//! entries as they happen.

pub mod row;
pub mod toast;
pub mod view;
pub mod words;

use gpui_kit::{App, Context};
use molf_core::activity::{self as core, Act, ConfigFile, Kind, Life, Scope, What};
use molf_proto::{CallError, Remedy};

use crate::gui::{
    shell::{self, Shell, config::FileToOpen},
    table::{HostId, Key, LOCAL},
};

pub type Entry = core::Entry<Key>;
pub type Source = core::Source<Key>;
pub type Activity = core::Activity<Key>;

impl Shell {
    pub fn activity(&self) -> &Activity {
        &self.activity
    }

    /// An entry of a source in place of what it had; a toast pops up if
    /// it is one to pop up.
    pub fn put(&mut self, entry: Entry, cx: &mut Context<Self>) {
        #[cfg(test)]
        if entry.cause == core::Cause::Person && matches!(entry.kind, Kind::Failure | Kind::Action) {
            self.said.push(words::of(self, &entry).spoken());
        }
        self.activity.put(entry);
        self.toast_soon(cx);
        cx.notify();
    }

    /// Something said once: a toast of its kind, never in the list.
    pub fn say(&mut self, entry: Entry, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.said.push(words::of(self, &entry).spoken());
        self.activity.say(entry);
        self.toast_soon(cx);
    }

    /// Words of the window's own catalogue, said once as `kind`.
    pub fn tell(&mut self, kind: Kind, text: String, cx: &mut Context<Self>) {
        let what = What::Words { title: None, text, place: None };
        self.say(Entry::brief(Scope::App, kind, what), cx);
    }

    /// A call to `host` was refused: said with the host's name when the
    /// window has several (D258), and logged with the daemon's own words —
    /// "That did not work." alone says neither what nor where (D217).
    pub fn fail(&mut self, host: HostId, error: &CallError, cx: &mut Context<Self>) {
        let name = self.far_name(host);
        tracing::warn!(host, name = name.as_deref().unwrap_or("here"), "refused: {error}");
        // Another host off the link has its own entry saying so; a toast on
        // top would say it twice.
        if name.is_some() && !self.connected_to(host) {
            return;
        }
        let named = self.daemon_named(host);
        let text = crate::errors::describe_on(error, named.as_deref());
        self.say(Entry::brief(Scope::Host(host), Kind::Failure, What::Words { title: None, text, place: None }), cx);
    }

    fn toast_soon(&mut self, cx: &mut Context<Self>) {
        if self.activity.has_toasts() {
            // Outside the shell's update: showing one updates a window.
            cx.defer(toast::show);
        }
    }

    /// The sources that are a function of something else — each host's link
    /// and daemon conditions, the window's own files — put in line with it.
    /// Called wherever one may have moved; each replaces its own set, so a
    /// call too many changes nothing.
    pub fn sync_activity(&mut self, cx: &mut Context<Self>) {
        let hosts: Vec<HostId> = self.links.keys().copied().collect();
        for &host in &hosts {
            let link = self.link(host);
            // A host tried from "Add a host" says how it went in its dialog.
            let mut entry = if link.core.trial() { None } else { core::of_link::<Key>(host, &link.core) };
            let conditions = core::of_conditions::<Key>(host, host == LOCAL, &link.conditions);
            if let Some(entry) = entry.as_mut().filter(|_| host == LOCAL) {
                entry.acts.extend(self.extra_acts_here(entry));
            }
            self.activity.set(&Source::Link(host), entry.into_iter().collect());
            self.activity.set(&Source::Conditions(host), conditions);
        }
        let config = crate::gui::problems::config_entries(self.config_problems());
        for file in [ConfigFile::Settings, ConfigFile::Keymap] {
            let mine = config.iter().filter(|entry| entry.source == Source::Config(file)).cloned().collect();
            self.activity.set(&Source::Config(file), mine);
        }
        // A host no longer in the window takes what was about it.
        let gone: Vec<HostId> = self
            .activity
            .all()
            .iter()
            .filter_map(|entry| entry.scope.host())
            .filter(|host| !self.links.contains_key(host))
            .collect();
        for host in gone {
            self.activity.forget_host(&host);
        }
        self.toast_soon(cx);
    }

    /// What this machine's standing offers beyond the core's one action:
    /// the log of a daemon that did not come up, the way past the keyring's
    /// password window it waits at (D337).
    fn extra_acts_here(&self, entry: &Entry) -> Vec<Act> {
        use molf_core::status::Reason;
        match entry.what {
            What::Host(Reason::Failed) => vec![Act::OpenLog],
            What::Host(Reason::Connecting) if self.keyring_waiting() => vec![Act::ContinueWithoutHistory],
            _ => Vec::new(),
        }
    }

    /// An entry closed by its cross, or by the act that settles it.
    pub fn dismiss(&mut self, source: &Source, cx: &mut Context<Self>) {
        self.activity.clear(source);
        cx.notify();
    }
}

/// What a button of an entry does: one place, for every place that shows
/// the entry — the list, a toast, a setting's line, a host's page.
pub fn carry_out(entry: &Entry, act: Act, cx: &mut App) {
    let (source, scope) = (entry.source.clone(), entry.scope.clone());
    let host = scope.host().unwrap_or(LOCAL);
    let what = entry.what.clone();
    let about = entry.about.clone();
    match act {
        Act::Link(action) => shell::later(cx, move |shell, cx| shell.act_on(host, action, cx)),
        Act::Retry => shell::later(cx, move |shell, cx| shell.retry_entry(&source, &scope, cx)),
        Act::Cancel => shell::later(cx, move |shell, cx| shell.cancel_entry(&source, &scope, cx)),
        Act::Dismiss => shell::later(cx, move |shell, cx| shell.dismiss_entry(&source, &scope, cx)),
        Act::OpenFile(file) => {
            let file = match file {
                ConfigFile::Settings => FileToOpen::Settings,
                ConfigFile::Keymap => FileToOpen::Keymap,
                ConfigFile::Daemon => FileToOpen::Daemon(host),
                // The layout is the window's to write; a person has no
                // business in it but to delete it, which a file manager does.
                ConfigFile::Layout => return,
            };
            shell::later(cx, move |shell, cx| {
                let window = shell.active_window();
                shell.open_config_file(file, window, cx);
            })
        }
        Act::OpenSettings => {
            let section = match what {
                What::Voice(core::Voice::NoMicrophone) => crate::gui::settings::Section::Microphone,
                _ => crate::gui::settings::Section::Dictation,
            };
            crate::gui::settings::open_on(Some(section), None, cx);
        }
        Act::OpenLog => shell::later(cx, |shell, cx| {
            let log = shell.dirs().daemon_log();
            cx.open_with_system(&log);
        }),
        Act::ContinueWithoutHistory => shell::later(cx, |shell, _| shell.skip_keyring_wait()),
        Act::Remedy(remedy) => match remedy {
            Remedy::OpenFile => shell::later(cx, move |shell, cx| {
                let window = shell.active_window();
                shell.open_config_file(FileToOpen::Daemon(host), window, cx);
            }),
            Remedy::ShowSetting => {
                if let Some(about) = about {
                    crate::gui::settings::show(about, Some(host), cx);
                }
            }
            Remedy::Set { key, value, .. } => shell::later(cx, move |shell, cx| {
                shell.edit_daemon_on(host, vec![molf_proto::SettingEdit { path: key, value }], cx)
            }),
            // Never for another host: `of_conditions` leaves it out there.
            Remedy::UnlockKeyring | Remedy::CreateKeyring => shell::later(cx, |shell, cx| shell.unlock_keyring(cx)),
            Remedy::Dismiss => {
                if let What::Condition(kind) = what {
                    shell::later(cx, move |shell, cx| shell.call(host, molf_proto::Call::DismissCondition { kind }, cx))
                }
            }
        },
    }
}

impl Shell {
    /// Retry on an entry: the batch of files that did not arrive goes again.
    fn retry_entry(&mut self, source: &Source, scope: &Scope<Key>, cx: &mut Context<Self>) {
        if let (Source::Upload(batch), Scope::Session(key)) = (source, scope)
            && let Some((view, _)) = self.views.get(key)
        {
            let batch = *batch;
            view.update(cx, |view, cx| view.retry_batch(batch, cx));
        }
        self.activity.clear(source);
        cx.notify();
    }

    /// The cross on an entry: a batch that did not arrive is let go with
    /// it — kept for a Retry nobody can press now, a pasted picture would
    /// stay in memory for as long as the terminal.
    fn dismiss_entry(&mut self, source: &Source, scope: &Scope<Key>, cx: &mut Context<Self>) {
        if let (Source::Upload(batch), Scope::Session(key)) = (source, scope)
            && let Some((view, _)) = self.views.get(key)
        {
            let batch = *batch;
            view.update(cx, |view, _| view.forget_batch(batch));
        }
        self.dismiss(source, cx);
    }

    /// Cancel on an entry: a task stopped where it is.
    fn cancel_entry(&mut self, source: &Source, scope: &Scope<Key>, cx: &mut Context<Self>) {
        match (source, scope) {
            (Source::Upload(_), Scope::Session(key)) => {
                if let Some((view, _)) = self.views.get(key) {
                    view.update(cx, |view, cx| view.stop_sending(cx));
                }
            }
            (Source::Voice, _) => self.stop_dictation(cx),
            (Source::Link(host), _) => self.drive(*host, molf_core::link::window::Event::StopInstall, cx),
            _ => {}
        }
        cx.notify();
    }
}

/// Whether an entry stays until its cross: the list shows one.
pub fn closable(entry: &Entry) -> bool {
    entry.life == Life::UntilDismissed
}

/// The window's layout file in trouble (W12): what only the person can
/// settle, said while it is so — or, for a file set aside at the start,
/// until they have read it.
pub fn layout_entry(text: String, once: bool) -> Entry {
    let what = What::Words { title: None, text, place: None };
    let mut entry = Entry::new(Source::Config(ConfigFile::Layout), Scope::App, Kind::Action, what);
    if once {
        entry.life = Life::UntilDismissed;
    }
    entry
}

impl Shell {
    /// Whether `window` has `session` on screen: the selected tab of one of
    /// its groups, not merely one of its tabs.
    pub fn shows_session(&self, window: molf_layout::WindowId, session: Key) -> bool {
        crate::gui::window::top_bar::shows(self.model(), window, session)
    }
}
