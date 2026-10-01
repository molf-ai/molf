//! molf: one executable, several roles (A1).
//!
//!   molf [DIR]      the window: connect to the daemon (start one if none
//!                   answers), restore the windows, and with DIR open one more
//!                   with a terminal in that folder. On macOS the window is
//!                   the SwiftUI app (D174): this opens it and hands DIR over
//!   molf --daemon   the service that owns the sessions
//!   molf --tray     the icon in the system tray; the daemon starts it (TR2).
//!                   Linux only: on macOS the icon is the app's own (TR7)
//!   molf --status   whether the daemon runs, and with how many sessions
//!   molf --stop     stop the daemon and every session in it (DM4)
//!   molf --pair     show a code for pairing a phone (MB4); starts the
//!                   daemon when none answers, as the window does
//!   molf --devices  the paired phones; with --revoke FINGERPRINT, forget one
//!
//! Every role takes `--config-dir`, `--state-dir` and `--runtime-dir`, so a
//! test never touches the person's own files. The window also takes `--json`:
//! it speaks JSON to the daemon instead of MessagePack (PR1), so a captured
//! conversation can be read by eye.

mod assets;
mod cli;
mod devices;
mod errors;
mod fonts;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod gui;
mod i18n;
#[cfg(target_os = "macos")]
mod locale;
mod logging;
mod themes;
#[cfg(target_os = "linux")]
mod tray;

use molf_platform::Dirs;

/// The flags that take a directory; `Dirs` reads them.
const DIR_FLAGS: &[&str] = &["--config-dir", "--state-dir", "--runtime-dir"];

/// The command line, read once: a flag is a flag only where a flag can stand,
/// never as the value of another one.
#[derive(Debug, Default, PartialEq)]
struct Cli {
    role: Role,
    json: bool,
    /// The directory flags, each as `--flag VALUE`, for [`Dirs::resolve`].
    dir_flags: Vec<String>,
    folder: Option<String>,
    /// `--revoke FINGERPRINT`, with `--devices`.
    revoke: Option<String>,
    foreground: bool,
}

/// What this process is. The flags that choose one exclude each other.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Role {
    #[default]
    Window,
    Daemon,
    Tray,
    Status,
    Stop,
    Pair,
    Devices,
}

const ROLE_FLAGS: &[(&str, Role)] = &[
    ("--daemon", Role::Daemon),
    ("--tray", Role::Tray),
    ("--status", Role::Status),
    ("--stop", Role::Stop),
    ("--pair", Role::Pair),
    ("--devices", Role::Devices),
];

#[derive(Debug, PartialEq)]
enum CliError {
    UnknownOption(String),
    MissingValue(String),
    ExtraArgument(String),
    Conflict(String, String),
    NoFolderWith(String),
    /// `--revoke` without `--devices`.
    RevokeAlone,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Cli, CliError> {
    let mut cli = Cli::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            for rest in args.by_ref() {
                positional(&mut cli, rest)?;
            }
        } else if let Some((flag, role)) = ROLE_FLAGS.iter().find(|(flag, _)| arg == *flag) {
            if let Some((taken, _)) = ROLE_FLAGS.iter().find(|(_, taken)| *taken == cli.role) {
                return Err(CliError::Conflict(taken.to_string(), flag.to_string()));
            }
            cli.role = *role;
        } else if arg == "--json" {
            cli.json = true;
        } else if arg == "--foreground" {
            cli.foreground = true;
        } else if arg == "--revoke" {
            cli.revoke = Some(args.next().ok_or_else(|| CliError::MissingValue(arg.clone()))?);
        } else if let Some(value) = arg.strip_prefix("--revoke=") {
            cli.revoke = Some(value.to_string());
        } else if let Some(flag) = DIR_FLAGS.iter().find(|flag| arg == **flag) {
            let value = args.next().ok_or_else(|| CliError::MissingValue(arg.clone()))?;
            cli.dir_flags.extend([flag.to_string(), value]);
        } else if let Some((flag, value)) = arg.split_once('=').filter(|(flag, _)| DIR_FLAGS.contains(flag)) {
            cli.dir_flags.extend([flag.to_string(), value.to_string()]);
        } else if arg.starts_with('-') {
            return Err(CliError::UnknownOption(arg));
        } else {
            positional(&mut cli, arg)?;
        }
    }
    // A folder is the window's: every other role would drop it silently.
    if cli.folder.is_some()
        && let Some((flag, _)) = ROLE_FLAGS.iter().find(|(_, role)| *role == cli.role)
    {
        return Err(CliError::NoFolderWith(flag.to_string()));
    }
    if cli.revoke.is_some() && cli.role != Role::Devices {
        return Err(CliError::RevokeAlone);
    }
    Ok(cli)
}

fn positional(cli: &mut Cli, arg: String) -> Result<(), CliError> {
    match cli.folder {
        None => {
            cli.folder = Some(arg);
            Ok(())
        }
        Some(_) => Err(CliError::ExtraArgument(arg)),
    }
}

