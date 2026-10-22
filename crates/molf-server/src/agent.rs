//! What a session's agent is doing (S7, S8): the reducer from what the
//! program reports about itself (OSC 7501, D297, D299) to what the list
//! shows.
//!
//! Pure: the hub hands in what the pty said, one event at a time, so the
//! rules can be tested without a pty.

use std::collections::BTreeMap;

use molf_proto::{AgentInfo, AgentNeed, AgentState};
use molf_session::{ProgramStatus, StatusState};

/// Child records kept at most: the protocol's own floor for a terminal.
/// Only blocked ones are kept at all, so this is never reached in practice.
const MAX_CHILDREN: usize = 64;

/// Kept by the holder in the session's note (`hub::holders`): a daemon
/// after a crash shows the same state, seen or not, and does not tell of a
/// finished turn twice.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct AgentTrack {
    /// The root record: the program itself.
    root: Option<Record>,
    /// Child records that wait for the person, by id. A subagent or a
    /// background task that asks is the session asking (D299); the other
    /// states of children are the program's inside, not the list's.
    blocked: BTreeMap<String, Record>,
    /// What the list shows, derived from the two above; `seen` lives here.
    shown: Option<AgentInfo>,
    /// The process in front when the program first reported: once it is
    /// gone the program is, whether or not a prompt came to say so — over
    /// `ssh` into a host without integration, in a shell molf has none for
    /// (D301).
    process: Option<u32>,
    /// The program that reported has left — a prompt came, or its process
    /// is gone — though its record stays for the person to see: it names
    /// nothing any more, and the shell's title after it is not its.
    left: bool,
    /// A Codex `idle` that came over a finished turn nobody has seen yet:
    /// what the record becomes once seen.
    after_seen: Option<Record>,
}

/// One record as reported, after the protocol's rules.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Record {
    name: String,
    state: AgentState,
    need: Option<AgentNeed>,
    message: Option<String>,
    /// The record's own label (the protocol's `title`).
    title: Option<String>,
}

impl AgentTrack {
    pub fn info(&self) -> Option<&AgentInfo> {
        self.shown.as_ref()
    }

    /// The program that reported, as it calls itself (`claude-code`,
    /// `codex`); `None` when nothing reports or it gave no name.
    pub fn app(&self) -> Option<&str> {
        self.root.as_ref().filter(|_| !self.left).map(|root| root.name.as_str()).filter(|name| !name.is_empty())
    }

    /// The label the program gave its root record, if it gave one.
    pub fn title(&self) -> Option<&str> {
        self.root.as_ref().filter(|_| !self.left)?.title.as_deref()
    }

    /// A new process in the session, or its end: whatever agent ran is not
    /// there any more (D62).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// One report. Returns whether what is shown changed.
    pub fn status(&mut self, report: &ProgramStatus) -> bool {
        match (&report.id, report.state) {
            (None, StatusState::Clear) => {
                self.root = None;
                self.after_seen = None;
                self.blocked.clear();
            }
            (None, _) => {
                let record = record(report);
                self.left = false;
                // A finished turn stays finished until seen: Codex says
                // `idle` at the first key after `done`, and a key is not a
                // look. The `idle` is what it becomes then.
                let unseen_end = self.shown.as_ref().is_some_and(|a| ended(a.state) && !a.seen);
                match &mut self.root {
                    Some(root) if record.state == AgentState::Present && unseen_end => {
                        root.title = record.title.clone();
                        self.after_seen = Some(record);
                    }
                    _ => {
                        self.root = Some(record);
                        self.after_seen = None;
                    }
                }
            }
            (Some(id), state) => {
                // A record goes with its children: `build` clears `build/test`.
                let prefix = format!("{id}/");
                self.blocked.retain(|key, _| key != id && !key.starts_with(&prefix));
                if state == StatusState::Blocked && self.blocked.len() < MAX_CHILDREN {
                    self.blocked.insert(id.clone(), record(report));
                }
            }
        }
        self.derive()
    }

    /// The process that reports, once known.
    pub fn process(&self) -> Option<u32> {
        self.process.filter(|_| self.root.is_some())
    }

    /// Whether `report` should say which process sends it: the first one
    /// does, and later ones of the same program while the record lives do
    /// not need to look. Another program reporting is another process — a
    /// `codex` after a `claude` that died with no prompt to say so — and
    /// the dead one's pid kept for it would make its life the dead one's.
    pub fn wants_process(&self, report: &ProgramStatus) -> bool {
        let other = report.id.is_none()
            && report.app.as_deref().is_some_and(|app| self.root.as_ref().is_some_and(|root| root.name != app));
        self.process.is_none() || self.root.is_none() || self.left || other
    }

