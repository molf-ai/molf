//! The window role: windows, layout, terminal copies, focus, themes — and
//! no pty, no engine.

mod activity;
pub(crate) mod assets;
mod control;
mod fonts;
pub(crate) mod host;
mod look;
mod notify;
mod pairing;
mod palette;
mod picker;
mod pictures;
mod problems;
pub(crate) mod scale;
mod sessions;
pub(crate) mod settings;
mod shell;
mod switcher;
mod table;
mod terminal;
mod themes;
pub(crate) mod voice;
mod window;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui_kit::App;
use molf_platform::{Dirs, Platform};
use molf_settings::{GuiSettings, Store};

use crate::i18n;

/// The picture a toast shows beside its text: `IconUri` in the key GPUI
/// writes the AppUserModelID under (`HKCU\Software\Classes\AppUserModelId`),
/// the application's icon put beside the program as `molf.png` by the
/// delivery. Without it the toast carries a blank square.
#[cfg(windows)]
fn toast_icon(identifier: &str) {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, REG_SZ, RegCloseKey, RegCreateKeyW, RegSetValueExW,
    };
    let Some(icon) = std::env::current_exe().ok().map(|exe| exe.with_file_name("molf.png")).filter(|png| png.is_file())
    else {
        return;
    };
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key_name = wide(&format!(r"Software\Classes\AppUserModelId\{identifier}"));
    let value = wide(&icon.to_string_lossy());
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: a key of the current user's, written and closed here.
    unsafe {
        if RegCreateKeyW(HKEY_CURRENT_USER, key_name.as_ptr(), &mut key) == 0 {
            RegSetValueExW(key, wide("IconUri").as_ptr(), 0, REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32);
            RegCloseKey(key);
        }
    }
}

pub fn run(dirs: Dirs, cwd: Option<PathBuf>, stop_all: bool, json: bool) -> i32 {
    gpui_kit::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        // Who posts the notifications: on Windows an unpackaged program
        // without a Start menu shortcut shows no toast at all without an
        // AppUserModelID, which GPUI registers from this.
        // The phone's identifier, one name for the product everywhere.
        // Elsewhere the desktop knows the program by its bundle or its
        // `.desktop` file, and Linux's notes do not go through GPUI.
        #[cfg(windows)]
        {
            cx.set_app_identity("molf.app", "molf");
            toast_icon("molf.app");
        }
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal.
        fonts::register(cx);
        // The widget library first: it installs its own bindings and globals,
        // and ours go on top.
        gpui_kit::init(cx);
        themes::init(cx);

        let platform = Platform::current();
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), platform);
        i18n::select(&settings.settings().appearance.language);
        themes::apply(&settings.settings().appearance, cx.window_appearance(), cx);
        // Written only when they differ; they are what makes the files
        // checkable in an editor. Off this thread: nothing on screen
        // waits for them.
        let schemas = dirs.schemas_dir();
        cx.background_executor()
            .spawn(async move {
                // Without them the settings still work; an editor just
                // stops checking the files, and this is the only place
                // that says why.
                if let Err(error) = molf_settings::schema::write_all(&schemas, platform) {
                    tracing::warn!(dir = %schemas.display(), "the settings' schemas not written: {error}");
                }
                if let Err(error) = molf_keymap::schema::write(&schemas) {
                    tracing::warn!(dir = %schemas.display(), "the keymap's schema not written: {error}");
                }
            })
            .detach();

        // Installed by the shell, which also watches it.
        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), platform);

        shell::Shell::start(dirs.clone(), settings, keymap, cwd.clone(), stop_all, json, cx);
        cx.activate(true);
    });
    0
}
