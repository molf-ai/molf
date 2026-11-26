//! molf: one executable, several roles (A1).
//!
//!   molf [DIR]      the window: connect to the daemon (start one if none
//!                   answers), restore the windows, and with DIR open one more
//!                   with a terminal in that folder; with no display to draw
//!                   on, the request goes to the window that has one, and
//!                   with none an error names `molf-server daemon` (D317)
//!   molf --tray     the icon in the system tray; the daemon starts it (TR2)
//!   molf --status   whether the daemon runs, and with how many sessions
//!   molf --stop     stop the daemon and every session in it (DM4)
//!   molf --stop-all the window, asking whether to shut down the daemon: how
//!                   the tray asks while a program runs
//!   molf --restart  replace the daemon with this build's, the sessions
//!                   kept (DM13–DM20)
//!   molf --pair     show a code for pairing a phone (MB4); starts the
//!                   daemon when none answers, as the window does
//!   molf --devices  the paired phones; with --revoke FINGERPRINT, forget one
//!
//! Every role takes `--config-dir`, `--state-dir`, `--runtime-dir`,
//! `--support-dir` and `--cache-dir`, so a test never touches the person's own files. The window also takes `--json`:
//! it speaks JSON to the daemon instead of MessagePack (PR1), so a captured
//! conversation can be read by eye.

// On Windows the window is a program of the desktop: started from a
// shortcut it opens no console beside it. In a terminal `molf` is `molf.com`
// (the `molf-com` crate), which runs this one; a command role attaches to
// the console of whoever started it (`attach_console`).
#![cfg_attr(windows, windows_subsystem = "windows")]

// GPUI's derives and macros expand to `gpui::…` paths; the Kit re-exports
// GPUI and documents this alias as the way its output resolves without
// GPUI as a dependency of its own.
extern crate gpui_kit as gpui;

mod askpass;
mod errors;
mod gui;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod handoff;
mod i18n;
mod tray;

use molf_platform::{Dirs, logging};

/// The flags that take a directory; `Dirs` reads them.
const DIR_FLAGS: &[&str] = &["--config-dir", "--state-dir", "--runtime-dir", "--support-dir", "--cache-dir"];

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
    /// `--stop-all`: the window asks whether to shut down the daemon (the
    /// tray's way to a question, DM4).
    stop_all: bool,
}

/// What this process is. The flags that choose one exclude each other.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Role {
    #[default]
    Window,
    Tray,
    Status,
    Stop,
    Restart,
    Pair,
    Devices,
}

const ROLE_FLAGS: &[(&str, Role)] = &[
    ("--tray", Role::Tray),
    ("--status", Role::Status),
    ("--stop", Role::Stop),
    ("--restart", Role::Restart),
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
        } else if arg == "--stop-all" {
            cli.stop_all = true;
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
    // `ssh`'s question for another host (D201): the argument is the
    // question, not a folder, and nothing else of the window runs.
    if std::env::var_os(askpass::VARIABLE).is_some() {
        // Its stderr is `ssh`'s, whose last line the window shows as what
        // `ssh` said: quiet unless a developer turned the log on.
        if std::env::var_os(logging::ENV).is_some() {
            logging::init(logging::Role::Window);
        }
        std::process::exit(askpass::run(std::env::args().skip(1).collect::<Vec<_>>().join(" ")));
    }
    let cli = match parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(error) => {
            attach_console();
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
    // The tray is a child of the daemon's worker, and whatever the worker or
    // a library under it left open without `CLOEXEC` would live here as long
    // as the tray does, as the daemon closes it after `setsid` (DM2, D153).
    // First thing, while nothing of the tray's own is open.
    #[cfg(unix)]
    if cli.role == Role::Tray {
        molf_platform::fds::close_above_stderr();
    }
    // The tray writes where the daemon that started it does: its stderr is
    // the daemon's log.
    logging::init(match cli.role {
        Role::Tray => logging::Role::Daemon,
        Role::Window | Role::Status | Role::Stop | Role::Restart | Role::Pair | Role::Devices => logging::Role::Window,
    });
    let dirs = Dirs::resolve(&cli.dir_flags);

    match cli.role {
        Role::Tray => {
            i18n::follow_system_language();
            std::process::exit(tray::run(dirs));
        }
        Role::Status => hand_over("status", &dirs, None),
        Role::Stop => hand_over("stop", &dirs, None),
        Role::Restart => hand_over("restart", &dirs, None),
        Role::Pair => hand_over("pair", &dirs, None),
        Role::Devices => hand_over("devices", &dirs, cli.revoke.as_deref()),
        Role::Window => {}
    }

    i18n::follow_system_language();
    // A path that does not resolve is an error here and now — never a window
    // in the home folder under another name (A1). Relative to where molf was
    // started.
    let cwd = match cli.folder {
        None => None,
        Some(typed) => match molf_platform::system::canonical(&typed).ok().filter(|dir| dir.is_dir()) {
            Some(dir) => Some(dir),
            None => {
                attach_console();
                eprintln!("{}", t!("cli-no-such-folder", path = typed));
                std::process::exit(2);
            }
        },
    };
    // GPUI with neither a Wayland nor an X display runs headless: windows
    // "open" with no surface and the process lives on. Such a window would
    // take the seat (A4) and every later `molf` — a key binding, the tray's
    // Shut down daemon — would hand its request to a window nobody can see (D317).
    // Asked of GPUI itself, so the answer is the one it acts on. Here the
    // request goes to the window that has a display, if one holds the seat
    // (D323); nothing is started either way.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if gpui::guess_compositor() == "Headless" {
        std::process::exit(handoff::run(&dirs, cwd, cli.stop_all));
    }
    // Explorer, the Dock, a launcher or the tray start the window in a
    // folder of their own — System32, the folder of the exe, `/` on macOS —
    // which means nothing to the person: the first terminal opens at home,
    // as an empty window's does (S5, D282, D357). From a terminal, where
    // `molf` was typed is meant.
    if !started_from_a_terminal()
        && let Some(home) = &dirs.home
    {
        let _ = std::env::set_current_dir(home);
    }
    std::process::exit(gui::run(dirs, cwd, cli.stop_all, cli.json));
}

