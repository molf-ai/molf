//! molf: one executable, three roles (A1).
//!
//!   molf [DIR] | molf --cwd DIR     the window: connect to the daemon (start
//!                                   one if none answers), restore the windows,
//!                                   and with DIR open one more in that folder
//!   molf --daemon                   the service that owns the sessions
//!   molf status|list|spawn|stop|schema
//!                                   the command line (DM22)
//!
//! Every role takes `--config-dir`, `--state-dir` and `--runtime-dir` (A9), so
//! a test or a portable install never touches the person's own files.
//!
//! Environment (diagnostics only):
//!   MOLF_QUIT_MS=<ms>   close the window after N milliseconds (scenarios)
//!   MOLF_A11Y_READY=1   set by `cargo xtask live`: the accessibility bus is up

mod cli;
mod errors;
mod fonts;
mod gui;
mod i18n;
mod themes;

use std::path::PathBuf;

use molf_settings::paths::Dirs;

/// Flags that take a value, so that the value is not mistaken for DIR.
const VALUE_FLAGS: &[&str] = &["--cwd", "--config-dir", "--state-dir", "--runtime-dir", "--project"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dirs = Dirs::resolve(&args);

    if args.iter().any(|a| a == "--daemon") {
        if let Err(error) = molf_daemon::run(dirs) {
            eprintln!("daemon: {error}");
            std::process::exit(1);
        }
        return;
    }

    i18n::follow_system_language();
    let first = positional(&args);
    if let Some(command) = first.as_deref().filter(|word| cli::COMMANDS.contains(word)) {
        std::process::exit(cli::run(command, &args, &dirs));
    }

    // `molf DIR` and `molf --cwd DIR` mean the same. A path that does not
    // resolve is an error here and now — never a window in the home folder
    // under another name (A1).
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let cwd = match value("--cwd").or(first) {
        None => None,
        Some(typed) => match std::fs::canonicalize(&typed).ok().filter(|dir| dir.is_dir()) {
            Some(dir) => Some(dir),
            None => {
                eprintln!("{}", t!("cli-no-such-folder", path = typed));
                std::process::exit(2);
            }
        },
    };
    std::process::exit(gui::run(dirs, cwd.map(PathBuf::from), &args));
}

/// The first argument that is neither a flag nor a flag's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if VALUE_FLAGS.contains(&arg.as_str()) {
            skip = true;
        } else if arg == "--" {
            return None;
        } else if !arg.starts_with('-') {
            return Some(arg.clone());
        }
    }
    None
}
