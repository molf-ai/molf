//! What the settings window asks of the shell (C13): which host its
//! Daemon pages are about, that daemon's `daemon.json`, its restart.

use gpui_kit::{AnyWindowHandle, Context, Entity};
use molf_proto::{Call, CallResult, Condition, DaemonSettingsState, SettingEdit};
use molf_settings::{DaemonSettings, gui::Sound};

use crate::{
    gui::{
        notify,
        settings::SettingsView,
        shell::Shell,
        table::{HostId, Key, LOCAL},
    },
    t,
};

/// `daemon.json`, typed.
pub struct DaemonView {
    pub settings: DaemonSettings,
}

impl Shell {
    /// The host the settings window's Daemon pages are about.
    pub fn settings_host(&self) -> HostId {
        self.settings_host
    }

    /// The Daemon pages turn to `host`, and ask its daemon for its
    /// `daemon.json` if they have not yet on this connection.
    pub fn set_settings_host(&mut self, host: HostId, cx: &mut Context<Self>) {
        if !self.links.contains_key(&host) || self.settings_host == host {
            return;
        }
        self.settings_host = host;
        if self.settings_window.is_some() {
            self.ask_daemon_settings();
        }
        cx.notify();
    }

    pub fn settings_window(&self) -> Option<(AnyWindowHandle, Entity<SettingsView>)> {
        self.settings_window.clone()
    }

    pub(in crate::gui) fn set_settings_window(&mut self, window: Option<(AnyWindowHandle, Entity<SettingsView>)>) {
        self.settings_window = window;
    }

    /// A settings page of a daemon that is not connected, in words that
    /// name its host when there are several (D258).
    pub fn daemon_away(&self, host: HostId) -> String {
        match self.daemon_named(host) {
            Some(name) => t!("settings-daemon-away-on", host = name.as_str()),
            None => t!("settings-daemon-away"),
        }
    }

    /// What a host's daemon says is so (D330), as it said it.
    pub fn daemon_conditions_of(&self, host: HostId) -> &[Condition] {
        &self.link(host).conditions
    }

    /// `daemon.json` as the daemon said it; `None` before it has, or without
    /// a daemon.
    pub fn daemon_settings_of(&self, host: HostId) -> Option<&DaemonView> {
        self.link(host).daemon_settings.as_ref()
    }

    pub fn daemon_settings_revision_of(&self, host: HostId) -> u64 {
        self.link(host).daemon_settings_revision
    }

    /// Once per connection: the answer, and every change after it.
    pub fn ask_daemon_settings(&mut self) {
        self.ask_daemon_settings_of(self.settings_host);
    }

    /// [`ask_daemon_settings`](Self::ask_daemon_settings) of a given host.
    pub fn ask_daemon_settings_of(&mut self, host: HostId) {
        if !self.connected_to(host) || self.link(host).settings_asked {
            return;
        }
        self.link_mut(host).settings_asked = true;
        self.request(host, Call::SubscribeDaemonSettings, move |shell, result, cx| match result {
            CallResult::DaemonSettings(state) => shell.take_daemon_settings(host, state, cx),
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {}
        });
    }

    pub(in crate::gui) fn take_daemon_settings(
        &mut self,
        host: HostId,
        state: DaemonSettingsState,
        cx: &mut Context<Self>,
    ) {
        match serde_json::from_value::<DaemonSettings>(state.values) {
            Ok(settings) => {
                let link = self.link_mut(host);
                link.daemon_settings = Some(DaemonView { settings });
                link.daemon_settings_revision += 1;
            }
            // One build with the daemon (D99): a shape this side cannot read
            // is a defect, said in the log rather than to the person.
            Err(error) => tracing::error!("daemon.json values unreadable: {error}"),
        }
        cx.notify();
    }

    /// Changes of `daemon.json`, written by the daemon (C13). A refusal is
    /// said; what is on screen follows the daemon's word either way.
    pub fn edit_daemon(&mut self, edits: Vec<SettingEdit>, cx: &mut Context<Self>) {
        self.edit_daemon_on(self.settings_host, edits, cx)
    }

    /// [`edit_daemon`](Self::edit_daemon) of a given host's file: a
    /// condition's remedy acts on the host the condition came from.
    pub fn edit_daemon_on(&mut self, host: HostId, edits: Vec<SettingEdit>, cx: &mut Context<Self>) {
        if !self.connected_to(host) {
            return self.tell(molf_core::activity::Kind::Failure, self.daemon_away(host), cx);
        }
        self.request(host, Call::EditDaemonSettings { edits }, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.tell(
                    molf_core::activity::Kind::Failure,
                    t!("settings-not-saved", reason = crate::errors::describe(&error)),
                    cx,
                );
            }
        });
    }

    /// Asks this machine's daemon to have the system open the keyring
    /// (D330). The keyring's own window answers; a refusal is said here.
    pub fn unlock_keyring(&mut self, cx: &mut Context<Self>) {
        if !self.connected_to(LOCAL) {
            return self.tell(molf_core::activity::Kind::Failure, self.daemon_away(LOCAL), cx);
        }
        self.request(LOCAL, Call::UnlockKeyring, |shell, result, cx| {
            let CallResult::Error(error) = result else { return };
            let said = match error.keyring_failure() {
                // The person closed the keyring's window: that was their
                // answer, and there is nothing to tell them.
                Some(molf_proto::KeyringFailure::Dismissed) => return,
                Some(molf_proto::KeyringFailure::NoKeyring) => t!("keyring-unlock-no-keyring"),
                Some(molf_proto::KeyringFailure::StillLocked) => t!("keyring-unlock-still-locked"),
                Some(molf_proto::KeyringFailure::Failed { message }) => {
                    t!("keyring-unlock-failed", detail = message.as_str())
                }
                None => t!("keyring-not-unlocked", reason = crate::errors::describe(&error)),
            };
            shell.tell(molf_core::activity::Kind::Failure, said, cx);
        });
    }

    /// "Send test notification": one note now, the way a waiting agent's
    /// would come, with the sound the settings give it. Without a desktop
    /// to show it the settings window says so (D157: a toast where the
    /// person acted, which a toast finds).
    pub fn test_notification(&mut self, cx: &mut Context<Self>) {
        let note = notify::Note {
            title: t!("notify-test-title"),
            body: t!("notify-test-body"),
            quiet: self.settings().agent.sound == Sound::Never,
        };
        let Some(desktop) = &self.desktop else {
            return self.tell(molf_core::activity::Kind::Note, t!("notify-unavailable"), cx);
        };
        desktop.show(TEST_NOTE, note, cx);
        #[cfg(target_os = "macos")]
        {
            let (answer, answered) = futures::channel::oneshot::channel();
            notify::allowed(move |allowed| {
                let _ = answer.send(allowed);
            });
            cx.spawn(async move |this, cx| {
                if answered.await == Ok(false) {
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        shell.tell(molf_core::activity::Kind::Action, t!("notify-denied"), cx)
                    });
                }
            })
            .detach();
        }
    }
}

/// The session the test notification is shown for: none has this number,
/// so a click on it opens nothing.
const TEST_NOTE: Key = Key::new(HostId::MAX, u64::MAX);
