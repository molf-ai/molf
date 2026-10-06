//! What a session's agent is doing (S7, S8): the reducer from what the hooks
//! and the process table say to what the list shows.
//!
//! Pure apart from the watch it holds: the hub reads the clock, the process
//! table and the pidfd, and hands the results in. Nothing here blocks, and
//! nothing here starts a thread, so the rules can be tested one event at a
//! time.

use std::{collections::HashSet, sync::Arc};

use molf_agents::{Agent, HookEvent, Signal};
use molf_proto::{AgentInfo, AgentState, Ask};

use crate::{names, process_watch::Watch};

#[derive(Debug, Default)]
pub struct AgentTrack {
    agent: Option<AgentInfo>,
    /// Which launch of the agent the hooks we listen to belong to. `None`
    /// while an agent is known only by its process name.
    run: Option<String>,
    /// Watches the process of `run`, so that an agent that dies without
    /// saying so is noticed. Dropping it stops the watching.
    watch: Option<Arc<Watch>>,
    /// Ended or superseded runs cannot reopen through a delayed hook.
    closed_runs: HashSet<String>,
    /// The first prompt of a run names the session once (S4), unless the
    /// agent's own name for the conversation got there first (D106).
    named_this_run: bool,
    conversation: Option<String>,
}

/// What an event changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// What the list shows of the agent.
    pub shown: bool,
    /// A name from the run's first prompt, for the ladder (S4).
    pub name: Option<String>,
    /// The run is new: the process with this pid is to be watched, and the
    /// watch handed back through [`AgentTrack::adopt_watch`].
    pub watch: Option<u32>,
    pub conversation: bool,
}

impl AgentTrack {
    pub fn resume(&self) -> Option<crate::state::Resume> {
        let agent = self.agent.as_ref()?.name.clone();
        Some(crate::state::Resume { agent, conversation: self.conversation.clone()? })
    }

    pub fn info(&self) -> Option<&AgentInfo> {
        self.agent.as_ref()
    }

    /// The launch whose hooks are listened to (`MOLF_AGENT_RUN`).
    pub fn run(&self) -> Option<&str> {
        self.run.as_deref()
    }

    /// A new process in the session: whatever agent ran in the old one is
    /// not in the new one (D62).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The session's process ended. Runs stay closed: the session is gone.
    pub fn exited(&mut self) {
        self.agent = None;
        self.run = None;
        self.watch = None;
        self.conversation = None;
    }

