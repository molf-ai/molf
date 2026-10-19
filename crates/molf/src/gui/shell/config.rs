//! `settings.json` and `keymap.json` (C1–C4): watched, applied, and edited
//! off the GPUI thread one write at a time; the theme, the zoom, and a
//! configuration file opened by the desktop or, on another machine, in its
//! editor.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::StreamExt as _;
use gpui_kit::{App, Context, component::ThemeMode};
use molf_layout::{Place, WindowId};
use molf_proto::Call;
use molf_settings::{ApplyError, DaemonSettings, Edit, GuiSettings, Problem, Store, gui::Mode};

use crate::{
    gui::{
        look::{self, TerminalLook},
        scale,
        shell::Shell,
        table::{HostId, LOCAL},
    },
    t,
};

/// Which way a zoom key moves `appearance.zoom` (D159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    In,
    Out,
    Reset,
}

/// The two files the window watches (C1).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigFile {
    Settings,
    Keymap,
}

/// A change of `keymap.json`: the file's text, `None` when there is none,
/// and the layers as loaded, into the new text.
pub type KeymapChange =
    Arc<dyn Fn(Option<&str>, &molf_keymap::Loaded) -> Result<String, molf_keymap::edit::EditError> + Send + Sync>;

/// `settings.json`, `keymap.json` and what is wrong with them (C1–C4).
pub(in crate::gui) struct Config {
    pub(in crate::gui) settings: Store<GuiSettings>,
    pub(in crate::gui) keymap: molf_keymap::Keymap,
    /// What is wrong in the two files right now, with its place (C3).
    /// Replaced on every read, not accumulated; put into words when shown,
    /// so a change of language reaches them too.
    pub(in crate::gui) problems: Vec<Problem>,
    pub(in crate::gui) _watch: Option<molf_settings::Watch>,
    /// Edits of `settings.json` being written off this thread (A5), and the
    /// ones that wait for them: one write at a time, in order.
    pub(in crate::gui) writing: Option<Vec<Edit>>,
    pub(in crate::gui) queued: Vec<Edit>,
    /// The zoom last asked for while its write is still out: a held key
    /// repeats faster than the file comes back, and each press must step
    /// from the one before it, not from what the store still says (D159).
    pub(in crate::gui) zoom_asked: Option<f32>,
}

impl Shell {
    pub fn settings(&self) -> &GuiSettings {
        self.config.settings.settings()
    }

    pub fn keymap(&self) -> &molf_keymap::Keymap {
        &self.config.keymap
    }

    pub fn config_problems(&self) -> &[Problem] {
        &self.config.problems
    }

    pub fn look(&self, cx: &App) -> TerminalLook {
        let settings = self.settings();
        let surfaces = look::Surfaces::new(&settings.window);
        look::terminal_look(&settings.terminal, settings.appearance.zoom.get(), surfaces, cx)
    }