fn main() {
    let held: Vec<String> = std::env::args().skip(1).take(1).collect();
    if held.first().map(String::as_str) == Some(molf_hold::FLAG) {
        molf_hold::run(&std::env::args().skip(1).collect::<Vec<_>>());
    }
    #[cfg(target_os = "macos")]
    locale::ensure();
    let cli = match parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(error) => {
            i18n::follow_system_language();
            let text = match error {
                CliError::UnknownOption(option) => t!("cli-unknown-option", option = option),
                CliError::MissingValue(option) => t!("cli-missing-value", option = option),
                CliError::ExtraArgument(argument) => t!("cli-extra-argument", argument = argument),
                CliError::Conflict(first, second) => t!("cli-conflicting-options", first = first, second = second),
                CliError::NoFolderWith(option) => t!("cli-no-folder-with", option = option),
                CliError::RevokeAlone => t!("cli-revoke-alone"),
            };
            eprintln!("{text}");
            std::process::exit(2);
        }
    };
    // The tray writes where the daemon that started it does: its stderr is
    // the daemon's log.
    logging::init(match cli.role {
        Role::Daemon | Role::Tray => logging::Role::Daemon,
        Role::Window | Role::Status | Role::Stop | Role::Pair | Role::Devices => logging::Role::Window,
    });
    let dirs = Dirs::resolve(&cli.dir_flags);

    match cli.role {
        Role::Daemon => {
            if cli.foreground
                && let Some(path) = molf_platform::shell::login_path(std::time::Duration::from_secs(5))
            {
                unsafe { std::env::set_var("PATH", path) };
            }
            if let Err(error) = molf_daemon::run(dirs.clone(), start_tray(&dirs), cli.foreground) {
                tracing::error!("daemon did not start: {error}");
                std::process::exit(1);
            }
            return;
        }
        Role::Tray => {
            i18n::follow_system_language();
            #[cfg(target_os = "linux")]
            std::process::exit(tray::run(dirs));
            #[cfg(not(target_os = "linux"))]
            std::process::exit(0);
        }
        Role::Status => {
            i18n::follow_system_language();
            std::process::exit(cli::status(&dirs));
        }
        Role::Stop => {
            i18n::follow_system_language();
            std::process::exit(cli::stop(&dirs));
        }
        Role::Pair => {
            i18n::follow_system_language();
            std::process::exit(cli::pair(&dirs));
        }
        Role::Devices => {
            i18n::follow_system_language();
            std::process::exit(cli::devices(&dirs, cli.revoke.as_deref()));
        }
        Role::Window => {}
    }

    i18n::follow_system_language();
    #[cfg(feature = "snapshots")]
    if let Some(out) = std::env::var_os("MOLF_SNAPSHOTS") {
        std::process::exit(gui::snapshots::run(out.into()));
    }
    // A path that does not resolve is an error here and now — never a window
    // in the home folder under another name (A1). Relative to where molf was
    // started.
    let cwd = match cli.folder {
        None => None,
        Some(typed) => match std::fs::canonicalize(&typed).ok().filter(|dir| dir.is_dir()) {
            Some(dir) => Some(dir),
            None => {
                eprintln!("{}", t!("cli-no-such-folder", path = typed));
                std::process::exit(2);
            }
        },
    };
    #[cfg(target_os = "macos")]
    std::process::exit(cli::open_in_app(&dirs, cwd));
    #[cfg(not(target_os = "macos"))]
    std::process::exit(gui::run(dirs, cwd, cli.json));
}

/// The tray is this executable with `--tray` and the daemon's directories
/// (TR2): the StatusNotifierItem on Linux. On macOS the menu bar extra is
/// the app's own (TR7): a second process of the bundle would answer for the
/// app in Finder, the Dock and AppleScript.
fn start_tray(dirs: &Dirs) -> Option<molf_daemon::StartTray> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let args = dirs.as_args();
    Some(Box::new(move || {
        std::process::Command::new(std::env::current_exe()?)
            .arg("--tray")
            .args(&args)
            .stdin(std::process::Stdio::null())
            .spawn()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_flag_is_a_flag_only_where_a_flag_stands() {
        let cli = parse(args("--state-dir --json --config-dir=/c src")).unwrap();
        assert!(!cli.json, "--json was the value of --state-dir");
        assert_eq!(cli.dir_flags, args("--state-dir --json --config-dir /c"));
        assert_eq!(cli.folder.as_deref(), Some("src"));
        assert!(parse(args("--runtime-dir --daemon")).is_ok_and(|cli| cli.role == Role::Window));
    }

    #[test]
    fn a_folder_that_looks_like_a_flag_follows_the_double_dash() {
        assert_eq!(parse(args("-- --daemon")).unwrap().folder.as_deref(), Some("--daemon"));
        assert_eq!(parse(args("--daemon --")).unwrap(), Cli { role: Role::Daemon, ..Cli::default() });
    }

    #[test]
    fn what_the_line_cannot_mean_is_refused() {
        assert_eq!(parse(args("--verbose")), Err(CliError::UnknownOption("--verbose".into())));
        assert_eq!(parse(args("a b")), Err(CliError::ExtraArgument("b".into())));
        assert_eq!(parse(args("--state-dir")), Err(CliError::MissingValue("--state-dir".into())));
        assert_eq!(parse(args("--stop --tray")), Err(CliError::Conflict("--stop".into(), "--tray".into())));
        assert_eq!(parse(args("--status src")), Err(CliError::NoFolderWith("--status".into())));
        assert_eq!(parse(args("--status")).unwrap().role, Role::Status);
        assert_eq!(parse(args("--revoke abc")), Err(CliError::RevokeAlone));
        assert_eq!(parse(args("--devices --revoke")), Err(CliError::MissingValue("--revoke".into())));
        let cli = parse(args("--devices --revoke=abc")).unwrap();
        assert_eq!((cli.role, cli.revoke.as_deref()), (Role::Devices, Some("abc")));
    }
}
