//! `ctl wait`: until a session's agent is idle — or working.
//!
//! The agent's hooks are the word that counts (S7): at its prompt, done,
//! or waiting for a person is idle; in a turn is working. A session with no
//! agent, or one whose agent gives no signal (`unknown`), has only its
//! terminal to go by: quiet for a while is idle, printing is working —
//! what an agent's interface does too, its spinner turning while it works.

use std::time::{Duration, Instant};

use molf_client::Event;
use molf_proto::{AgentState, Call, CallResult, SessionInfo, Update};
use serde_json::json;

use super::{
    Answer, Failure,
    args::Until,
    conn::{self, Conn},
};
use crate::t;

/// How often the clock is looked at between events.
const TICK: Duration = Duration::from_millis(100);

/// What decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Agent,
    Terminal,
}

/// Whether `info` is as `until` asks. `printed` is when its terminal last
/// printed since the wait began — `None` while it has not.
pub fn judge(
    info: &SessionInfo,
    until: Until,
    printed: Option<Duration>,
    quiet: Duration,
    waited: Duration,
) -> (bool, By) {
    let (idle, by) = match info.agent.as_ref().filter(|agent| agent.state != AgentState::Unknown) {
        Some(agent) => (agent.state != AgentState::Working, By::Agent),
        // Nothing printed since the wait began counts from its start.
        None => (printed.unwrap_or(waited) >= quiet, By::Terminal),
    };
    let working = match by {
        By::Agent => !idle,
        // Printing within the quiet before now, seen by this wait.
        By::Terminal => printed.is_some_and(|ago| ago < quiet),
    };
    (if until == Until::Idle { idle } else { working }, by)
}

pub fn wait(
    dirs: &molf_platform::Dirs,
    id: &str,
    until: Until,
    timeout: Option<Duration>,
    quiet: Duration,
) -> Result<Answer, Failure> {
    let conn = Conn::open(dirs, false)?;
    // The list as of one instant and every change after it, in order (D259).
    let sessions = match conn.call(Call::Subscribe) {
        CallResult::State(state) => state.sessions,
        other => return Err(conn::unexpected(other)),
    };
    let mut info = conn::find(sessions, id)?;
    // Screens, for the terminal's word: an observer, which moves nothing.
    conn.attach(&info, 0)?;
    let began = Instant::now();
    let mut printed: Option<Instant> = None;
    let outcome = loop {
        if !info.lifecycle.is_running() {
            break Err(conn::gone(info.id));
        }
        let (met, by) = judge(&info, until, printed.map(|at| at.elapsed()), quiet, began.elapsed());
        if met {
            break Ok((true, by));
        }
        let left = timeout.map(|timeout| timeout.saturating_sub(began.elapsed()));
        if left == Some(Duration::ZERO) {
            break Ok((false, by));
        }
        match conn.events.recv_timeout(left.map_or(TICK, |left| left.min(TICK))) {
            Ok(Event::Update(update)) => match *update {
                Update::SessionChanged { session } if session.id == info.id => info = session,
                Update::SessionRemoved { session } if session == info.id => break Err(conn::gone(info.id)),
                Update::Screen { delta } if delta.session == info.id => printed = Some(Instant::now()),
                _ => {}
            },
            Ok(Event::Closed { .. }) => break Err(Failure::new("no_daemon", 2, t!("cli-daemon-gone"))),
            Err(_) => {}
        }
    };
    conn.close();
    let (met, by) = outcome?;
    let agent = info.agent.as_ref();
    let value = json!({
        "id": info.id.to_string(),
        "satisfied": met,
        "until": if until == Until::Idle { "idle" } else { "working" },
        "by": if by == By::Agent { "agent" } else { "terminal" },
        "state": agent.map(|agent| serde_json::to_value(agent.state).unwrap_or_default()),
        "waiting_for": agent.and_then(|agent| agent.what.clone()),
        "waited_ms": began.elapsed().as_millis() as u64,
    });
    Ok(Answer { json: value, text: String::new(), exit: if met { 0 } else { 1 } })
}

#[cfg(test)]
mod tests {
    use molf_proto::{AgentInfo, Lifecycle, SessionId, WirePath};

    use super::*;

    fn session(agent: Option<AgentState>) -> SessionInfo {
        SessionInfo {
            id: SessionId(1),
            incarnation: 1,
            name: String::new(),
            user_name: None,
            cwd: WirePath::new("/"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Lifecycle::Running,
            agent: agent.map(|state| AgentInfo { background: 0, name: "claude".into(), state, what: None, seen: true }),
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
        }
    }

    const QUIET: Duration = Duration::from_millis(1000);
    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn the_agent_s_word_counts_whatever_the_terminal_does() {
        for (state, idle) in [
            (AgentState::Present, true),
            (AgentState::Done, true),
            (AgentState::Waiting, true),
            (AgentState::Working, false),
        ] {
            let info = session(Some(state));
            // Printing a moment ago, as a spinner does, or silent for long.
            for printed in [Some(MS(10)), None] {
                assert_eq!(judge(&info, Until::Idle, printed, QUIET, MS(5000)), (idle, By::Agent), "{state:?}");
                assert_eq!(judge(&info, Until::Working, printed, QUIET, MS(5000)), (!idle, By::Agent));
            }
        }
    }

    #[test]
    fn without_an_agent_the_terminal_decides_by_its_quiet() {
        for info in [session(None), session(Some(AgentState::Unknown))] {
            assert_eq!(judge(&info, Until::Idle, Some(MS(10)), QUIET, MS(5000)), (false, By::Terminal));
            assert_eq!(judge(&info, Until::Idle, Some(MS(1500)), QUIET, MS(5000)), (true, By::Terminal));
            assert_eq!(judge(&info, Until::Idle, None, QUIET, MS(200)), (false, By::Terminal), "too soon to say");
            assert_eq!(judge(&info, Until::Idle, None, QUIET, MS(1200)), (true, By::Terminal));
            assert_eq!(judge(&info, Until::Working, None, QUIET, MS(5000)), (false, By::Terminal));
            assert_eq!(judge(&info, Until::Working, Some(MS(10)), QUIET, MS(5000)), (true, By::Terminal));
        }
    }
}
