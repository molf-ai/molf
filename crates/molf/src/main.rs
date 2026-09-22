//! molf: one executable, two roles (A1).
//!
//!   molf [DIR]      the window: connect to the daemon (start one if none
//!                   answers), restore the windows, and with DIR open one more
//!                   with a terminal in that folder
//!   molf --daemon   the service that owns the sessions
//!
//! Every role takes `--config-dir`, `--state-dir` and `--runtime-dir`, so a
//! test never touches the person's own files.

mod errors;
mod fonts;
mod gui;
mod i18n;
mod themes;

use molf_settings::paths::Dirs;

/// Flags that take a value, so that the value is not mistaken for DIR.
const VALUE_FLAGS: &[&str] = &["--config-dir", "--state-dir", "--runtime-dir"];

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
    // A path that does not resolve is an error here and now — never a window
    // in the home folder under another name (A1). Relative to where molf was
    // started.
    let cwd = match positional(&args) {
        None => None,
        Some(typed) => match std::fs::canonicalize(&typed).ok().filter(|dir| dir.is_dir()) {
            Some(dir) => Some(dir),
            None => {
                eprintln!("{}", t!("cli-no-such-folder", path = typed));
                std::process::exit(2);
            }
        },
    };
    let json = args.iter().any(|a| a == "--json");
    std::process::exit(gui::run(dirs, cwd, json));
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
