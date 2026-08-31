//! The spike's host: the window the plugin's panel lives in.
//!
//! ```sh
//! cargo run --release -p molf-host -- --grant-all
//! cargo run --release -p molf-host -- --grant-all --runtime wasmi
//! cargo run --release -p molf-host -- --grant-all --probe   # response timing
//! ```
//!
//! `--grant-all` stands in for a human pressing "Allow": it is needed for
//! screenshots and manual checks. A real host must have no such flag —
//! consent without a human is not consent.

mod fonts;
mod plugin;
mod ui;
mod icons;
mod input;
mod metrics;
mod panel;
mod plugin_model;
mod probe;
mod shell;
mod status_bar;
mod terminal_view;
mod theme;

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use crate::plugin::component::ComponentPort;

use panel::PanelView;
use plugin_model::PluginModel;
use shell::Shell;
use status_bar::StatusBar;
use terminal_view::TerminalView;
use theme::Theme;

struct Args {
    probe: bool,
    repo: PathBuf,
    module: PathBuf,
    /// How long a call may take before the plugin is called unresponsive.
    deadline: std::time::Duration,
}

fn parse_args() -> Args {
    let mut probe = false;
    let mut repo = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut module = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("plugins/git/plugin.wasm");
    let mut deadline = std::time::Duration::from_millis(crate::ui::limits::UNRESPONSIVE_MS);

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--repo" => {
                if let Some(v) = args.next() {
                    repo = PathBuf::from(v);
                }
            }
            "--plugin" => {
                if let Some(v) = args.next() {
                    module = PathBuf::from(v);
                }
            }
            "--deadline-ms" => {
                if let Some(v) = args.next().and_then(|v| v.parse().ok()) {
                    deadline = std::time::Duration::from_millis(v);
                }
            }
            "--probe" => probe = true,
            other => eprintln!("unknown argument: {other}"),
        }
    }
    Args { probe, repo, module, deadline }
}

/// Resident memory of this process, in kilobytes.
fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

fn main() {
    let args = parse_args();
    let rss_before = rss_kb();

    let loading = std::time::Instant::now();
    let port = match ComponentPort::load(&args.module, args.repo.clone()) {
        Ok(port) => port,
        Err(e) => {
            eprintln!("plugin failed to load: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "plugin: {} · загрузка {:.1} мс · память {:.1} → {:.1} МБ (+{:.1})",
        args.module.display(),
        loading.elapsed().as_secs_f64() * 1000.0,
        rss_before as f64 / 1024.0,
        rss_kb() as f64 / 1024.0,
        (rss_kb() - rss_before) as f64 / 1024.0,
    );

    let handle = crate::plugin::spawn("git", port, args.deadline);

    // No manifest in this experiment, so the side strip is told about the one
    // panel there is.
    let views = vec![shell::ViewSlot {
        plugin: "git".into(),
        view: "scm".into(),
        title: "Source Control".into(),
        icon: crate::ui::Icon::Branch,
    }];

    let repo = args.repo.display().to_string();
    let repo_path = args.repo.clone();
    let probe_enabled = args.probe;

    gpui_platform::application().run(move |cx| {
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal (D2).
        fonts::register(cx);

        let bounds = Bounds::centered(None, size(px(1180.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("molf · спайк контракта плагинов".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| {
                let theme = Arc::new(Theme::dark());
                let model = cx.new(|_| PluginModel::new(handle));
                PluginModel::start_delivery(model.clone(), cx);
                let panel = cx.new({
                    let model = model.clone();
                    let theme = theme.clone();
                    |cx| PanelView::new(model, theme, cx)
                });
                let terminal = cx.new({
                    let theme = theme.clone();
                    move |_| TerminalView::new(theme, &repo)
                });
                let status = cx.new({
                    let model = model.clone();
                    let theme = theme.clone();
                    |cx| StatusBar::new(model, theme, cx)
                });

                // The first event: the plugin wakes up and sends a snapshot.
                model.update(cx, |model, _| {
                    model.emit(crate::plugin::Event::Activate);
                });

                if probe_enabled {
                    probe::start(model.clone(), cx);
                }

                if std::env::var("MOLF_WAKE_TEST").is_ok() {
                    // The same channel, but before sending, the thread starts
                    // a process — the way the plugin thread does.
                    let (tx, mut rx) = futures::channel::mpsc::unbounded::<std::time::Instant>();
                    let repo_for_test = repo_path.clone();
                    std::thread::spawn(move || {
                        for i in 0..20 {
                            std::thread::sleep(std::time::Duration::from_millis(700));
                            if i % 2 == 0 {
                                let _ = std::process::Command::new("git")
                                    .args(["status", "--porcelain=v1"])
                                    .current_dir(&repo_for_test)
                                    .output();
                            }
                            if tx.unbounded_send(std::time::Instant::now()).is_err() {
                                break;
                            }
                        }
                    });
                    let probe_model = model.clone();
                    cx.spawn(async move |cx| {
                        use futures::StreamExt;
                        while let Some(sent) = rx.next().await {
                            let woke = sent.elapsed();
                            // Marking the window dirty — the way real
                            // snapshot delivery does.
                            probe_model.update(cx, |_, cx| cx.notify());
                            println!(
                                "канал: пробуждение {:.2} мс, с notify {:.2} мс",
                                woke.as_secs_f64() * 1000.0,
                                sent.elapsed().as_secs_f64() * 1000.0
                            );
                        }
                    })
                    .detach();
                }

                cx.new(|_| Shell::new(views, theme, model, panel, terminal, status))
            },
        )
        .expect("window");
        cx.activate(true);
    });
}
