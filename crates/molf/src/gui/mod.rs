//! The window role (A3): windows, layout, terminal copies, focus, themes — and
//! no pty, no engine.

mod ask;
mod computers;
mod connection;
mod control;
mod folders;
pub(crate) mod link;
mod look;
mod notify;
mod pairing;
mod palette;
mod picker;
mod problems;
pub(crate) mod scale;
mod sessions;
pub(crate) mod settings;
mod shell;
mod switcher;
mod table;
mod terminal;
pub(crate) mod voice;
mod window;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui_kit::App;
use molf_platform::{Dirs, Platform};
use molf_settings::{GuiSettings, Store};

use crate::{fonts, i18n, themes};

pub fn run(dirs: Dirs, cwd: Option<PathBuf>, json: bool) -> i32 {
    gpui_kit::application().with_assets(crate::assets::Assets).run(move |cx: &mut App| {
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal (D2).
        fonts::register(cx);
        // The widget library first: it installs its own bindings and globals,
        // and ours go on top (C8).
        gpui_kit::init(cx);
        themes::init(cx);

        let platform = Platform::current();
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), platform);
        i18n::select(&settings.settings().appearance.language);
        themes::apply(&settings.settings().appearance, cx.window_appearance(), cx);
        // Written only when they differ; they are what makes the files
        // checkable in an editor (C2). Off this thread: nothing on screen
        // waits for them (A5).
        let schemas = dirs.schemas_dir();
        cx.background_executor()
            .spawn(async move {
                let _ = molf_settings::schema::write_all(&schemas, platform);
                let _ = molf_keymap::schema::write(&schemas);
            })
            .detach();

        // Installed by the shell, which also watches it (C4).
        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), platform);

        cx.set_global(connection::Connection::default());
        shell::Shell::start(dirs.clone(), settings, keymap, cwd.clone(), json, cx);
        cx.activate(true);
    });
    0
}

/// "Add a computer…" (plan/remote.md): the hosts `~/.ssh/config` names and
/// the window does not have yet, or any name typed; the choice joins
/// `computers` in `settings.json`, and the window reaches it from there.
/// "Disconnect a computer…": another computer out of the window (D211).
pub(crate) fn picker_remove_computer(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let choices = {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let sessions = shell.sessions();
        shell
            .computers()
            .into_iter()
            .filter(|c| *c != table::HERE)
            .map(|c| picker::Choice {
                label: shell.computer_name(c),
                detail: Some(if shell.connected_to(c) {
                    let count = sessions.iter().filter(|(k, _)| k.computer == c).count();
                    crate::t!("computer-sessions-count", count = count)
                } else {
                    crate::t!("computer-offline")
                }),
                value: c.to_string(),
            })
            .collect()
    };
    picker::open(
        choices,
        None,
        crate::t!("computer-disconnect-placeholder"),
        crate::t!("computer-disconnect-none"),
        |value, cx| {
            let Ok(computer) = value.parse() else { return };
            shell::later(cx, move |shell, cx| shell.remove_computer(computer, cx))
        },
        window,
        cx,
    );
}

pub(crate) fn picker_add_computer(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let had = shell::shell(cx).read(cx).settings().computers.clone();
    let config = std::env::var_os("HOME")
        .and_then(|home| std::fs::read_to_string(std::path::Path::new(&home).join(".ssh/config")).ok())
        .unwrap_or_default();
    let choices = picker::ssh_hosts(&config)
        .into_iter()
        .filter(|host| !had.contains(host))
        .map(|host| picker::Choice { label: host.clone(), detail: None, value: host })
        .collect();
    picker::open(
        choices,
        // A name ssh can be given: one word.
        Some(Box::new(|host| {
            (!host.contains(char::is_whitespace)).then(|| crate::t!("computer-add-typed", host = host))
        })),
        crate::t!("computer-add-placeholder"),
        crate::t!("computer-add-none"),
        |host, cx| shell::later(cx, move |shell, cx| shell.add_computer(host, cx)),
        window,
        cx,
    );
}
