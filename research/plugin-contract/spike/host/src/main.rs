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
use molf_contract::Permission;
use molf_runtime::{Consent, Registry, make_runner};

use panel::PanelView;
use plugin_model::PluginModel;
use shell::Shell;
use status_bar::StatusBar;
use terminal_view::TerminalView;
use theme::Theme;

struct Args {
    runtime: String,
    grant_all: bool,
    probe: bool,
    repo: PathBuf,
    plugin_dir: PathBuf,
}

fn parse_args() -> Args {
    let mut runtime = "wasmtime".to_string();
    let mut grant_all = false;
    let mut probe = false;
    let mut repo = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut plugin_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("plugins/git");

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runtime" => {
                if let Some(v) = args.next() {
                    runtime = v;
                }
            }
            "--repo" => {
                if let Some(v) = args.next() {
                    repo = PathBuf::from(v);
                }
            }
            "--plugin" => {
                if let Some(v) = args.next() {
                    plugin_dir = PathBuf::from(v);
                }
            }
            "--grant-all" => grant_all = true,
            "--probe" => probe = true,
            other => eprintln!("unknown argument: {other}"),
        }
    }
    Args { runtime, grant_all, probe, repo, plugin_dir }
}

fn main() {
    let args = parse_args();

    // The manifest tier: contributions are parsed before a single one of the
    // plugin's instructions has been executed. The icon and the panel exist
    // regardless of whether the code will start.
    let mut registry = Registry::new();
    let installed = match registry.install(&args.plugin_dir) {
        Ok(p) => p.clone(),
        Err(e) => {
            eprintln!("could not install plugin: {e}");
            std::process::exit(1);
        }
    };

    println!("plugin: {} {}", installed.manifest.name, installed.manifest.version);
    for perm in &installed.manifest.permissions {
        println!("  requests permission: {}", perm.describe());
    }
    if args.grant_all {
        registry.grant(&installed.manifest.id);
        println!("  permissions granted via --grant-all");
    }

    let granted =
        registry.plugin(&installed.manifest.id).map(|p| p.consent) == Some(Consent::Granted);
    let allowed: Vec<String> = if granted {
        installed
            .manifest
            .permissions
            .iter()
            .flat_map(|p| match p {
                Permission::ProcessRun { programs } => programs.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };

    let module = args.plugin_dir.join(&installed.manifest.entry);
    let runner = make_runner(allowed, args.repo.clone());
    let plugin_id = installed.manifest.id.clone();

    let handle = match args.runtime.as_str() {
        "wasmi" => match molf_port_wasmi::WasmiPort::load(&module) {
            Ok(port) => molf_runtime::spawn(plugin_id, port, runner),
            Err(e) => {
                eprintln!("plugin failed to load: {e}");
                std::process::exit(1);
            }
        },
        _ => match molf_port_wasmtime::WasmtimePort::load(&module) {
            Ok(port) => molf_runtime::spawn(plugin_id, port, runner),
            Err(e) => {
                eprintln!("plugin failed to load: {e}");
                std::process::exit(1);
            }
        },
    };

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
                    model.emit(molf_contract::Event::Activate);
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

                cx.new(|_| Shell::new(registry, theme, model, panel, terminal, status))
            },
        )
        .expect("window");
        cx.activate(true);
    });
}
