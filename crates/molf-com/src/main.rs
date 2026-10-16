//! `molf.com`: `molf` typed in a terminal on Windows.
//!
//! A program is a console program or a window program, and both are wrong
//! for one of molf's two lives: a console program started from a shortcut
//! opens a console beside its window; a window program started from a
//! terminal prints nothing and is not waited for. So there are two:
//! `molf.exe`, the window's, for shortcuts, the tray and the autostart, and
//! this one, which a terminal finds first.
//!
//! It runs `molf.exe` beside it with the same arguments. For a command —
//! `--status`, `--stop`, `--pair`, `--devices` — it waits, `molf.exe` speaks
//! on this console, and its exit code is this one's. For the window — `molf`,
//! `molf DIR` — it waits only until the window is up (`WaitForInputIdle`) or
//! `molf.exe` has left: a folder that is not there, an option it does not
//! know, or a window opened by the molf already running (A4) end it at once,
//! with its word on this console and its code. Then the prompt comes back
//! and the window goes on.

fn main() {
    #[cfg(windows)]
    std::process::exit(run());
    #[cfg(not(windows))]
    {
        eprintln!("molf-com is `molf.com` on Windows; elsewhere `molf` is one program");
        std::process::exit(2);
    }
}

/// The flags of a command role (`molf/src/main.rs`): a command is waited
/// for, the window is not.
#[cfg(any(windows, test))]
const COMMANDS: &[&str] = &["--status", "--stop", "--pair", "--devices"];

/// Whether `args` ask for a command rather than the window. Only flags
/// before a `--` count; after it everything is a folder.
#[cfg(any(windows, test))]
fn is_command(args: &[std::ffi::OsString]) -> bool {
    args.iter().take_while(|arg| *arg != "--").any(|arg| arg.to_str().is_some_and(|arg| COMMANDS.contains(&arg)))
}

#[cfg(windows)]
fn run() -> i32 {
    use std::{
        os::windows::io::AsRawHandle,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::WAIT_TIMEOUT,
        System::Threading::WaitForInputIdle,
    };
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let Ok(me) = std::env::current_exe() else {
        eprintln!("molf: cannot name this program");
        return 2;
    };
    let window = me.with_file_name("molf.exe");
    let mut molf = Command::new(&window);
    molf.args(&args);
    if is_command(&args) {
        return match molf.status() {
            Ok(status) => status.code().unwrap_or(1),
            Err(error) => {
                eprintln!("molf: {}: {error}", window.display());
                2
            }
        };
    }
    // The window keeps no pipe of whoever ran `molf` — `molf | more` would
    // wait for its end — but it may keep the console: what it says before
    // it is up is said there.
    let stderr = if stderr_is_console() { Stdio::inherit() } else { Stdio::null() };
    let mut child = match molf.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr).spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("molf: {}: {error}", window.display());
            return 2;
        }
    };
    // Long enough for a first start on a cold machine, which builds a
    // daemon's world before the first frame.
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return status.code().unwrap_or(1);
        }
        // SAFETY: the handle of a child we own, a bounded wait.
        match unsafe { WaitForInputIdle(child.as_raw_handle(), 100) } {
            0 => return 0,
            WAIT_TIMEOUT => {}
            // Not a program with a message queue yet, or gone: look again.
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    0
}

/// Whether this program's standard error is a console rather than a pipe
/// or a file.
#[cfg(windows)]
fn stderr_is_console() -> bool {
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_TYPE_CHAR, GetFileType},
        System::Console::{GetStdHandle, STD_ERROR_HANDLE},
    };
    // SAFETY: plain queries of this process's own handle.
    unsafe { GetFileType(GetStdHandle(STD_ERROR_HANDLE)) == FILE_TYPE_CHAR }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<std::ffi::OsString> {
        line.split_whitespace().map(Into::into).collect()
    }

    #[test]
    fn a_command_is_told_from_the_window() {
        assert!(is_command(&args("--status")));
        assert!(is_command(&args("--config-dir C:\\c --stop")));
        assert!(!is_command(&args("")));
        assert!(!is_command(&args("src")));
        assert!(!is_command(&args("-- --status")), "a folder named so");
    }
}