    /// The process in front as `report` came. Kept while the record lives:
    /// a later look may see one of the program's children in front (Windows
    /// names the newest descendant).
    pub fn reporting(&mut self, report: &ProgramStatus, pid: Option<u32>) {
        if self.wants_process(report) {
            self.process = pid;
        }
    }

    /// The reporting process is gone: as a prompt after it — a turn it was
    /// in the middle of failed, a finished one nobody saw stays.
    pub fn gone(&mut self) -> bool {
        self.process = None;
        self.prompt(false)
    }

    /// A shell prompt began (OSC 133 A), and `alive` says whether the
    /// process that reported still exists. Working and blocked records end
    /// there, idle ones too; a finished turn nobody has seen survives it
    /// (the protocol's rule) and goes at the first prompt after it was seen.
    ///
    /// A program that leaves says so first (`clear`, or `idle`); one that
    /// was still working or asking when the shell came back died mid-turn,
    /// and that is a turn that failed (D301), not nothing. Unless it lives:
    /// `ctrl-z` brings the prompt back over a program that is only
    /// stopped, and `fg` brings it back as it was.
    pub fn prompt(&mut self, alive: bool) -> bool {
        if alive {
            return false;
        }
        // Whatever reported has gone, and the next program that reports is
        // another one: a pid kept past here would make its life the dead
        // one's.
        self.process = None;
        self.blocked.clear();
        self.left = true;
        if let Some(root) = &mut self.root {
            // What was shown is the root's only when it is the root's state:
            // a child asking shows as the root waiting.
            let seen = self.shown.as_ref().is_some_and(|a| a.seen && a.state == root.state);
            match root.state {
                state if ended(state) && !seen => {}
                AgentState::Working | AgentState::Waiting => {
                    *root = Record { state: AgentState::Failed, need: None, message: None, ..root.clone() };
                }
                _ => self.root = None,
            }
        }
        self.derive()
    }

    /// The person looked (P36).
    pub fn mark_seen(&mut self) -> bool {
        if let Some(idle) = self.after_seen.take()
            && self.root.is_some()
        {
            self.root = Some(idle);
            return self.derive();
        }
        match self.shown.as_mut() {
            Some(agent) if !agent.seen => {
                agent.seen = true;
                true
            }
            _ => false,
        }
    }

    /// What the list shows now: the root, or — while the root does not wait
    /// itself — the first child that does, under the root's name.
    fn derive(&mut self) -> bool {
        let before = self.shown.take();
        let now = self.root.as_ref().map(|root| {
            let asking = self.blocked.values().next().filter(|_| root.state != AgentState::Waiting);
            match asking {
                Some(child) => Record {
                    name: root.name.clone(),
                    state: AgentState::Waiting,
                    need: child.need,
                    // A child says what it is by its title; its own message,
                    // when it has one, answers "what does it want" better.
                    message: child.message.clone().or_else(|| child.title.clone()),
                    title: None,
                },
                None => root.clone(),
            }
        });
        self.shown = now.map(|now| {
            // The same request again is not a new request for attention
            // (S11): `seen` survives a report that changes nothing a person
            // would look at again.
            let same = before.as_ref().filter(|b| (b.state, b.need, &b.message) == (now.state, now.need, &now.message));
            let seen = same.map_or(!asks(now.state), |b| b.seen);
            AgentInfo { name: now.name, state: now.state, need: now.need, message: now.message, seen }
        });
        self.shown != before
    }
}

/// A turn that is over: done or failed.
fn ended(state: AgentState) -> bool {
    matches!(state, AgentState::Done | AgentState::Failed)
}

/// A state the person has to look at before it counts as seen.
fn asks(state: AgentState) -> bool {
    state == AgentState::Waiting || ended(state)
}

