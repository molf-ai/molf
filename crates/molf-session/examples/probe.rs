//! The program the session tests run in a terminal, the same on every system
//! (`src/tests/mod.rs`). A shell would do the same on Unix, but `cmd.exe` is
//! no `sh`, and a test that checks what the session did with output should
//! not be about which shell printed it.
//!
//! Its arguments are steps, done in order:
//!
//! - `print TEXT` — writes TEXT, with `\e`, `\a`, `\n` and `\\` read as
//!   escape, bell, newline and a backslash;
//! - `lines FROM TO` — one number a line, as `seq`;
//! - `size` — the terminal's size, `ROWS COLS` and a newline;
//! - `pixels` — the terminal's size in pixels as the system tells it,
//!   `HEIGHT WIDTH` and a newline; zeros where it tells none (Windows);
//! - `read-line` — waits for a line of input;
//! - `sleep SECONDS` — waits, printing nothing;
//! - `leave-child SECONDS` — starts another probe that sleeps that long with
//!   this one's terminal, and does not wait for it;
//! - `exit CODE` — leaves with that code.
//!
//! Without `exit` it leaves with 0 after the last step.

use std::io::{BufRead, Write};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut out = std::io::stdout();
    terminal::prepare();
    while let Some(step) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{step} needs a value"));
        match step.as_str() {
            "print" => {
                out.write_all(unescape(&value()).as_bytes()).unwrap();
                out.flush().unwrap();
            }
            "lines" => {
                let (from, to): (u64, u64) = (value().parse().unwrap(), value().parse().unwrap());
                for n in from..=to {
                    writeln!(out, "{n}").unwrap();
                }
                out.flush().unwrap();
            }
            "size" => {
                let (rows, cols) = terminal::size();
                writeln!(out, "{rows} {cols}").unwrap();
                out.flush().unwrap();
            }
            "pixels" => {
                let (height, width) = terminal::pixels();
                writeln!(out, "{height} {width}").unwrap();
                out.flush().unwrap();
            }
            "read-line" => {
                let mut line = String::new();
                std::io::stdin().lock().read_line(&mut line).unwrap();
            }
            "sleep" => std::thread::sleep(std::time::Duration::from_secs(value().parse().unwrap())),
            "leave-child" => {
                let me = std::env::current_exe().unwrap();
                // Left behind on purpose: that is the step.
                #[allow(clippy::zombie_processes)]
                std::process::Command::new(me).args(["sleep", &value()]).spawn().unwrap();
            }
            "exit" => std::process::exit(value().parse().unwrap()),
            other => panic!("no step {other:?}"),
        }
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('e') => out.push('\x1b'),
            Some('a') => out.push('\x07'),
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(other) => panic!("no escape \\{other}"),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(unix)]
mod terminal {
    pub fn prepare() {}

    pub fn size() -> (u16, u16) {
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: a winsize for the call to fill, on our own stdout.
        unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) };
        (size.ws_row, size.ws_col)
    }

    pub fn pixels() -> (u16, u16) {
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: as `size`.
        unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) };
        (size.ws_ypixel, size.ws_xpixel)
    }
}

#[cfg(windows)]
mod terminal {
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleScreenBufferInfo,
        GetStdHandle, STD_OUTPUT_HANDLE, SetConsoleMode,
    };

    /// Sequences are written as sequences, not as text: a console program
    /// asks for that, as every VT-speaking Windows program does.
    pub fn prepare() {
        // SAFETY: plain calls on our own standard output.
        unsafe {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut mode = 0;
            if GetConsoleMode(out, &mut mode) != 0 {
                SetConsoleMode(out, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }

    pub fn size() -> (u16, u16) {
        // SAFETY: a struct for the call to fill, on our own standard output.
        unsafe {
            let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info);
            let window = info.srWindow;
            ((window.Bottom - window.Top + 1) as u16, (window.Right - window.Left + 1) as u16)
        }
    }

    /// A console has no size in pixels to ask for.
    pub fn pixels() -> (u16, u16) {
        (0, 0)
    }
}
