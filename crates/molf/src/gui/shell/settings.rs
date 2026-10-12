//! What the settings window asks of the shell (C13): which computer its
//! Daemon pages are about, that daemon's `daemon.json`, its restart.

use gpui_kit::{AnyWindowHandle, Context, Entity};
use molf_proto::{Call, CallResult, DaemonProblem, DaemonSettingsState, SettingEdit};
use molf_settings::{DaemonSettings, gui::Sound};

use crate::{
    gui::{
        notify,
        settings::SettingsView,
        shell::Shell,
        table::{Computer, HERE, Key, key},
    },
    t,
};

/// `daemon.json`, typed.
pub struct DaemonView {
    pub settings: DaemonSettings,
}

impl Shell {
    /// The computer the settings window's Daemon pages are about.
    pub fn settings_computer(&self) -> Computer {
        self.settings_computer
    }

    /// The Daemon pages turn to `computer`, and ask its daemon for its
    /// `daemon.json` if they have not yet on this connection.
    pub fn set_settings_computer(&mut self, computer: Computer, cx: &mut Context<Self>) {
        if !self.lines.contains_key(&computer) || self.settings_computer == computer {
            return;
        }
        self.settings_computer = computer;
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

    /// A settings page of a daemon that is not on the line, in words that
    /// name its computer when there are several (D258).
    pub fn daemon_away(&self, computer: Computer) -> String {
        match self.daemon_named(computer) {
            Some(name) => t!("settings-daemon-away-on", computer = name.as_str()),
            None => t!("settings-daemon-away"),
        }
    }

    /// What a computer's daemon says is wrong with its files.
    pub fn daemon_problems_of(&self, computer: Computer) -> &[DaemonProblem] {
        &self.line(computer).problems
    }

    /// `daemon.json` as the daemon said it; `None` before it has, or without
    /// a daemon.
    pub fn daemon_settings_of(&self, computer: Computer) -> Option<&DaemonView> {
        self.line(computer).daemon_settings.as_ref()
    }

    pub fn daemon_settings_revision_of(&self, computer: Computer) -> u64 {
        self.line(computer).daemon_settings_revision
    }

    /// Once per connection: the answer, and every change after it.
    pub fn ask_daemon_settings(&mut self) {
        let computer = self.settings_computer;
        if !self.connected_to(computer) || self.line(computer).settings_asked {
            return;
        }
        self.line_mut(computer).settings_asked = true;
        self.request(computer, Call::SubscribeDaemonSettings, move |shell, result, cx| match result {
            CallResult::DaemonSettings(state) => shell.take_daemon_settings(computer, state, cx),
            CallResult::Error(error) => shell.fail(computer, &error, cx),
            _ => {}
        });
    }

    pub(in crate::gui) fn take_daemon_settings(
        &mut self,
        computer: Computer,
        state: DaemonSettingsState,
        cx: &mut Context<Self>,
    ) {
        match serde_json::from_value::<DaemonSettings>(state.values) {
            Ok(settings) => {
                let line = self.line_mut(computer);
                line.daemon_settings = Some(DaemonView { settings });
                line.daemon_settings_revision += 1;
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
        if !self.connected_to(self.settings_computer) {
            return self.notice(self.daemon_away(self.settings_computer), cx);
        }
        self.request(self.settings_computer, Call::EditDaemonSettings { edits }, |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.notice(t!("settings-not-saved", reason = crate::errors::describe(&error)), cx);
            }
        });
    }

    /// "Send test notification": one note now, the way an agent's would
    /// come, with the sound the settings say.
    pub fn test_notification(&mut self, cx: &mut Context<Self>) {
        let note = notify::Note {
            title: t!("notify-test-title"),
            status: t!("notify-test-body"),
            folder: self.home_of(HERE).map(|_| "~".to_string()).unwrap_or_default(),
            quiet: self.settings().agent.sound == Sound::None,
        };
        if let Some(desktop) = &self.desktop {
            desktop.show(TEST_NOTE, note);
            return;
        }
        let Some((handle, _)) = self.settings_window.clone() else { return };
        let _ = handle.update(cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            let note = gpui_kit::component::notification::Notification::info(note.body())
                .title(note.title)
                .in_app_and_system();
            window.push_notification(note, cx);
        });
    }

    /// "Restart the daemon": it stops with every session, and this window
    /// starts the next one rather than leaving with it (C13).
    pub fn restart_daemon(&mut self, cx: &mut Context<Self>) {
        let computer = self.settings_computer;
        if !self.connected_to(computer) {
            return;
        }
        self.drive(computer, molf_core::line::Event::Restart, cx);
        self.save(cx);
        self.flush();
        self.request(computer, Call::Shutdown, |_, _, _| {});
    }

    /// "Stop every session" of the settings window's computer: each one, by
    /// the process on the row now.
    pub fn stop_all(&mut self, cx: &mut Context<Self>) {
        let computer = self.settings_computer;
        let all: Vec<(Key, u32)> =
            self.sessions_of(computer).iter().map(|s| (key(computer, s.id), s.incarnation)).collect();
        for (session, incarnation) in all {
            self.stop_incarnation(session, incarnation, cx);
        }
    }
}

/// The session the test notification is shown for: none has this number,
/// so a click on it opens nothing.
const TEST_NOTE: Key = Key::new(Computer::MAX, u64::MAX);
