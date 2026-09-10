//! molf, assembled, on a daemon: the window from `research/assembly` with its
//! sessions moved out of the process.
//!
//!   molf-window [--daemon] [--cwd DIR] [--config-dir DIR] [--state-dir DIR]
//!               [--fresh] [--json]
//!
//! `--daemon` is the same executable in its other role, which is what the
//! window spawns when nothing answers on the socket. Everything else is a
//! window: it connects, adopts whatever sessions the daemon already has, and
//! starts one only if there are none.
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
mod names;
mod panels;
mod panels_registry;
mod terminal_view;
mod themes;
mod window_view;
mod workspace;

use std::{path::PathBuf, time::Duration};

use gpui::{App, AppContext as _};
use molf_client::Client;
use molf_proto::Encoding;

use config::Paths;
use workspace::{Workspace, WorkspaceHandle};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--daemon") {
        if let Err(error) = molf_daemon::run() {
            eprintln!("daemon: {error}");
        }
        return;
    }
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let paths = Paths::from_args(&args);
    let fresh = args.iter().any(|a| a == "--fresh");
    // Canonical, because the folder's last component becomes the session's
    // default name, and `..` has no name.
    let cwd = value("--cwd")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .and_then(|dir| std::fs::canonicalize(&dir).ok().or(Some(dir)))
        .unwrap_or_else(workspace::home_dir);
    let quit_after: Option<u64> = std::env::var("MOLF_QUIT_MS").ok().and_then(|v| v.parse().ok());

    // The daemon first: without one there is nowhere for a session to live,
    // and a window that opened anyway would be a window that lies.
    let encoding =
        if args.iter().any(|a| a == "--json") { Encoding::Json } else { Encoding::MessagePack };
    let (client, updates) = match Client::open(encoding) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("no daemon: {error}");
            std::process::exit(1);
        }
    };
    println!(
        "daemon {} · protocol {} · {} · {}",
        client.hello.daemon,
        client.hello.protocol,
        encoding.name(),
        client.hello.capabilities.join(" ")
    );

    gpui_platform::application().with_assets(gpui_component_assets::Assets).run(move |cx: &mut App| {
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal (D2).
        fonts::register(cx);
        i18n::follow_system_language();
        // The widget library first: it installs its own bindings and globals,
        // and ours go on top.
        gpui_component::init(cx);
        themes::init(cx);

        let config = config::load(&paths);
        let mut problems = config.problems.clone();
        problems.extend(config::apply_keymap(cx, &paths));
        for problem in &problems {
            eprintln!("{problem}");
        }
        themes::apply(&config.appearance, cx.window_appearance(), cx);

        let workspace =
            cx.new(|cx| Workspace::new(config, paths.clone(), problems, client, updates, cx));
        cx.set_global(WorkspaceHandle(workspace.clone()));
        panels_registry::register(workspace.clone(), cx);

        workspace.update(cx, |ws, cx| {
            ws.bootstrap(cwd.clone(), fresh, cx);
            if let Ok(second) = std::env::var("MOLF_LAB_SECOND_ROOT") {
                for root in [cwd, second.into()] {
                    if !ws.tabs.values().any(|tab| tab.window.is_some() && tab.worktree == root) {
                        ws.open_lab_window(root, cx);
                    }
                }
            }
        });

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
