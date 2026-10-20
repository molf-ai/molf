//! What the settings window asks of the shell (C13): which host its
//! Daemon pages are about, that daemon's `daemon.json`, its restart.

use gpui_kit::{AnyWindowHandle, Context, Entity};
use molf_proto::{Call, CallResult, DaemonProblem, DaemonSettingsState, SettingEdit};
use molf_settings::{DaemonSettings, gui::Sound};

use crate::{
    gui::{
        notify,
        settings::SettingsView,
        shell::Shell,
        table::{HostId, Key, LOCAL, key},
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

    /// What a host's daemon says is wrong with its files.
    pub fn daemon_problems_of(&self, host: HostId) -> &[DaemonProblem] {
        &self.link(host).problems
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
        let host = self.settings_host;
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
        if !self.connected_to(self.settings_host) {
            return self.notice(self.daemon_away(self.settings_host), cx);
        }
        self.request(self.settings_host, Call::EditDaemonSettings { edits }, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.notice(t!("settings-not-saved", reason = crate::errors::describe(&error)), cx);
            }
        });
    }

    /// "Send test notification": one note now, the way a waiting agent's
    /// would come, with the sound the settings give it. Without a desktop
    /// to show it the settings window says so (D157: a toast where the
    /// person acted).
    pub fn test_notification(&mut self, cx: &mut Context<Self>) {
        let note = notify::Note {
            title: t!("notify-test-title"),
            status: t!("notify-test-body"),
            detail: self.home_of(LOCAL).map(|_| "~".to_string()).unwrap_or_default(),
            quiet: self.settings().agent.sound == Sound::Never,
        };
        let Some(desktop) = &self.desktop else {
            return self.settings_toast(t!("notify-unavailable"), cx);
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
                    let _ = this.update(cx, |shell: &mut Shell, cx| shell.settings_toast(t!("notify-denied"), cx));
                }
            })
            .detach();
        }
    }

    /// A word in the settings window, where the person acted (D157).
    fn settings_toast(&self, text: String, cx: &mut Context<Self>) {
        let Some((handle, _)) = self.settings_window.clone() else { return };
        let _ = handle.update(cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.push_notification(gpui_kit::component::notification::Notification::info(text), cx);
        });
    }

    /// "Restart the daemon": it stops with every session, and this window
    /// starts the next one rather than leaving with it (C13).
    pub fn restart_daemon(&mut self, cx: &mut Context<Self>) {
        let host = self.settings_host;
        if !self.connected_to(host) {
            return;
        }
        self.drive(host, molf_core::link::Event::Restart, cx);
        self.save(cx);
        self.flush();
        self.request(host, Call::Shutdown, |_, _, _| {});
    }

    /// "Stop every session" of the settings window's host: each one, by
    /// the process on the row now.
    pub fn stop_all(&mut self, cx: &mut Context<Self>) {
        let host = self.settings_host;
        let all: Vec<(Key, u32)> = self.sessions_of(host).iter().map(|s| (key(host, s.id), s.incarnation)).collect();
        for (session, incarnation) in all {
            self.stop_incarnation(session, incarnation, cx);
        }
    }
}

/// The session the test notification is shown for: none has this number,
/// so a click on it opens nothing.
const TEST_NOTE: Key = Key::new(HostId::MAX, u64::MAX);
