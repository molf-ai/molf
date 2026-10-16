//! `claude.exe`, `codex.exe` inside a molf terminal on Windows: a copy of
//! this program standing first on the session's `PATH` (D270). It does what
//! the `/bin/sh` shim does on the other systems (molf-agents, `shim.rs`) —
//! finds the real CLI further down `PATH`, adds molf's hooks for this one run
//! and starts it — and, there being no `exec`, waits for it and hands its exit
//! code back whole.

#[cfg(windows)]
mod windows;

fn main() {
    #[cfg(windows)]
    std::process::exit(windows::run());
    #[cfg(not(windows))]
    {
        eprintln!("molf-shim stands in for an agent CLI on Windows; on this system molf's shim is a /bin/sh script");
        std::process::exit(2);
    }
}
