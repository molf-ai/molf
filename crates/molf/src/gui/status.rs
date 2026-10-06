//! What a session is doing, in words, the same everywhere it is said: the
//! second line of a row, the menu bar extra, the palette, a notification —
//! and the iPhone's `Status.swift`, which says it the same way.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use molf_proto::{AgentState, Ask, SessionInfo};

use crate::t;

/// A blue dot: an agent waits, or finished a turn nobody has looked at.
pub fn needs_you(info: &SessionInfo) -> bool {
    info.agent.as_ref().is_some_and(|agent| match agent.state {
        AgentState::Waiting => true,
        AgentState::Done => !agent.seen,
        _ => false,
    })
}

pub fn working(info: &SessionInfo) -> bool {
    info.agent.as_ref().is_some_and(|agent| agent.state == AgentState::Working)
}

/// The agent's state when there is one worth saying, the folder otherwise.
pub fn line(info: &SessionInfo, home: Option<&std::path::Path>) -> String {
    agent_line(info, SystemTime::now()).unwrap_or_else(|| info.cwd.display_from(home))
}

fn agent_line(info: &SessionInfo, now: SystemTime) -> Option<String> {
    let agent = info.agent.as_ref()?;
    Some(match agent.state {
        AgentState::Waiting => match &agent.ask {
            Some(Ask::Edit(path)) => t!("status-asks-to-edit", file = file_name(path)),
            Some(Ask::Run(command)) => t!("status-asks-to-run", command = command.clone()),
            None => t!("status-waiting"),
        },
        AgentState::Working => t!("status-working"),
        AgentState::Done => match agent.since {
            Some(since) => finished(now.duration_since(UNIX_EPOCH + Duration::from_secs(since)).unwrap_or_default()),
            None => t!("status-finished"),
        },
        AgentState::Present | AgentState::Unknown => return None,
    })
}

fn finished(ago: Duration) -> String {
    let minutes = ago.as_secs() / 60;
    match minutes {
        0 => t!("status-finished-now"),
        1..60 => t!("status-finished-minutes", minutes = minutes),
        60..1440 => {
            let hours = minutes / 60;
            t!("status-finished-hours", hours = hours)
        }
        _ => t!("status-finished"),
    }
}

fn file_name(path: &str) -> String {
    path.rsplit('/').find(|part| !part.is_empty()).unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use molf_proto::{AgentInfo, SessionId, WirePath};

    use super::*;

    fn session(state: AgentState, ask: Option<Ask>, since: Option<u64>, seen: bool) -> SessionInfo {
        SessionInfo {
            id: SessionId(1),
            incarnation: 1,
            name: "fix the tests".into(),
            user_name: None,
            cwd: WirePath::new("/home/me/molf"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Default::default(),
            agent: Some(AgentInfo { name: "claude".into(), state, what: None, seen, ask, since, chat: false }),
            history_lost: false,
            pinned: false,
            resume: None,
            progress: None,
        }
    }

    #[test]
    fn a_question_names_what_it_asks_about() {
        crate::i18n::select("en");
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let edit =
            session(AgentState::Waiting, Some(Ask::Edit("crates/molf-daemon/src/remote.rs".into())), None, false);
        assert_eq!(agent_line(&edit, now).unwrap(), "Asks to edit remote.rs");
        let run = session(AgentState::Waiting, Some(Ask::Run("cargo test".into())), None, true);
        assert_eq!(agent_line(&run, now).unwrap(), "Asks to run cargo test");
        let done = session(AgentState::Done, None, Some(10_000 - 4 * 60 - 5), false);
        assert_eq!(agent_line(&done, now).unwrap(), "Finished · 4 min ago");
        assert!(needs_you(&done) && needs_you(&run));
        assert!(!needs_you(&session(AgentState::Done, None, None, true)));
        let quiet = session(AgentState::Present, None, None, false);
        assert_eq!(line(&quiet, Some(std::path::Path::new("/home/me"))), "~/molf");
    }
}