    /// One watch of the directory, not of the inodes: an editor that saves
    /// through a rename is still seen, and a deleted file is the defaults.
    /// It starts from the revisions the two files were read at, so a save in
    /// between arrives as a change like any other.
    pub(in crate::gui) fn watch_config(&mut self, cx: &mut Context<Self>) {
        let (sender, mut events) = futures::channel::mpsc::unbounded();
        let files = vec![
            (ConfigFile::Settings, self.dirs.settings_file(), self.config.settings.snapshot().revision),
            (ConfigFile::Keymap, self.dirs.keymap_file(), self.config.keymap.revision()),
        ];
        let started = molf_settings::Watch::start(files, molf_settings::watch::DEBOUNCE, move |file, content| {
            let _ = sender.unbounded_send((file, content));
        });
        match started {
            Ok(watch) => self.config._watch = Some(watch),
            Err(error) => tracing::warn!("settings are not watched: {error}"),
        }
        cx.spawn(async move |this, cx| {
            while let Some((file, content)) = events.next().await {
                let changed = this.update(cx, |shell: &mut Shell, cx| {
                    let changed = match file {
                        ConfigFile::Settings => shell.config.settings.ingest(content),
                        ConfigFile::Keymap => shell.config.keymap.ingest(content),
                    };
                    if changed {
                        shell.apply_config(file == ConfigFile::Settings, cx);
                    }
                });
                if changed.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Keys, theme, fonts and language from what the files say now. A broken
    /// file keeps its last good values (C3); the problem is shown with its
    /// place.
    pub(in crate::gui) fn apply_config(&mut self, appearance_changed: bool, cx: &mut Context<Self>) {
        let config = &mut self.config;
        let refused = molf_keymap::install(cx, config.keymap.loaded());
        config.problems = config
            .settings
            .snapshot()
            .problems
            .iter()
            .chain(&config.keymap.loaded().problems)
            .cloned()
            .chain(refused)
            .collect();
        if appearance_changed {
            crate::i18n::select(&self.settings().appearance.language);
            self.apply_appearance(cx);
        }
        self.follow_hosts(cx);
        // `ports.auto` turned on or off (D447).
        self.follow_auto_forward(cx);
        // Projects added or taken out (S13); nothing asked when they stayed.
        self.ask_conversations(None, false, cx);
        self.ask_worktrees(None, false, cx);
        // A mark that is an image, fetched once (D393).
        self.fetch_images(cx);
        self.sort_spaces(cx);

        // A project renamed is a name in the tray (D411).
        self.share_with_tray(cx);
        cx.notify();
    }

    /// The theme for the mode the desktop is in now, and its colours into
    /// every terminal (T11): each screen is painted here, in this window's
    /// theme, whatever another window watching it shows.
    pub fn apply_appearance(&mut self, cx: &mut Context<Self>) {
        let appearance = cx.window_appearance();
        crate::gui::themes::apply(&self.settings().appearance, appearance, cx);
        // A write of any key brings the whole appearance back: an open
        // preview goes back over it (D442).
        crate::gui::theme_picker::keep_preview(cx);
        self.refresh_theme(cx);
    }

    /// A preview already installed the global theme. Repaint the existing
    /// terminal entities without re-reading settings or loading fonts.
    pub(in crate::gui) fn refresh_theme(&mut self, cx: &mut Context<Self>) {
        let look = self.look(cx);
        for (view, _) in self.views.values() {
            view.update(cx, |view, cx| view.set_look(look.clone(), cx));
        }
        let hosts: Vec<_> = self.links.keys().copied().filter(|&host| self.connected_to(host)).collect();
        for host in hosts {
            self.send_theme(host, cx);
        }
        cx.refresh_windows();
    }

    /// This window's theme to a daemon (T11): what a program in a session
    /// typed into from here is told its colours are when it asks. Nothing
    /// there is drawn with it.
    pub(in crate::gui) fn send_theme(&mut self, host: HostId, cx: &App) {
        let theme = self.look(cx).colors.theme();
        self.request(host, Call::SetTheme(theme), |_, _, _| {});
    }

    /// Choosing a theme is an edit of `settings.json` like any other (C12):
    /// written through the syntax tree, so the person's comments stay; the
    /// mode follows, so the chosen theme is the one shown.
    pub fn select_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((_, mode)) = crate::gui::themes::available(cx).into_iter().find(|(n, _)| n.as_ref() == name) else {
            return;
        };
        let (key, mode) = if mode.is_dark() { ("dark", Mode::Dark) } else { ("light", Mode::Light) };
        self.edit_settings(vec![Edit::set(&["appearance", key], name), Edit::set(&["appearance", "mode"], mode)], cx);
    }

    /// One slot, from its row in Settings (D442): the mode is the person's
    /// and stays as it is, as with the list that row used to open.
    pub fn set_theme(&mut self, mode: ThemeMode, name: &str, cx: &mut Context<Self>) {
        let key = if mode.is_dark() { "dark" } else { "light" };
        self.edit_settings(vec![Edit::set(&["appearance", key], name)], cx);
    }

    pub fn select_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.edit_settings(vec![Edit::set(&["appearance", "mode"], mode)], cx);
    }

    /// An edit of `settings.json` like the theme (C12), not a state of the
    /// window: the value survives a restart, reaches every window through
    /// the watch, and the settings window shows it (D159). Reset removes the
    /// key, so the file says nothing about a zoom nobody chose.
    pub fn zoom(&mut self, step: Zoom, cx: &mut Context<Self>) {
        let current = self.config.zoom_asked.unwrap_or_else(|| self.settings().appearance.zoom.get());
        let (next, edit) = match step {
            Zoom::In => {
                let next = scale::zoom_in(current);
                (next, Edit::set(&["appearance", "zoom"], next))
            }
            Zoom::Out => {
                let next = scale::zoom_out(current);
                (next, Edit::set(&["appearance", "zoom"], next))
            }
            Zoom::Reset => (1.0, Edit::remove(&["appearance", "zoom"])),
        };
        self.config.zoom_asked = Some(next);
        self.edit_settings(vec![edit], cx);
    }

    /// Written off this thread (A5), one write at a time: edits made while
    /// one is out go into the next, against what that one left.
    pub fn edit_settings(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) {
        self.config.queued.extend(edits);
        if self.config.writing.is_none() {
            self.write_settings(false, cx);
        }
    }

    fn write_settings(&mut self, retry: bool, cx: &mut Context<Self>) {
        let edits = match (retry, self.config.writing.take()) {
            (true, Some(edits)) => edits,
            _ => std::mem::take(&mut self.config.queued),
        };
        if edits.is_empty() {
            return;
        }
        let job = self.config.settings.edit(self.config.settings.snapshot().revision, edits.clone());
        self.config.writing = Some(edits);
        let written = cx.background_executor().spawn(async move { job.run() });
        cx.spawn(async move |this, cx| {
            let written = written.await;
            let _ = this.update(cx, |shell, cx| {
                match shell.config.settings.settle(written).map(|_| ()) {
                    // Tried once more: a save — ours a moment ago, or an
                    // editor's — that the watch has not delivered yet makes
                    // the first attempt a conflict. The store has taken the
                    // new content in by now, and these edits set values
                    // outright, so they mean the same against it.
                    Err(ApplyError::Conflict(_)) if !retry => return shell.write_settings(true, cx),
                    // Not saved is never shown as saved: what the window
                    // wrote of its hosts is not expected any more.
                    Err(error) => {
                        shell.notice(crate::gui::problems::not_saved(&error), cx);
                        shell.drive_hosts(molf_core::hosts::Event::WriteFailed, cx);
                        if shell
                            .config
                            .writing
                            .as_ref()
                            .is_some_and(|edits| edits.iter().any(|edit| edit.path() == ["agent", "volume"]))
                            && let Some((_, view)) = shell.settings_window()
                        {
                            cx.defer(move |cx| view.update(cx, |view, cx| view.reset_volume(cx)));
                        }
                    }
                    Ok(()) => {}
                }
                shell.config.writing = None;
                if shell.config.queued.is_empty() {
                    shell.config.zoom_asked = None;
                }
                // Even a refused edit may have brought the store up to date.
                shell.apply_config(true, cx);
                shell.write_settings(false, cx);
            });
        })
        .detach();
    }

    /// A change of `keymap.json` from the settings window (C13): `change`
    /// makes the new text from the file as it is and the layers as loaded.
    /// Off this thread (A5), against the revision the keymap was read at; a
    /// save the watch has not delivered yet is taken in and the change made
    /// again over it, once.
    pub fn edit_keymap(&mut self, change: KeymapChange, cx: &mut Context<Self>) {
        self.write_keymap(change, false, cx);
    }

    fn write_keymap(&mut self, change: KeymapChange, retry: bool, cx: &mut Context<Self>) {
        let path = self.config.keymap.path().to_path_buf();
        let expected = self.config.keymap.revision();
        let loaded = self.config.keymap.loaded().clone();
        let job = change.clone();
        let written = cx
            .background_executor()
            .spawn(async move { molf_settings::replace(&path, expected, |current| job(current, &loaded)) });
        cx.spawn(async move |this, cx| {
            let written = written.await;
            let _ = this.update(cx, |shell, cx| match written {
                Ok(content) => {
                    if shell.config.keymap.ingest(content) {
                        shell.apply_config(false, cx);
                    }
                }
                Err(molf_settings::ReplaceError::Conflict(content)) => {
                    if shell.config.keymap.ingest(content) {
                        shell.apply_config(false, cx);
                    }
                    if !retry {
                        shell.write_keymap(change, true, cx);
                    }
                }
                Err(molf_settings::ReplaceError::Rejected(error)) => {
                    let reason = match error {
                        molf_keymap::edit::EditError::Syntax(detail) => t!("settings-keymap-broken", detail = detail),
                        molf_keymap::edit::EditError::NotAKeymap => t!("settings-keymap-not-a-keymap"),
                    };
                    shell.notice(t!("settings-not-saved", reason = reason), cx);
                }
                Err(molf_settings::ReplaceError::Io(error)) => {
                    shell.notice(t!("settings-not-saved", reason = error.to_string()), cx)
                }
            });
        })
        .detach();
    }

    /// `settings::OpenFile` and the two others (C5). A file on this machine
    /// goes to the desktop's handler — `xdg-open`, `open`, `ShellExecute` —
    /// on every system alike, so which program edits JSON is the person's
    /// choice made once, for every app. A file on another machine is out of
    /// that handler's reach; only a session there can open it, in that
    /// machine's own editor: the window's `$EDITOR` names a program here,
    /// which may not exist there.
    pub fn open_config_file(&mut self, file: FileToOpen, window: WindowId, cx: &mut Context<Self>) {
        let (host, path, new) = match file {
            FileToOpen::Settings => (LOCAL, self.dirs().settings_file(), molf_settings::new_file::<GuiSettings>()),
            FileToOpen::Keymap => (LOCAL, self.dirs().keymap_file(), molf_keymap::edit::NEW_FILE.to_string()),
            FileToOpen::Daemon(host) => (
                host,
                self.machine_of(host).daemon_file.as_path().to_path_buf(),
                molf_settings::new_file::<DaemonSettings>(),
            ),
        };
        // The tab in front named a host taken out since.
        let Some(link) = self.links.get(&host) else { return };
        if link.reach.is_local() {
            if let Err(error) = make_if_absent(&path, &new) {
                tracing::warn!(path = %path.display(), "config file not created: {error}");
            }
            return cx.open_with_system(&path);
        }
        if self.layout.model().window(window).is_none() {
            return;
        }
        let folder = path.parent().map(PathBuf::from).unwrap_or_else(|| self.home_or_root(host));
        // Another host is Unix: Windows is not one yet (spec/windows.md).
        let command = format!("${{VISUAL:-${{EDITOR:-vi}}}} {}", shell_quote(&path.display().to_string()));
        let program = (Some("/bin/sh".into()), vec!["-c".into(), command]);
        self.spawn(host, folder, program, Place::Window(window), cx);
    }
}

/// A configuration file the person may open (C5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileToOpen {
    Settings,
    Keymap,
    /// `daemon.json` of this host's daemon, on that host's machine.
    Daemon(HostId),
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// A handler opens only what exists: an absent file is made the way an edit
/// in the interface would make it. One that is there — even empty — is the
/// person's and is never written over.
fn make_if_absent(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => std::io::Write::write_all(&mut file, text.as_bytes()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_file_is_made_and_a_present_one_is_left() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("molf/settings.json");
        make_if_absent(&path, "{}\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
        std::fs::write(&path, "").unwrap();
        make_if_absent(&path, "{}\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }
}
