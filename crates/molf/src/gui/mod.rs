//! The window role (A3): windows, layout, terminal copies, focus, themes — and
//! no pty, no engine.

mod app;
pub(crate) mod chrome;
mod connection;
mod control;
mod folders;
pub(crate) mod link;
pub(crate) mod look;
#[cfg(target_os = "macos")]
mod mac;
mod notify;
mod pairing;
mod palette;
mod problems;
mod sessions;
mod settings;
mod shell;
#[cfg(feature = "snapshots")]
pub mod snapshots;
mod status;
#[cfg(target_os = "macos")]
mod status_item;
mod table;
mod terminal;
mod voice;
mod window;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui::App;
use molf_platform::{Dirs, Platform};
use molf_settings::{GuiSettings, Store};

use crate::{fonts, i18n, themes};

pub fn run(dirs: Dirs, cwd: Option<PathBuf>, json: bool) -> i32 {
    let application = gpui_platform::application().with_assets(crate::assets::Assets);
    application.on_reopen(app::reopen);
    application.run(move |cx: &mut App| {
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal (D2).
        fonts::register(cx);
        // The widget library first: it installs its own bindings and globals,
        // and ours go on top (C8).
        gpui_component::init(cx);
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
        app::init(cx);
        shell::Shell::start(dirs.clone(), settings, keymap, cwd.clone(), json, cx);
        #[cfg(all(feature = "snapshots", target_os = "macos"))]
        if let Some(dir) = std::env::var_os("MOLF_WINDOW_SHOTS") {
            snapshots::watch_windows(dir.into(), cx);
        }
        #[cfg(target_os = "macos")]
        status_item::start(cx);
        cx.activate(true);
    });
    0
}
