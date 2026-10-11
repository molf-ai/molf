//! molf-server: the daemon and what runs beside it, without a window (D202).
//!
//!   molf-server daemon    the service that owns the sessions; `molf` starts
//!                         it from the same directory when none answers
//!   molf-server hook …    an agent's hook event (also as `molf-hook`, the
//!                         name of the link agents call; see `hook.rs`)
//!   molf-server version   this build
//!
//! `daemon` takes `--config-dir`, `--state-dir` and `--runtime-dir`, as every
//! role of `molf` does, so a test never touches the person's own files.

mod hook;
mod i18n;

use std::path::Path;

use molf_platform::{Dirs, logging};

/// The flags that take a directory; `Dirs` reads them.
const DIR_FLAGS: &[&str] = &["--config-dir", "--state-dir", "--runtime-dir"];

fn main() {
    let mut args = std::env::args();
    let program = args.next().unwrap_or_default();
    // First and before anything else: an agent waits for its hooks, and the
    // hook needs neither a subscriber nor a directory.
    if Path::new(&program).file_name().is_some_and(|name| name == "molf-hook") {
        hook::run(args);
        return;
    }
    let Some(command) = args.next() else {
        eprintln!("{}", t!("server-no-command"));
        std::process::exit(2);
    };
    match command.as_str() {
        "hook" => hook::run(args),
        "version" => println!("{}", env!("CARGO_PKG_VERSION")),
        "daemon" => {
            let dirs = dirs(args.collect());
            logging::init(logging::Role::Daemon);
            if let Err(error) = molf_daemon::run(dirs.clone(), start_tray(&dirs)) {
                tracing::error!("daemon did not start: {error}");
                std::process::exit(1);
            }
        }
        _ => {
            eprintln!("{}", t!("server-unknown-command", command = command));
            std::process::exit(2);
        }
    }
}

/// The directory flags and nothing else; anything else is refused rather
/// than ignored, so a typo does not start a daemon on the wrong files.
fn dirs(args: Vec<String>) -> Dirs {
    let mut flags = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if DIR_FLAGS.contains(&arg.as_str()) {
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
    Dirs::resolve(&flags)
}

/// The tray is `molf --tray` with the daemon's directories (TR2), when `molf`
/// lies beside this file. On a server it does not, and there is no tray —
/// nor a desktop to show one on.
fn start_tray(dirs: &Dirs) -> Option<molf_daemon::StartTray> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return None;
    }
    let molf = std::env::current_exe().ok()?.with_file_name("molf");
    if !molf.is_file() {
        return None;
    }
    let args = dirs.as_args();
    Some(Box::new(move || {
        std::process::Command::new(&molf).arg("--tray").args(&args).stdin(std::process::Stdio::null()).spawn()
    }))
}