    /// One hook of an agent adapter, already translated into our terms.
    /// Whether it belongs to this session's current process is the caller's
    /// question; whether it belongs to the current run is answered here.
    pub fn apply(&mut self, event: &HookEvent, names_from_prompt: bool, now: u64) -> Changed {
        // A hook of an agent run that has been replaced or has ended must
        // not touch what is here now (S8).
        if self.closed_runs.contains(&event.run) {
            return Changed::default();
        }
        if !matches!(event.signal, Signal::Started) && self.run.as_ref().is_some_and(|run| *run != event.run) {
            return Changed::default();
        }
        if let Signal::Conversation { id } = &event.signal {
            let changed = self.conversation.as_deref() != Some(id.as_str());
            self.conversation = Some(id.clone());
            return Changed { conversation: changed, ..Default::default() };
        }
        let before_run = self.run.clone();
        let before = self.agent.clone();
        let mut name = None;
        let mut agent = before.clone().filter(|a| a.name == event.agent.name()).unwrap_or_else(|| present(event.agent));
        match &event.signal {
            Signal::Started => {
                if let Some(previous) = self.run.replace(event.run.clone())
                    && previous != event.run
                {
                    self.closed_runs.insert(previous);
                }
                self.named_this_run = false;
                self.conversation = None;
                agent.state = AgentState::Present;
                agent.what = None;
                agent.ask = None;
                agent.seen = true;
            }
            Signal::Prompt { text } => {
                self.run.get_or_insert_with(|| event.run.clone());
                // The first prompt of a run names the session, once, and only
                // the cleaned first words are kept (S4).
                if names_from_prompt && !self.named_this_run {
                    self.named_this_run = true;
                    name = names::from_prompt(text);
                }
                agent.state = AgentState::Working;
                agent.what = None;
                agent.ask = None;
                agent.seen = true;
            }
            Signal::Working => {
                self.run.get_or_insert_with(|| event.run.clone());
                agent.state = AgentState::Working;
                agent.what = None;
                agent.ask = None;
                agent.seen = true;
            }
            // Claude Code reminds of a dialog it already asked about with a
            // notification that no longer names the tool; taken as a change,
            // every permission would notify twice (S11).
            Signal::Waiting { ask: None, .. } if agent.state == AgentState::Waiting => {}
            Signal::Waiting { what, ask } => {
                self.run.get_or_insert_with(|| event.run.clone());
                // The same request again is not a new request for attention
                // (S11): `seen` survives a repeated hook.
                if agent.state != AgentState::Waiting || agent.what.as_deref() != Some(what.as_str()) {
                    agent.seen = false;
                }
                agent.state = AgentState::Waiting;
                agent.what = Some(what.clone());
                agent.ask = ask.clone().map(on_the_wire);
            }
            Signal::Done => {
                self.run.get_or_insert_with(|| event.run.clone());
                if agent.state != AgentState::Done {
                    agent.seen = false;
                }
                agent.state = AgentState::Done;
                agent.what = None;
                agent.ask = None;
            }
            // No turn is running and none has just finished: it ends
            // "working", and leaves a finished turn finished until seen.
            Signal::Idle => {
                self.run.get_or_insert_with(|| event.run.clone());
                if matches!(agent.state, AgentState::Working | AgentState::Waiting) {
                    agent.state = AgentState::Present;
                    agent.what = None;
                    agent.ask = None;
                    agent.seen = true;
                }
            }
            Signal::Ended => {
                let had = self.conversation.is_some();
                self.closed_runs.insert(event.run.clone());
                self.exited();
                return Changed { shown: before.is_some(), conversation: had, ..Default::default() };
            }
            Signal::Conversation { .. } => {}
        }
        if agent.since.is_none() || before.as_ref().map(|b| b.state) != Some(agent.state) {
            agent.since = Some(now);
        }
        let mut watch = None;
        if self.run != before_run {
            self.watch = None;
            watch = self.run.as_deref().and_then(molf_agents::run_pid);
        }
        self.agent = Some(agent);
        Changed { shown: self.agent != before, name, watch, conversation: false }
    }

    /// The CLI whose run is current: its hooks are what we listen to, so the
    /// terminal title is its to set. `None` for an agent known only by its
    /// process name.
    pub fn running(&self) -> Option<Agent> {
        self.run.as_ref()?;
        Agent::from_name(&self.agent.as_ref()?.name)
    }

    /// The current run's agent named the conversation (D106). From here on
    /// its first prompt names nothing: a resumed conversation keeps the name
    /// it has.
    pub fn titled(&mut self) {
        self.named_this_run = true;
    }

    /// The watch asked for by [`Changed::watch`], started. Kept only while
    /// its run is still the current one; otherwise dropping it stops it.
    pub fn adopt_watch(&mut self, run: &str, watch: Arc<Watch>) {
        if self.run.as_deref() == Some(run) {
            self.watch = Some(watch);
        }
    }

    /// Output from the returning shell also detects a missing `Ended`. A
    /// foreground tool is not evidence of exit: only `gone` for the shim's
    /// own pid is. Returns whether what is shown changed.
    pub fn reap(&mut self, gone: impl Fn(u32) -> bool) -> bool {
        if !self.run.as_deref().and_then(molf_agents::run_pid).is_some_and(gone) {
            return false;
        }
        self.watch = None;
        self.conversation = None;
        if let Some(run) = self.run.take() {
            self.closed_runs.insert(run);
        }
        self.agent.take().is_some()
    }

    /// The foreground process can confirm that an agent is *there*. It can
    /// never say "waiting" or "done": without a hook the state is `unknown`,
    /// and that is what is shown (S8).
    pub fn presence(&mut self, foreground: Option<Agent>, now: u64) -> bool {
        match (foreground, &self.agent) {
            (Some(agent), None) => {
                self.agent = Some(AgentInfo { state: AgentState::Unknown, since: Some(now), ..present(agent) });
                true
            }
            // Known only by its process, and the process is gone.
            (None, Some(_)) if self.run.is_none() => {
                self.agent = None;
                true
            }
            _ => false,
        }
    }

