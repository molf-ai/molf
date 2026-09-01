//! molf, assembled: the pieces of nine research folders in one window.
//!
//!   molf [--cwd DIR] [--config-dir DIR] [--state-dir DIR] [--fresh]
//!
//! Environment:
//!   MOLF_QUIT_MS=<ms>   quit after N milliseconds (screenshots, measurements)
//!   MOLF_TRACE=1        print what the background does and what it costs

mod actions;
mod agent;
mod config;
mod fonts;
mod git;
mod i18n;
mod keys;
mod panels;
mod terminal_view;
mod theme;
mod window_view;
mod workspace;

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{App, AppContext as _};

use config::Paths;
use theme::Theme;
use workspace::{Workspace, WorkspaceHandle};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let paths = Paths::from_args(&args);
    let fresh = args.iter().any(|a| a == "--fresh");
    let cwd = value("--cwd")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(workspace::home);
    let quit_after: Option<u64> = std::env::var("MOLF_QUIT_MS").ok().and_then(|v| v.parse().ok());

    gpui_platform::application().run(move |cx: &mut App| {
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal (D2).
        fonts::register(cx);
        i18n::follow_system_language();

        let config = config::load(&paths);
        let mut problems = config.problems.clone();
        problems.extend(config::apply_keymap(cx, &paths));
        for problem in &problems {
            eprintln!("{problem}");
        }

        let kind = match config.appearance.theme {
            config::ThemeChoice::System => theme::Kind::of(cx.window_appearance()),
            config::ThemeChoice::Dark => theme::Kind::Dark,
            config::ThemeChoice::Light => theme::Kind::Light,
        };
        let theme = Arc::new(Theme::for_kind(kind));
        let workspace = cx.new(|cx| Workspace::new(config, paths.clone(), theme, problems, cx));
        cx.set_global(WorkspaceHandle(workspace.clone()));

        workspace.update(cx, |ws, cx| ws.bootstrap(cwd, fresh, cx));

        if let Some(ms) = quit_after {
            let workspace = workspace.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                let _ = cx.update(|cx| workspace.update(cx, |ws, cx| ws.quit(cx)));
            })
            .detach();
        }
    });
}
