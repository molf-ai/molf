//! `molf --status` and `molf --stop` (TR8): the daemon from a terminal, where
//! there is no tray. Both connect as watchers — neither starts a daemon, and
//! neither keeps one that was about to leave.

use std::{sync::mpsc::channel, time::Duration};

use molf_client::{Client, Event};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, Encoding};

use crate::t;

/// How long an answer may take. The daemon answers these at once; a daemon
/// that does not is itself the news.
const ANSWER: Duration = Duration::from_secs(5);

/// How long `--stop` waits for the daemon to be gone: its own wait for the
/// shells (DM4) plus the time to write what it holds.
const GONE: Duration = Duration::from_secs(10);

/// 0 — running, 1 — not running, 2 — running and not answering.
pub fn status(dirs: &Dirs) -> i32 {
    let Some((client, _)) = connect(dirs) else {
        println!("{}", t!("cli-daemon-not-running"));
        return 1;
    };
    match client.call_blocking(Call::ListSessions, ANSWER) {
        CallResult::Sessions { sessions } => {
            println!("{}", t!("cli-daemon-running", count = sessions.len()));
            0
        }
        other => {
            // What came instead is for `MOLF_LOG`, not for the person (rule 3
            // of AGENTS.md: no fragments in a catalogue slot).
            tracing::debug!(?other, "the daemon answered ListSessions with something else");
            eprintln!("{}", t!("cli-daemon-no-answer"));
            2
        }
    }
}

/// A daemon that is not there is success with nothing to do (DM22 in the
/// archive): the person wanted it gone, and it is.
pub fn stop(dirs: &Dirs) -> i32 {
    let Some((client, closed)) = connect(dirs) else {
        println!("{}", t!("cli-daemon-not-running"));
        return 0;
    };
    client.send(Call::Shutdown);
    // Returns once the daemon is really gone, so that `molf --stop && molf`
    // starts a new one rather than finding the old one on its way out.
    if closed.recv_timeout(GONE).is_ok() {
        println!("{}", t!("cli-daemon-stopped"));
        0
    } else {
        eprintln!("{}", t!("cli-daemon-not-stopped"));
        2
    }
}

fn connect(dirs: &Dirs) -> Option<(std::sync::Arc<Client>, std::sync::mpsc::Receiver<()>)> {
    let name = format!("molf-cli/{}", env!("CARGO_PKG_VERSION"));
    let (framed, hello) = molf_client::connect_watcher(&dirs.socket(), Encoding::MessagePack, &name).ok()?;
    let (closed, gone) = channel();
    let client = Client::start(
        framed,
        hello,
        Box::new(move |event| {
            if let Event::Closed { .. } = event {
                let _ = closed.send(());
            }
        }),
    )
    .ok()?;
    Some((client, gone))
}