    /// The person typed into the session. Neither CLI says anything between a
    /// permission being granted and the tool finishing, so an answer typed at
    /// a waiting agent is what ends "waiting" (S8).
    pub fn typed(&mut self, now: u64) -> bool {
        match self.agent.as_mut() {
            Some(agent) if agent.state == AgentState::Waiting => {
                agent.state = AgentState::Working;
                agent.what = None;
                agent.ask = None;
                agent.since = Some(now);
                agent.seen = true;
                true
            }
            _ => false,
        }
    }

    /// The agent waits for an answer in the chat (D200). Its permission
    /// request is answered there, before Claude Code would raise the hook
    /// that says "waiting", so the chat says it instead.
    pub fn asked(&mut self, what: &str) -> bool {
        match self.agent.as_mut() {
            Some(agent) if self.run.is_some() => {
                agent.state = AgentState::Waiting;
                agent.what = Some(what.to_string());
                agent.seen = false;
                true
            }
            _ => false,
        }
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

fn on_the_wire(ask: molf_agents::Ask) -> Ask {
    match ask {
        molf_agents::Ask::Edit(path) => Ask::Edit(path),
        molf_agents::Ask::Run(command) => Ask::Run(command),
    }
}

fn present(agent: Agent) -> AgentInfo {
    AgentInfo {
        name: agent.name().to_string(),
        state: AgentState::Present,
        what: None,
        seen: true,
        ask: None,
        since: None,
        chat: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(run: &str, signal: Signal) -> HookEvent {
        HookEvent { session: 1, incarnation: 1, agent: Agent::Claude, run: run.into(), signal }
    }

    fn state(track: &AgentTrack) -> Option<(AgentState, bool)> {
        track.info().map(|a| (a.state, a.seen))
    }

    #[test]
    fn a_turn_goes_from_working_to_done_unseen_and_seen_on_a_look() {
        let mut track = AgentTrack::default();
        assert_eq!(track.apply(&event("7-a", Signal::Started), true, 0).watch, Some(7));
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        let prompt = track.apply(&event("7-a", Signal::Prompt { text: "fix the build".into() }), true, 0);
        assert_eq!(prompt.name.as_deref(), Some("fix the build"));
        assert_eq!(prompt.watch, None, "same run, same watch");
        assert!(track.apply(&event("7-a", Signal::Done), true, 0).shown);
        assert_eq!(state(&track), Some((AgentState::Done, false)));
        assert!(track.mark_seen());
        assert!(!track.mark_seen(), "seen once is seen");
    }

    #[test]
    fn only_the_first_prompt_of_a_run_names_and_only_when_allowed() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true, 0);
        assert!(track.apply(&event("7-a", Signal::Prompt { text: "first".into() }), true, 0).name.is_some());
        assert!(track.apply(&event("7-a", Signal::Prompt { text: "second".into() }), true, 0).name.is_none());
        track.apply(&event("8-b", Signal::Started), true, 0);
        assert!(track.apply(&event("8-b", Signal::Prompt { text: "third".into() }), false, 0).name.is_none());
    }

    #[test]
    fn only_a_run_heard_through_its_hooks_is_running() {
        let mut track = AgentTrack::default();
        track.presence(Some(Agent::Claude), 0);
        assert_eq!(track.running(), None, "a process name is not a run");
        track.apply(&event("7-a", Signal::Started), true, 0);
        assert_eq!(track.running(), Some(Agent::Claude));
        track.apply(&event("7-a", Signal::Ended), true, 0);
        assert_eq!(track.running(), None);
    }

    #[test]
    fn a_name_from_the_agent_keeps_the_prompt_from_naming_until_the_next_run() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true, 0);
        track.titled();
        assert!(track.apply(&event("7-a", Signal::Prompt { text: "first".into() }), true, 0).name.is_none());
        track.apply(&event("8-b", Signal::Started), true, 0);
        assert!(track.apply(&event("8-b", Signal::Prompt { text: "next".into() }), true, 0).name.is_some());
    }

    #[test]
    fn a_late_hook_of_a_replaced_or_ended_run_changes_nothing() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true, 0);
        track.apply(&event("8-b", Signal::Started), true, 0);
        assert_eq!(
            track.apply(&event("7-a", Signal::Waiting { what: "Bash".into(), ask: None }), true, 0),
            Changed::default()
        );
        assert_eq!(
            track.apply(&event("7-a", Signal::Started), true, 0),
            Changed::default(),
            "a closed run stays closed"
        );
        assert!(track.apply(&event("8-b", Signal::Ended), true, 0).shown);
        assert!(track.info().is_none());
        assert_eq!(track.apply(&event("8-b", Signal::Working), true, 0), Changed::default());
    }

    #[test]
    fn the_same_request_again_keeps_seen_and_typing_ends_waiting() {
        let mut track = AgentTrack::default();
        let waiting = event("7-a", Signal::Waiting { what: "Bash".into(), ask: None });
        track.apply(&waiting, true, 0);
        assert!(track.mark_seen());
        assert!(!track.apply(&waiting, true, 0).shown, "a repeated hook is not news");
        assert_eq!(state(&track), Some((AgentState::Waiting, true)));
        assert!(track.typed(0));
        assert_eq!(state(&track), Some((AgentState::Working, true)));
        assert!(!track.typed(0));
    }

    #[test]
    fn idle_ends_working_but_leaves_done_until_seen() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Working), true, 0);
        track.apply(&event("7-a", Signal::Idle), true, 0);
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        track.apply(&event("7-a", Signal::Done), true, 0);
        track.apply(&event("7-a", Signal::Idle), true, 0);
        assert_eq!(state(&track), Some((AgentState::Done, false)));
    }

    #[test]
    fn a_process_name_says_present_as_unknown_and_its_absence_ends_it() {
        let mut track = AgentTrack::default();
        assert!(track.presence(Some(Agent::Codex), 0));
        assert_eq!(state(&track), Some((AgentState::Unknown, true)));
        assert!(!track.presence(Some(Agent::Codex), 0));
        assert!(track.presence(None, 0));
        assert!(track.info().is_none());
        // An agent with a run is ended by its run, not by a process name.
        track.apply(&event("7-a", Signal::Working), true, 0);
        assert!(!track.presence(None, 0));
    }

    #[test]
    fn only_a_gone_run_process_reaps() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Working), true, 0);
        assert!(!track.reap(|_| false));
        assert!(track.reap(|pid| pid == 7));
        assert!(track.info().is_none());
        assert_eq!(track.apply(&event("7-a", Signal::Working), true, 0), Changed::default(), "and the run is closed");
    }

    #[test]
    fn a_permission_keeps_its_file_through_claudes_reminder_and_drops_it_when_answered() {
        let mut track = AgentTrack::default();
        let edit = molf_agents::Ask::Edit("/p/src/remote.rs".into());
        assert!(track.apply(&event("7-a", Signal::Waiting { what: "Edit".into(), ask: Some(edit) }), true, 0).shown);
        let reminder =
            track.apply(&event("7-a", Signal::Waiting { what: "permission_prompt".into(), ask: None }), true, 0);
        assert!(!reminder.shown, "a reminder is not a second request");
        let agent = track.info().unwrap();
        assert_eq!((agent.what.as_deref(), &agent.ask), (Some("Edit"), &Some(Ask::Edit("/p/src/remote.rs".into()))));
        track.typed(0);
        assert_eq!(track.info().unwrap().ask, None);
        track.apply(&event("7-a", Signal::Waiting { what: "elicitation".into(), ask: None }), true, 0);
        assert_eq!(track.info().unwrap().ask, None, "a question after an answered edit is not about the file");
    }

    #[test]
    fn since_moves_with_the_state_and_not_with_a_repeat_or_a_look() {
        let mut track = AgentTrack::default();
        let since = |track: &AgentTrack| track.info().and_then(|a| a.since);
        track.apply(&event("7-a", Signal::Started), true, 100);
        assert_eq!(since(&track), Some(100));
        track.apply(&event("7-a", Signal::Working), true, 110);
        track.apply(&event("7-a", Signal::Working), true, 120);
        assert_eq!(since(&track), Some(110));
        track.apply(&event("7-a", Signal::Done), true, 130);
        track.mark_seen();
        assert_eq!(since(&track), Some(130));
        track.apply(&event("7-a", Signal::Waiting { what: "Bash".into(), ask: None }), true, 140);
        track.typed(150);
        assert_eq!(since(&track), Some(150));
        let mut seen_by_name = AgentTrack::default();
        seen_by_name.presence(Some(Agent::Codex), 160);
        assert_eq!(since(&seen_by_name), Some(160));
    }
}
