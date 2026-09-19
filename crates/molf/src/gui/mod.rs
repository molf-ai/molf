//! The window role (A3): everything a person sees. Windows, docks, tabs,
//! terminal copies, viewers, focus, themes, notifications and the layout —
//! and no pty, no engine, no git of its own.

mod appearance;
mod control;
mod daemon;
mod dialogs;
mod dock_ops;
mod dock_skin;
mod keymap_tab;
mod link;
mod look;
mod notify;
mod palette;
mod panels;
mod routes;
mod settings_tab;
mod state;
mod switcher;
mod tabs;
mod terminal;
mod viewer;
mod window;
mod workspace;

use std::{path::PathBuf, time::Duration};

use gpui::{App, AppContext as _};
use molf_settings::{GuiSettings, Platform, Store, paths::Dirs};

use crate::{fonts, i18n, themes};

pub fn run(dirs: Dirs, cwd: Option<PathBuf>, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let quit_after: Option<u64> = std::env::var("MOLF_QUIT_MS").ok().and_then(|v| v.parse().ok());

    gpui_platform::application().with_assets(gpui_component_assets::Assets).run(move |cx: &mut App| {
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal (D2).
        fonts::register(cx);
        // The widget library first: it installs its own bindings and globals,
        // and ours go on top (K3).
        gpui_component::init(cx);
        themes::init(cx);

        let platform = Platform::current();
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), platform);
        i18n::select(&settings.settings().appearance.language);
        themes::apply(&settings.settings().appearance, cx.window_appearance(), cx);
        // Written only when they differ; they are what makes the files
        // checkable in an editor (S6).
        let _ = molf_settings::schema::write_all(&dirs.schemas_dir(), platform);
        let _ = molf_keymap::schema::write(&dirs.schemas_dir());

        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), platform);
        let installed = molf_keymap::install(cx, keymap.loaded());
        let mut problems: Vec<String> = settings.snapshot().problems.iter().map(|p| format!("settings.json:{}:{}: {}", p.line, p.column, p.message)).collect();
        problems.extend(keymap.loaded().problems.iter().map(|p| format!("keymap.json:{}:{}: {}", p.line, p.column, p.message)));
        problems.extend(installed.iter().map(|p| format!("keymap.json:{}:{}: {}", p.line, p.column, p.message)));
        for problem in &problems {
            eprintln!("{problem}");
        }

        cx.set_global(daemon::Daemon::default());
        let workspace = cx.new(|cx| workspace::Workspace::new(dirs.clone(), settings, keymap, cwd.clone(), json, cx));
        workspace.update(cx, |ws, _| ws.problems.extend(problems));
        panels::register(workspace.clone(), cx);

        if let Some(ms) = quit_after {
            let workspace = workspace.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                let _ = cx.update(|cx| workspace.update(cx, |ws, cx| ws.quit(cx)));
            })
            .detach();
        }
    });
    0
}
