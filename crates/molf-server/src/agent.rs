//! What a session's agent is doing (S7, S8): the reducer from what the
//! program reports about itself (OSC 7501, D297) to what the list shows.
//!
//! Pure: the hub hands in what the pty said, one event at a time, so the
//! rules can be tested without a pty.

use molf_proto::{AgentInfo, AgentState};
use molf_session::{ProgramStatus, StatusState};

#[derive(Debug, Default)]
pub struct AgentTrack {
    agent: Option<AgentInfo>,
}

impl AgentTrack {
    pub fn info(&self) -> Option<&AgentInfo> {
        self.agent.as_ref()
    }

    /// The program that reported, as it calls itself (`claude-code`,
    /// `codex`); `None` when nothing reports or it gave no name.
    pub fn app(&self) -> Option<&str> {
        self.agent.as_ref().map(|agent| agent.name.as_str()).filter(|name| !name.is_empty())
    }

    /// A new process in the session: whatever agent ran in the old one is
    /// not in the new one (D62).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The session's process ended.
    pub fn exited(&mut self) {
        self.agent = None;
    }

    /// One report. Only the root record is the program itself; a child
    /// record — a subagent, a background task — is the program's detail, and
    /// the list shows sessions, not their insides. Returns whether what is
    /// shown changed.
    pub fn status(&mut self, report: &ProgramStatus) -> bool {
        if report.id.is_some() {
            return false;
        }
        let before = self.agent.clone();
        if report.state == StatusState::Clear {
            self.agent = None;
            return before.is_some();
        }
        // Each report replaces its record whole, so a missing `app` is no
        // name, not the old one; but a record that names nobody is still the
        // same program's, and keeps what was seen of it.
        let name = report.app.clone().unwrap_or_default();
        let mut agent = before.clone().filter(|a| a.name == name).unwrap_or(AgentInfo {
            name,
            state: AgentState::Present,
            what: None,
            seen: true,
        });
        match report.state {
            // At rest. A finished turn stays finished until seen: Codex says
            // `idle` at the first key after `done`, and a key is not a look.
            StatusState::Idle => {
                if agent.state != AgentState::Done || agent.seen {
                    agent.state = AgentState::Present;
                    agent.what = None;
                    agent.seen = true;
                }
            }
            StatusState::Working => {
                agent.state = AgentState::Working;
                agent.what = None;
                agent.seen = true;
            }
            StatusState::Blocked => {
                // Claude Code says what it asks; Codex only what kind of
                // thing. The same request again is not a new request for
                // attention (S11): `seen` survives a repeated report.
                let what = report.msg.clone().or_else(|| report.kind.clone());
                if agent.state != AgentState::Waiting || agent.what != what {
                    agent.seen = false;
                }
                agent.state = AgentState::Waiting;
                agent.what = what;
            }
            // A failed turn is a finished one to the person: something to
            // look at (D297, допущение).
            StatusState::Done | StatusState::Error => {
                if agent.state != AgentState::Done {
                    agent.seen = false;
                }
                agent.state = AgentState::Done;
                agent.what = None;
            }
            StatusState::Clear => unreachable!("handled above"),
        }
        self.agent = Some(agent);
        self.agent != before
    }

    /// A shell prompt began (OSC 133 A). Working and blocked records end
    /// there, idle ones too; a finished turn nobody has seen survives it
    /// (the protocol's rule) and goes at the first prompt after it was seen.
    pub fn prompt(&mut self) -> bool {
        let keep = self.agent.as_ref().is_some_and(|a| a.state == AgentState::Done && !a.seen);
        if keep || self.agent.is_none() {
            return false;
        }
        self.agent = None;
        true
    }

    /// The person looked (P36).
    pub fn mark_seen(&mut self) -> bool {
        match self.agent.as_mut() {
            Some(agent) if !agent.seen => {
                agent.seen = true;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(state: StatusState) -> ProgramStatus {
        ProgramStatus {
            id: None,
            state,
            kind: None,
            app: Some("claude-code".into()),
            progress: None,
            title: None,
            msg: None,
        }
    }

    fn blocked(msg: &str) -> ProgramStatus {
        ProgramStatus { kind: Some("permission".into()), msg: Some(msg.into()), ..report(StatusState::Blocked) }
    }

    fn state(track: &AgentTrack) -> Option<(AgentState, bool)> {
        track.info().map(|a| (a.state, a.seen))
    }

    #[test]
    fn a_turn_goes_from_working_to_done_unseen_and_seen_on_a_look() {
        let mut track = AgentTrack::default();
        assert!(track.status(&report(StatusState::Idle)));
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        assert_eq!(track.app(), Some("claude-code"));
        assert!(track.status(&report(StatusState::Working)));
        assert!(track.status(&report(StatusState::Done)));
        assert_eq!(state(&track), Some((AgentState::Done, false)));
        assert!(track.mark_seen());
        assert!(!track.mark_seen(), "seen once is seen");
    }

    #[test]
    fn the_same_request_again_keeps_seen_and_a_new_one_asks_again() {
        let mut track = AgentTrack::default();
        track.status(&blocked("Allow Bash?"));
        assert_eq!(track.info().unwrap().what.as_deref(), Some("Allow Bash?"));
        assert!(track.mark_seen());
        assert!(!track.status(&blocked("Allow Bash?")), "a repeated report is not news");
        assert_eq!(state(&track), Some((AgentState::Waiting, true)));
        track.status(&blocked("Allow Edit?"));
        assert_eq!(state(&track), Some((AgentState::Waiting, false)));
    }

    #[test]
    fn a_kind_stands_in_for_a_missing_question() {
        let mut track = AgentTrack::default();
        let codex =
            ProgramStatus { app: Some("codex".into()), kind: Some("question".into()), ..report(StatusState::Blocked) };
        track.status(&codex);
        assert_eq!(track.info().unwrap().what.as_deref(), Some("question"));
    }

    #[test]
    fn idle_ends_working_but_leaves_an_unseen_done_and_an_error_is_done() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Working));
        track.status(&report(StatusState::Idle));
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        track.status(&report(StatusState::Error));
        track.status(&report(StatusState::Idle));
        assert_eq!(state(&track), Some((AgentState::Done, false)));
        track.mark_seen();
        track.status(&report(StatusState::Idle));
        assert_eq!(state(&track), Some((AgentState::Present, true)));
    }

    #[test]
    fn clear_ends_it_and_child_records_change_nothing() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Working));
        let child = ProgramStatus { id: Some("task-1".into()), ..report(StatusState::Done) };
        assert!(!track.status(&child));
        assert_eq!(state(&track), Some((AgentState::Working, true)));
        assert!(track.status(&report(StatusState::Clear)));
        assert!(track.info().is_none());
    }

    #[test]
    fn a_prompt_ends_all_but_an_unseen_finished_turn() {
        let mut track = AgentTrack::default();
        track.status(&blocked("Allow Bash?"));
        assert!(track.prompt());
        assert!(track.info().is_none());
        track.status(&report(StatusState::Done));
        assert!(!track.prompt(), "nobody saw it finish");
        assert!(track.mark_seen());
        assert!(track.prompt());
        assert!(!track.prompt());
    }
}