/// Whether a person typed `molf` in a terminal: one of the standard
/// handles is it. The Dock, Finder, a desktop launcher and the tray hand
/// over none — the tray gives a null stdin, launchd a null everything.
/// Asked of all three because `molf &` or `molf < file` keeps only some.
#[cfg(not(windows))]
fn started_from_a_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() || std::io::stdout().is_terminal() || std::io::stderr().is_terminal()
}

/// Whether whoever started this window program has a console: `molf.com`,
/// or a shell under ConPTY that ran `molf.exe` by that name. Explorer,
/// shortcuts and the daemon have none. Asked by attaching and letting go.
#[cfg(windows)]
fn started_from_a_terminal() -> bool {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, FreeConsole};
    // SAFETY: plain calls; the window holds no console before or after.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return false;
        }
        FreeConsole();
    }
    true
}

/// A window program on Windows has no console; a command role speaks to
/// the one of whoever started it — `molf.com`, or a shell that ran
/// `molf.exe` by that name (Git Bash looks for `.exe`, spec/windows.md). Its
/// standard handles then are that console's, and so are those of the
/// `molf-server` it hands over to.
fn attach_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
            Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
            System::Console::{
                ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
                STD_OUTPUT_HANDLE, SetStdHandle,
            },
        };
        // SAFETY: plain calls; failing, this process stays without a console.
        unsafe {
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                return;
            }
            // A handle the starter gave — `molf --status > file` — stays;
            // one it did not give becomes the console's.
            for (which, name) in
                [(STD_INPUT_HANDLE, "CONIN$"), (STD_OUTPUT_HANDLE, "CONOUT$"), (STD_ERROR_HANDLE, "CONOUT$")]
            {
                let given = GetStdHandle(which);
                if given.is_null() || given == INVALID_HANDLE_VALUE {
                    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
                    let console = CreateFileW(
                        name.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        std::ptr::null(),
                        OPEN_EXISTING,
                        0,
                        std::ptr::null_mut(),
                    );
                    if console != INVALID_HANDLE_VALUE {
                        SetStdHandle(which, console);
                    }
                }
            }
        }
    }
}

/// The commands without a window are `molf-server`'s, so that a server has
/// them too; `molf --status` is the same command, run from beside the window
/// with the same directories. Replaces this process: the exit code and the
/// terminal are the server's. Windows has no `exec`: the server is waited
/// for, and its code is this process's.
fn hand_over(command: &str, dirs: &Dirs, revoke: Option<&str>) -> ! {
    use molf_client::daemon::{NoServer, server_beside_exe};
    attach_console();
    let failed = match server_beside_exe() {
        Ok(server) => {
            let mut run = std::process::Command::new(server);
            // What the server says then names `molf --stop`, the command
            // the person knows, not its own.
            run.arg(command).arg("--via-molf").args(dirs.as_args());
            if let Some(fingerprint) = revoke {
                run.args(["--revoke", fingerprint]);
            }
            NoServer::NoExecutable(molf_platform::process::exec(&mut run))
        }
        Err(error) => error,
    };
    i18n::follow_system_language();
    // Each reason a whole sentence of the catalogue (AGENTS.md, rule 3):
    // a missing file is not an error slotted into another sentence.
    let said = match failed {
        NoServer::Missing(path) => t!("cli-server-missing", path = path.display().to_string()),
        NoServer::NoExecutable(error) => t!("cli-no-server", error = error.to_string()),
    };
    eprintln!("{said}");
    std::process::exit(2)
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
        assert!(parse(args("--runtime-dir --tray")).is_ok_and(|cli| cli.role == Role::Window));
    }

    #[test]
    fn a_folder_that_looks_like_a_flag_follows_the_double_dash() {
        assert_eq!(parse(args("-- --tray")).unwrap().folder.as_deref(), Some("--tray"));
        assert_eq!(parse(args("--tray --")).unwrap(), Cli { role: Role::Tray, ..Cli::default() });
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
