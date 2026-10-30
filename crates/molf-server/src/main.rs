//! molf-server: the daemon and what runs beside it, without a window (D202).
//!
//!   molf-server daemon    the service that owns the sessions; `molf` starts
//!                         it from the same directory when none answers. It
//!                         is the master (`master.rs`), and runs the daemon
//!                         proper as `molf-server worker` under it
//!   molf-server restart   replace the daemon with this build's, the
//!                         sessions kept (DM13–DM20)
//!   molf-server status    whether the daemon runs, and with how many sessions
//!   molf-server stop      stop the daemon and every session in it (DM4)
//!   molf-server pair      show a code for pairing a phone (MB4)
//!   molf-server devices   the paired phones; with --revoke FINGERPRINT,
//!                         forget one
//!   molf-server proxy     for a window on another machine, through ssh:
//!                         start the daemon if need be, then join stdio to
//!                         its socket (`proxy.rs`); `--replace` replaces a
//!                         daemon of another protocol; `--bring BUILD` — a
//!                         window's first connection — one of any build
//!                         but BUILD, the window's
//!   molf-server print-env FILE
//!                         this environment into FILE, for `login.rs`
//!   molf-server version   this build
//!   molf-server wire      the fingerprint of its protocol (D286): a window
//!                         of another build looks for it through ssh
//!
//! `molf --status` and its kin run these. Every command but `version` and
//! `wire` takes `--config-dir`, `--state-dir`, `--runtime-dir`
//! and `--support-dir`, as every role of `molf` does, so a test never
//! touches the person's own files.
//!
//! The daemon itself is this package's library (`lib.rs`); the modules
//! declared here are the commands, and none of them is part of it.

mod cli;
mod i18n;
mod login;
mod proxy;

use molf_platform::{Dirs, logging};

/// This build (D204, `build.rs`).
pub const BUILD: &str = env!("MOLF_BUILD");

/// The flags that take a directory; `Dirs` reads them.
const DIR_FLAGS: &[&str] = &["--config-dir", "--state-dir", "--runtime-dir", "--support-dir"];

/// Given by `molf` when it hands `--status` and its kin over: what this
/// process says names the command the person typed (`cli::Typed`).
const VIA_MOLF: &str = "--via-molf";

fn main() {
    let mut args = std::env::args();
    args.next();
    let Some(command) = args.next() else {
        eprintln!("{}", t!("server-no-command"));
        std::process::exit(2);
    };
    match command.as_str() {
        "version" => println!("{}", BUILD),
        "wire" => println!("{}", molf_proto::WIRE),
        "daemon" => {
            let (dirs, _) = options(args.collect(), false);
            logging::init(logging::Role::Daemon);
            if let Err(error) = molf_server::master::run(dirs, BUILD) {
                tracing::error!("daemon did not start: {error}");
                std::process::exit(1);
            }
        }
        molf_server::master::WORKER => {
            let mut rest: Vec<String> = args.collect();
            // The master's build, which the worker compares with its own.
            let masters = match rest.iter().position(|arg| arg == molf_server::master::BUILD_FLAG) {
                Some(at) if at + 1 < rest.len() => Some(rest.drain(at..at + 2).nth(1).unwrap_or_default()),
                _ => None,
            };
            let (dirs, _) = options(rest, false);
            logging::init(logging::Role::Daemon);
            // Not the environment it was started with (D208).
            let runtime = dirs.runtime.clone();
            let timing = molf_server::Timing::from_env();
            let settle = move || match login::environment(&runtime, timing.login_shell) {
                Some(env) => login::become_(env),
                None => tracing::warn!("login: no environment from the login shell; keeping the one given"),
            };
            let words = molf_server::Words {
                history_lost: t!("terminal-history-lost"),
                keyring_item: t!("restore-keyring-item"),
                keyring_name: t!("restore-keyring-name"),
            };
            let tray = start_tray(&dirs);
            if let Err(error) = molf_server::worker(dirs, tray, BUILD, masters.as_deref(), timing, words, settle) {
                tracing::error!("daemon did not start: {error}");
                std::process::exit(molf_server::master::PERMANENT);
            }
        }
        "proxy" => {
            let mut rest: Vec<String> = args.collect();
            let replace = rest.iter().any(|arg| arg == "--replace");
            rest.retain(|arg| arg != "--replace");
            let bring = rest.iter().position(|arg| arg == "--bring").map(|at| {
                rest.remove(at);
                if at < rest.len() { rest.remove(at) } else { String::new() }
            });
            let (dirs, _) = options(rest, false);
            // Its stderr is the window's ssh's: what goes wrong here is
            // read there.
            logging::init(logging::Role::Window);
            std::process::exit(proxy::run(
                &dirs,
                bring.as_deref(),
                replace,
                BUILD,
                molf_server::Timing::from_env().start,
            ));
        }
        "print-env" => std::process::exit(login::print_env(&args.next().unwrap_or_default())),
        "status" | "stop" | "restart" | "pair" | "devices" => {
            let mut rest: Vec<String> = args.collect();
            let typed = if rest.iter().any(|arg| arg == VIA_MOLF) { cli::Typed::Molf } else { cli::Typed::Server };
            rest.retain(|arg| arg != VIA_MOLF);
            let (dirs, revoke) = options(rest, command == "devices");
            logging::init(logging::Role::Window);
            std::process::exit(match command.as_str() {
                "status" => cli::status(&dirs, typed),
                "stop" => cli::stop(&dirs),
                "restart" => cli::restart(&dirs, BUILD),
                "pair" => cli::pair(&dirs, typed),
                _ => cli::devices(&dirs, revoke.as_deref(), typed),
            });
        }
        _ => {
            eprintln!("{}", t!("server-unknown-command", command = command));
            std::process::exit(2);
        }
    }
}

