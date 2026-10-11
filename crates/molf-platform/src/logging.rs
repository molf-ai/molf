//! Where diagnostics go (D102). Every crate emits `tracing` events; this is
//! the one place a subscriber is installed, once per process, the window's
//! and `molf-server`'s alike. It writes to stderr, which for the daemon
//! becomes `daemon.log` the moment it detaches, because detaching redirects
//! the descriptor and not the writer.
//!
//! What gets through is `MOLF_LOG`, in the syntax of `RUST_LOG` (`debug`,
//! `molf_daemon=debug,molf_session::pty=trace`). The variable has a name of
//! its own on purpose: the daemon's environment is inherited by every pty it
//! opens, so a `RUST_LOG` set for molf would be seen by every Rust program a
//! person runs inside it.

use std::io::IsTerminal;

use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

pub const ENV: &str = "MOLF_LOG";

pub enum Role {
    Daemon,
    Window,
}

pub fn init(role: Role) {
    let filter = match std::env::var(ENV) {
        Ok(spec) => spec.parse::<Targets>().unwrap_or_else(|error| {
            // Said plainly: the subscriber that would carry a warning is
            // what is being built.
            eprintln!("{ENV} ignored: {error}");
            default_filter()
        }),
        Err(_) => default_filter(),
    };
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        // The daemon's stderr is a file even when it starts from a terminal.
        .with_ansi(matches!(role, Role::Window) && std::io::stderr().is_terminal())
        // The daemon does its work on named threads (accept, connection,
        // pump, clock); the name says which one a line came from.
        .with_thread_names(true);
    // `init` also routes the `log` records of GPUI and the other crates that
    // use it into the same subscriber.
    tracing_subscriber::registry().with(filter).with(layer).init();
}

/// Ours at `info`, everyone else's at `warn`. A directive's target is a
/// prefix, so `molf` covers `molf_daemon`, `molf_session` and the rest.
fn default_filter() -> Targets {
    Targets::new().with_default(LevelFilter::WARN).with_target("molf", LevelFilter::INFO)
}

#[cfg(test)]
mod tests {
    use tracing::Level;

    use super::*;

    #[test]
    fn the_default_covers_every_molf_crate_by_prefix() {
        let filter = default_filter();
        assert!(filter.would_enable("molf::gui::shell", &Level::INFO));
        assert!(filter.would_enable("molf_daemon::hub", &Level::INFO));
        assert!(!filter.would_enable("molf_session::pty", &Level::DEBUG));
        assert!(filter.would_enable("gpui_kit::platform", &Level::WARN));
        assert!(!filter.would_enable("gpui_kit::platform", &Level::INFO));
    }

    #[test]
    fn a_directive_reads_like_rust_log() {
        let filter: Targets = "warn,molf_session::pty=trace".parse().unwrap();
        assert!(filter.would_enable("molf_session::pty", &Level::TRACE));
        assert!(!filter.would_enable("molf_session", &Level::INFO));
    }
}