fn record(report: &ProgramStatus) -> Record {
    let state = match report.state {
        StatusState::Idle | StatusState::Clear => AgentState::Present,
        StatusState::Working => AgentState::Working,
        StatusState::Blocked => AgentState::Waiting,
        StatusState::Done => AgentState::Done,
        StatusState::Error => AgentState::Failed,
    };
    let need = match report.kind.as_deref() {
        Some("permission") => Some(AgentNeed::Permission),
        Some("question") => Some(AgentNeed::Question),
        Some("auth") => Some(AgentNeed::Auth),
        _ => None,
    };
    Record {
        name: report.app.clone().unwrap_or_default(),
        state,
        // `kind` means something only while blocked.
        need: need.filter(|_| state == AgentState::Waiting),
        message: report.msg.clone(),
        title: report.title.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(state: StatusState) -> ProgramStatus {
        ProgramStatus { id: None, state, kind: None, app: Some("claude-code".into()), title: None, msg: None }
    }

    fn blocked(msg: &str) -> ProgramStatus {
        ProgramStatus { kind: Some("permission".into()), msg: Some(msg.into()), ..report(StatusState::Blocked) }
    }

    fn child(id: &str, state: StatusState, title: &str) -> ProgramStatus {
        ProgramStatus {
            id: Some(id.into()),
            kind: Some("question".into()),
            title: Some(title.into()),
            app: None,
            ..report(state)
        }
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
        let summary = ProgramStatus { msg: Some("Fixed the build".into()), ..report(StatusState::Done) };
        assert!(track.status(&summary));
        assert_eq!(state(&track), Some((AgentState::Done, false)));
        assert_eq!(track.info().unwrap().message.as_deref(), Some("Fixed the build"));
        assert!(track.mark_seen());
        assert!(!track.mark_seen(), "seen once is seen");
    }

    #[test]
    fn the_same_request_again_keeps_seen_and_a_new_one_asks_again() {
        let mut track = AgentTrack::default();
        track.status(&blocked("Allow Bash?"));
        let agent = track.info().unwrap();
        assert_eq!((agent.need, agent.message.as_deref()), (Some(AgentNeed::Permission), Some("Allow Bash?")));
        assert!(track.mark_seen());
        assert!(!track.status(&blocked("Allow Bash?")), "a repeated report is not news");
        assert_eq!(state(&track), Some((AgentState::Waiting, true)));
        track.status(&blocked("Allow Edit?"));
        assert_eq!(state(&track), Some((AgentState::Waiting, false)));
    }

    #[test]
    fn an_unknown_kind_is_no_need_and_a_kind_counts_only_when_blocked() {
        let mut track = AgentTrack::default();
        track.status(&ProgramStatus { kind: Some("payment".into()), ..report(StatusState::Blocked) });
        assert_eq!(track.info().unwrap().need, None);
        track.status(&ProgramStatus { kind: Some("question".into()), ..report(StatusState::Working) });
        assert_eq!(track.info().unwrap().need, None);
    }

    #[test]
    fn an_error_is_a_failed_turn_with_its_words_and_idle_leaves_it_until_seen() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Working));
        track.status(&ProgramStatus { msg: Some("API error".into()), ..report(StatusState::Error) });
        assert_eq!(state(&track), Some((AgentState::Failed, false)));
        assert_eq!(track.info().unwrap().message.as_deref(), Some("API error"));
        track.status(&report(StatusState::Idle));
        assert_eq!(state(&track), Some((AgentState::Failed, false)));
        track.mark_seen();
        track.status(&report(StatusState::Idle));
        assert_eq!(state(&track), Some((AgentState::Present, true)));
    }

    #[test]
    fn a_waiting_child_makes_the_session_wait_and_its_clear_ends_that() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Working));
        assert!(track.status(&child("task-1", StatusState::Blocked, "Plan the migration")));
        let agent = track.info().unwrap();
        assert_eq!((agent.state, agent.seen), (AgentState::Waiting, false));
        assert_eq!(agent.message.as_deref(), Some("Plan the migration"));
        assert_eq!(agent.name, "claude-code", "under the root's name");
        // The child goes back to work: the session works again.
        assert!(track.status(&child("task-1", StatusState::Working, "Plan the migration")));
        assert_eq!(state(&track), Some((AgentState::Working, true)));
        track.status(&child("task-1/sub", StatusState::Blocked, "Pick a database"));
        assert!(track.status(&ProgramStatus { id: Some("task-1".into()), ..report(StatusState::Clear) }));
        assert_eq!(state(&track), Some((AgentState::Working, true)), "a record goes with its children");
    }

    #[test]
    fn the_roots_own_question_comes_before_a_childs_and_no_root_is_no_agent() {
        let mut track = AgentTrack::default();
        track.status(&child("task-1", StatusState::Blocked, "Plan the migration"));
        assert!(track.info().is_none());
        track.status(&blocked("Allow Bash?"));
        assert_eq!(track.info().unwrap().message.as_deref(), Some("Allow Bash?"));
    }

    #[test]
    fn clear_ends_it() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Working));
        assert!(track.status(&report(StatusState::Clear)));
        assert!(track.info().is_none());
    }

    #[test]
    fn a_prompt_ends_all_but_an_unseen_finished_turn() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Idle));
        assert!(track.prompt(false));
        assert!(track.info().is_none());
        track.status(&report(StatusState::Error));
        assert!(!track.prompt(false), "nobody saw it end");
        assert!(track.mark_seen());
        assert!(track.prompt(false));
        assert!(!track.prompt(false));
    }

    #[test]
    fn the_roots_title_is_kept_for_naming() {
        let mut track = AgentTrack::default();
        track.status(&ProgramStatus { title: Some("Fix the build".into()), ..report(StatusState::Working) });
        assert_eq!(track.title(), Some("Fix the build"));
    }

    #[test]
    fn a_prompt_while_it_works_or_asks_is_a_turn_that_failed() {
        for before in [report(StatusState::Working), blocked("Allow Bash?")] {
            let mut track = AgentTrack::default();
            track.status(&before);
            assert!(track.prompt(false));
            let agent = track.info().unwrap();
            assert_eq!((agent.state, agent.seen, agent.message.as_deref()), (AgentState::Failed, false, None));
            assert!(!track.prompt(false), "nobody saw it fail");
        }
    }

    #[test]
    fn the_reporting_process_gone_is_a_prompt() {
        let mut track = AgentTrack::default();
        track.reporting(&report(StatusState::Working), Some(42));
        track.status(&report(StatusState::Working));
        track.reporting(&report(StatusState::Working), Some(43));
        assert_eq!(track.process(), Some(42), "the first one is kept");
        assert!(track.gone());
        assert_eq!(state(&track), Some((AgentState::Failed, false)));
        assert_eq!(track.process(), None);
    }

    /// A child asking shows as the root waiting; a prompt is judged by the
    /// root's own state, not by what the child made the list show.
    #[test]
    fn a_child_asking_does_not_make_a_clean_exit_a_failure() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Done));
        track.status(&ProgramStatus { id: Some("task".into()), ..blocked("Resume?") });
        assert_eq!(state(&track), Some((AgentState::Waiting, false)));
        assert!(track.prompt(false));
        assert_eq!(state(&track), Some((AgentState::Done, false)), "the finished turn, unseen");

        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Idle));
        track.status(&ProgramStatus { id: Some("task".into()), ..blocked("Resume?") });
        assert!(track.prompt(false));
        assert!(track.info().is_none(), "it left saying idle");
    }

    /// `ctrl-z`: the prompt is back, the program only stopped.
    #[test]
    fn a_prompt_over_a_living_reporter_changes_nothing() {
        let mut track = AgentTrack::default();
        track.reporting(&report(StatusState::Working), Some(42));
        track.status(&report(StatusState::Working));
        assert!(!track.prompt(true));
        assert_eq!(state(&track), Some((AgentState::Working, true)));
        assert_eq!(track.process(), Some(42));
    }

    /// The next agent is another process: a failed turn kept past the
    /// prompt does not hand it the dead one's pid.
    #[test]
    fn the_next_agent_is_not_judged_by_the_last_ones_pid() {
        let mut track = AgentTrack::default();
        track.reporting(&report(StatusState::Working), Some(42));
        track.status(&report(StatusState::Working));
        track.prompt(false);
        assert_eq!(state(&track), Some((AgentState::Failed, false)));
        track.reporting(&report(StatusState::Working), Some(77));
        track.status(&report(StatusState::Working));
        assert_eq!(track.process(), Some(77));
    }

    /// Another program reporting with no prompt between — a `claude` that
    /// died silently, then a `codex` — is another process.
    #[test]
    fn another_program_reporting_is_another_process() {
        let mut track = AgentTrack::default();
        track.reporting(&report(StatusState::Working), Some(42));
        track.status(&report(StatusState::Working));
        let codex = ProgramStatus { app: Some("codex".into()), ..report(StatusState::Working) };
        track.reporting(&codex, Some(77));
        track.status(&codex);
        assert_eq!(track.process(), Some(77));
    }

    /// A program that left names nothing: the shell's title after a crash
    /// is not the conversation's.
    #[test]
    fn a_program_that_left_names_nothing() {
        let mut track = AgentTrack::default();
        track.status(&ProgramStatus { title: Some("Fix the build".into()), ..report(StatusState::Working) });
        track.prompt(false);
        assert_eq!(state(&track), Some((AgentState::Failed, false)), "its record stays to be seen");
        assert_eq!((track.app(), track.title()), (None, None));
        track.status(&report(StatusState::Working));
        assert_eq!(track.app(), Some("claude-code"), "a new report is a program here again");
    }

    /// Codex says `idle` at the first key after `done`: the turn stays
    /// finished until seen, and is idle — "Ready" — after it.
    #[test]
    fn an_idle_over_an_unseen_end_is_what_it_becomes_once_seen() {
        let mut track = AgentTrack::default();
        track.status(&report(StatusState::Done));
        track.status(&report(StatusState::Idle));
        assert_eq!(state(&track), Some((AgentState::Done, false)));
        assert!(track.mark_seen());
        assert_eq!(state(&track), Some((AgentState::Present, true)));
    }
}