/// The directory flags, and `--revoke` where `revoke` allows it; anything
/// else is refused rather than ignored, so a typo does not start a daemon on
/// the wrong files.
fn options(args: Vec<String>, revoke: bool) -> (Dirs, Option<String>) {
    let mut flags = Vec::new();
    let mut revoked = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--revoke" || arg.starts_with("--revoke=") {
            if !revoke {
                eprintln!("{}", t!("server-revoke-alone"));
                std::process::exit(2);
            }
            revoked = match arg.strip_prefix("--revoke=") {
                Some(value) => Some(value.to_string()),
                None => match args.next() {
                    Some(value) => Some(value),
                    None => {
                        eprintln!("{}", t!("server-missing-value", option = arg));
                        std::process::exit(2);
                    }
                },
            };
        } else if DIR_FLAGS.contains(&arg.as_str()) {
            let Some(value) = args.next() else {
                eprintln!("{}", t!("server-missing-value", option = arg));
                std::process::exit(2);
            };
            flags.extend([arg, value]);
        } else if arg.split_once('=').is_some_and(|(flag, _)| DIR_FLAGS.contains(&flag)) {
            flags.push(arg);
        } else {
            eprintln!("{}", t!("server-unknown-option", option = arg));
            std::process::exit(2);
        }
    }
    (Dirs::resolve(&flags), revoked)
}

/// The tray is `molf --tray` with the daemon's directories (TR2), when `molf`
/// lies beside this file, or the tray's bundle in `molf.app` (D326). On a
/// server neither does, and there is no tray — nor a desktop to show one on.
fn start_tray(dirs: &Dirs) -> Option<molf_server::StartTray> {
    if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    // macOS: the tray's own bundle inside `molf.app` (D326); a build without
    // the bundle — cargo's — runs the `molf` beside.
    let helper = if cfg!(target_os = "macos") { molf_platform::bundle::tray_beside(&exe) } else { None };
    let molf = helper.unwrap_or_else(|| exe.with_file_name(format!("molf{}", std::env::consts::EXE_SUFFIX)));
    if !molf.is_file() {
        return None;
    }
    let args = dirs.as_args();
    // The tray is a process of the desktop, like the window, not a session:
    // it starts in the environment the daemon was started from, taken now,
    // before the daemon's becomes the login shell's (D208) — which knows no
    // display and no bus to put an icon on.
    let started_with: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    Some(Box::new(move || {
        let mut tray = std::process::Command::new(&molf);
        tray.arg("--tray").args(&args).env_clear().envs(started_with.iter().map(|(name, value)| (name, value)));
        tray
    }))
}
