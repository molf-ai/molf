//! What the settings window asks of the shell (C13): which host its
//! Daemon pages are about, that daemon's `daemon.json`, its restart.

use gpui_kit::{AnyWindowHandle, Context, Entity};
use molf_core::attention::Ask;
use molf_proto::{Call, CallResult, DaemonProblem, DaemonSettingsState, SettingEdit};
use molf_settings::{DaemonSettings, Edit, Source, gui::Sound};

use crate::{
    gui::{
        notify,
        settings::SettingsView,
        shell::Shell,
        sound,
        table::{HostId, Key, LOCAL, key},
    },
    t,
};

/// `daemon.json`, typed.
pub struct DaemonView {
    pub settings: DaemonSettings,
    /// The keys the file sets: an edit of `tray` goes into whichever
    /// spelling the file has (D413).
    pub overridden: Vec<String>,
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
                link.daemon_settings = Some(DaemonView { settings, overridden: state.overridden });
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

    /// "Send test notification": one note now, the way an agent's finished
    /// turn would come, with its sound — at once, whatever played a moment
    /// ago.
    pub fn test_notification(&mut self, cx: &mut Context<Self>) {
        let agent = &self.settings().agent;
        let (sound, volume) = (agent.sounds.done.clone(), agent.volume.get());
        let sounds = self.sounds.play(&sound, volume);
        let note = notify::Note {
            title: t!("notify-test-title"),
            status: t!("notify-test-body"),
            folder: self.home_of(LOCAL).map(|_| "~".to_string()).unwrap_or_default(),
            quiet: !sounds,
        };
        if let Some(desktop) = &self.desktop {
            desktop.show(TEST_NOTE, note, cx);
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

    /// The system's sounds by name, read now (D380).
    pub fn sound_names(&self) -> Vec<String> {
        self.sounds.names()
    }

    /// The ▶ beside a sound: `ask`'s sound as chosen, at the volume chosen.
    pub fn preview_sound(&mut self, ask: Ask) {
        let agent = &self.settings().agent;
        let (sound, volume) = (sound::chosen(&agent.sounds, ask).clone(), agent.volume.get());
        self.sounds.play(&sound, volume);
    }

    /// `ask`'s sound into `settings.json`; `None` takes the key out, and
    /// the default plays again. The one sound of before (D381) leaves the
    /// file with this write, and the other note keeps what it read as.
    pub fn set_sound(&mut self, ask: Ask, sound: Option<Sound>, cx: &mut Context<Self>) {
        let (key, other, other_key) = match ask {
            Ask::Done => ("done", Ask::Waiting, "waiting"),
            Ask::Waiting => ("waiting", Ask::Done, "done"),
        };
        let mut edits = vec![Edit::remove(&["agent", "sound"])];
        edits.push(match sound {
            Some(sound) => Edit::set(&["agent", "sounds", key], sound),
            None => Edit::remove(&["agent", "sounds", key]),
        });
        let snapshot = self.config.settings.snapshot();
        if snapshot.source_of(&format!("agent.sounds.{other_key}")) == Source::User {
            let kept = sound::chosen(&self.settings().agent.sounds, other).clone();
            edits.push(Edit::set_if_absent(&["agent", "sounds", other_key], kept));
        }
        self.edit_settings(edits, cx);
    }

    /// The slider let go: the volume, in hundredths, into `settings.json`
    /// — as an `f64`, which is written `0.2`, where the `f32` would be
    /// written `0.20000000298023224`.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        let volume = (f64::from(volume.clamp(0.0, 1.0)) * 100.0).round() / 100.0;
        self.edit_settings(vec![Edit::set(&["agent", "volume"], volume)], cx);
    }

    /// "Choose file…": the system's open panel, and the file it gives back
    /// as `ask`'s sound. A file that is no audio file — GPUI's panel off a
    /// Mac shows every file — is said, not written.
    pub fn choose_sound(&mut self, ask: Ask, cx: &mut Context<Self>) {
        let picked = sound::choose_file(t!("settings-sound-choose-message"), cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = picked.await else { return };
            let _ = this.update(cx, |shell, cx| {
                let text = path.display().to_string();
                match Sound::try_from(text) {
                    Ok(sound @ Sound::File(_)) => shell.set_sound(ask, Some(sound), cx),
                    _ => {
                        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                        shell.notice(t!("settings-sound-not-audio", file = name), cx);
                    }
                }
            });
        })
        .detach();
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
