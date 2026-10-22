//! What a session's agent is doing (S7, S8): the reducer from what the hooks
//! and the process table say to what the list shows.
//!
//! Pure apart from the watch it holds: the hub reads the clock, the process
//! table and the pidfd, and hands the results in. Nothing here blocks, and
//! nothing here starts a thread, so the rules can be tested one event at a
//! time.

use std::{collections::HashSet, path::Path, sync::Arc, time::SystemTime};

use molf_agents::{Agent, HookEvent, Signal};
use molf_proto::{AgentInfo, AgentState};

use molf_platform::process::Watch;

use crate::names;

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
    /// The conversation the current run is in, as its `SessionStart` said:
    /// what the session is resumed by on another account (D295).
    conversation: Option<Conversation>,
    /// The effort the current run's turns run at, as its hooks said last
    /// (D362).
    effort: Option<String>,
    /// What the current run's title glyph says of its turn (D457): with
    /// the conversation's record of an Esc, the sign of a turn stopped
    /// without a hook.
    title: TitleTurn,
    /// When a hook of the current run was last heard: a stop on record
    /// from before it has been gone on from (D457).
    heard: Option<SystemTime>,
}

/// Claude Code's title glyph spins while its REPL is busy — a turn, or a
/// background agent of it — and rests otherwise (`molf-agents` claude.rs).
#[derive(Debug, Default, Clone, Copy)]
struct TitleTurn {
    /// The current run's title has spun. Under a multiplexer it never does,
    /// and the glyph then says nothing.
    spun: bool,
    /// What the glyph says now: `Some(true)` spinning, `Some(false)` at
    /// rest, `None` no glyph.
    glyph: Option<bool>,
    /// A look of the process poll found the turn "working" with this glyph;
    /// the next look may end it. A hook on its way — the
    /// `PermissionRequest` of a dialog that stopped the spinning, the
    /// prompt of a new turn — gets that long to land.
    looked: bool,
}

/// What a look of the process poll made of a turn whose title rests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rest {
    /// Nothing to end: the turn runs, waits, or its screen is not at the
    /// prompt.
    No,
    /// Noted; to be looked at again by the next poll.
    Again,
    /// "Working" is over: the agent sits at its prompt.
    Ended,
}

/// A conversation of the current run: the CLI's id and its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub transcript: std::path::PathBuf,
    /// The arguments that resume it with the person's flags, read off the
    /// run's command line while it ran (D296); `None` before that, or for a
    /// run that cannot be resumed (`-p`).
    pub resume: Option<Vec<String>>,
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
}

impl AgentTrack {
    pub fn info(&self) -> Option<&AgentInfo> {
        self.agent.as_ref()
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
        self.effort = None;
        self.heard = None;
    }

    /// The current run's conversation, while there is a current run.
    pub fn conversation(&self) -> Option<&Conversation> {
        self.run.as_ref().and(self.conversation.as_ref())
    }

    /// The current run's effort, once one of its turns said it.
    pub fn effort(&self) -> Option<&str> {
        self.run.as_ref().and(self.effort.as_deref())
    }

    /// How conversation `id` is resumed, once read off the run's command
    /// line; ignored when the conversation is another one by now.
    pub fn note_resume(&mut self, id: &str, resume: Option<Vec<String>>) {
        if let Some(conversation) = self.conversation.as_mut().filter(|c| c.id == id) {
            conversation.resume = resume;
        }
    }

    /// The current run and its pid: the process a move stops (D295).
    pub fn run(&self) -> Option<&str> {
        self.run.as_deref()
    }

    /// Whether no turn is running: the agent sits at its prompt, a turn
    /// done or none begun. Waiting for a permission is inside a turn: a
    /// move there would cut it (D295).
    pub fn idle(&self) -> bool {
        self.run.is_some()
            && self.agent.as_ref().is_some_and(|a| matches!(a.state, AgentState::Present | AgentState::Done))
    }

    pub fn background(&mut self, count: u16) -> bool {
        let Some(agent) = self.agent.as_mut() else { return false };
        if agent.background == count {
            return false;
        }
        agent.background = count;
        true
    }

    /// One hook of an agent adapter, already translated into our terms.
    /// Whether it belongs to this session's current process is the caller's
    /// question; whether it belongs to the current run is answered here.
    pub fn apply(&mut self, event: &HookEvent, names_from_prompt: bool) -> Changed {
        // A hook of an agent run that has been replaced or has ended must
        // not touch what is here now (S8).
        if self.closed_runs.contains(&event.run) {
            return Changed::default();
        }
        if !matches!(event.signal, Signal::Started) && self.run.as_ref().is_some_and(|run| *run != event.run) {
            return Changed::default();
        }
        let before_run = self.run.clone();
        let before = self.agent.clone();
        // Any hook of the run is news of it: a look before it is stale.
        self.title.looked = false;
        let mut name = None;
        let mut agent = before.clone().filter(|a| a.name == event.agent.name()).unwrap_or_else(|| present(event.agent));
        match &event.signal {
            Signal::Started => {
                if let Some(previous) = self.run.replace(event.run.clone())
                    && previous != event.run
                {
                    self.closed_runs.insert(previous);
                    // Its conversation went with it; the new run says its
                    // own right after. Its effort too: a new run may have
                    // been started with another.
                    self.conversation = None;
                    self.effort = None;
                }
                self.named_this_run = false;
                self.conversation = None;
                agent.state = AgentState::Present;
                agent.background = 0;
                agent.what = None;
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
                agent.seen = true;
            }
            Signal::Working => {
                self.run.get_or_insert_with(|| event.run.clone());
                agent.state = AgentState::Working;
                agent.what = None;
                agent.seen = true;
            }
            Signal::Waiting { what } => {
                self.run.get_or_insert_with(|| event.run.clone());
                // The same request again is not a new request for attention
                // (S11): `seen` survives a repeated hook.
                if agent.state != AgentState::Waiting || agent.what.as_deref() != Some(what.as_str()) {
                    agent.seen = false;
                }
                agent.state = AgentState::Waiting;
                agent.what = Some(what.clone());
            }
            Signal::Done => {
                self.run.get_or_insert_with(|| event.run.clone());
                if agent.state != AgentState::Done {
                    agent.seen = false;
                }
                agent.state = AgentState::Done;
                agent.what = None;
            }
            // No turn is running and none has just finished: it ends
            // "working", and leaves a finished turn finished until seen.
            Signal::Idle => {
                self.run.get_or_insert_with(|| event.run.clone());
                if matches!(agent.state, AgentState::Working | AgentState::Waiting) {
                    agent.state = AgentState::Present;
                    agent.what = None;
                    agent.seen = true;
                }
            }
            Signal::Ended => {
                self.closed_runs.insert(event.run.clone());
                self.exited();
                return Changed { shown: before.is_some(), ..Default::default() };
            }
            // Nothing the list shows: what a move needs (D295), and where
            // the chat reads (D292).
            Signal::Conversation { id, transcript } => {
                self.run.get_or_insert_with(|| event.run.clone());
                self.conversation = Some(Conversation { id: id.clone(), transcript: transcript.clone(), resume: None });
            }
            // What the chat shows of a question (D293); the state is the
            // `Waiting` before it.
            Signal::Asked { .. } => {
                self.run.get_or_insert_with(|| event.run.clone());
            }
            // What the chat's effort control shows (D362); nothing the list
            // does.
            Signal::Effort { level } => {
                self.run.get_or_insert_with(|| event.run.clone());
                self.effort = Some(level.clone());
            }
        }
        let mut watch = None;
        if self.run != before_run {
            self.watch = None;
            self.title.spun = false;
            self.heard = None;
            watch = self.run.as_deref().and_then(molf_agents::run_pid);
        }
        self.agent = Some(agent);
        Changed { shown: self.agent != before, name, watch }
    }

    pub fn accepts(&self, event: &HookEvent) -> bool {
        !self.closed_runs.contains(&event.run)
            && (matches!(event.signal, Signal::Started) || self.run.as_ref().is_none_or(|run| *run == event.run))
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
    pub fn presence(&mut self, foreground: Option<Agent>) -> bool {
        match (foreground, &self.agent) {
            (Some(agent), None) => {
                self.agent = Some(AgentInfo { state: AgentState::Unknown, ..present(agent) });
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
    pub fn typed(&mut self) -> bool {
        match self.agent.as_mut() {
            Some(agent) if agent.state == AgentState::Waiting => {
                agent.state = AgentState::Working;
                agent.what = None;
                agent.seen = true;
                self.title.looked = false;
                true
            }
            _ => false,
        }
    }

    /// The current run's title said whether its REPL is busy (D457);
    /// `None`: it said neither, or it is not the run's. The spinner's two
    /// frames are one glyph: only a change between spinning, at rest and
    /// none starts the looking over.
    pub fn title_busy(&mut self, busy: Option<bool>) {
        if busy == Some(true) {
            self.title.spun = true;
        }
        if self.title.glyph != busy {
            self.title.glyph = busy;
            self.title.looked = false;
        }
    }

    /// A hook of the current run was heard at `at` (D457).
    pub fn heard(&mut self, at: SystemTime) {
        if self.run.is_some() {
            self.heard = Some(at);
        }
    }

    /// Claude Code is "working" and its title has a glyph and has spun in
    /// this run: its turn may have been stopped with Esc, which no hook
    /// says (D457). The process poll looks at such a session even without
    /// output.
    pub fn may_rest(&self) -> bool {
        self.title.spun
            && self.title.glyph.is_some()
            && self.running() == Some(Agent::Claude)
            && self.agent.as_ref().is_some_and(|agent| agent.state == AgentState::Working)
    }

    /// One look of the process poll at a session that [`may_rest`]. The
    /// first look only notes it; a later one ends "working" if `at_prompt`
    /// — the screen shows the CLI's empty input line, not a dialog and not
    /// a line being typed — and either the glyph rests, or `stopped` finds
    /// the person's Esc as the last word of the conversation, newer than
    /// the last hook: a background agent keeps the glyph spinning after the
    /// turn is over.
    ///
    /// [`may_rest`]: Self::may_rest
    pub fn rest(
        &mut self,
        at_prompt: impl FnOnce() -> bool,
        stopped: impl FnOnce(&Path, Option<SystemTime>) -> bool,
    ) -> Rest {
        if !self.may_rest() {
            return Rest::No;
        }
        if !self.title.looked {
            self.title.looked = true;
            return Rest::Again;
        }
        if !at_prompt() {
            return Rest::No;
        }
        if self.title.glyph == Some(true) {
            let Some(conversation) = self.conversation() else { return Rest::No };
            if !stopped(&conversation.transcript, self.heard) {
                return Rest::No;
            }
        }
        let Some(agent) = self.agent.as_mut() else { return Rest::No };
        agent.state = AgentState::Present;
        agent.what = None;
        agent.seen = true;
        Rest::Ended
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

fn present(agent: Agent) -> AgentInfo {
    AgentInfo { background: 0, name: agent.name().to_string(), state: AgentState::Present, what: None, seen: true }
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
    fn background_work_keeps_the_prompt_ready_and_belongs_to_the_run() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Done), false);
        assert!(track.background(2));
        assert!(!track.background(2), "an unchanged footer is no news");
        assert!(track.idle());
        assert!(track.info().unwrap().working_in_background());
        track.mark_seen();
        assert!(track.info().unwrap().working_in_background());
        track.apply(&event("7-a", Signal::Working), false);
        assert!(!track.info().unwrap().working_in_background());
        track.apply(&event("8-b", Signal::Started), false);
        assert_eq!(track.info().unwrap().background, 0);
        track.background(1);
        track.apply(&event("8-b", Signal::Ended), false);
        assert!(track.info().is_none());
    }

    #[test]
    fn a_turn_goes_from_working_to_done_unseen_and_seen_on_a_look() {
        let mut track = AgentTrack::default();
        assert_eq!(track.apply(&event("7-a", Signal::Started), true).watch, Some(7));
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        let prompt = track.apply(&event("7-a", Signal::Prompt { text: "fix the build".into() }), true);
        assert_eq!(prompt.name.as_deref(), Some("fix the build"));
        assert_eq!(prompt.watch, None, "same run, same watch");
        assert!(track.apply(&event("7-a", Signal::Done), true).shown);
        assert_eq!(state(&track), Some((AgentState::Done, false)));
        assert!(track.mark_seen());
        assert!(!track.mark_seen(), "seen once is seen");
    }

    #[test]
    fn only_the_first_prompt_of_a_run_names_and_only_when_allowed() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true);
        assert!(track.apply(&event("7-a", Signal::Prompt { text: "first".into() }), true).name.is_some());
        assert!(track.apply(&event("7-a", Signal::Prompt { text: "second".into() }), true).name.is_none());
        track.apply(&event("8-b", Signal::Started), true);
        assert!(track.apply(&event("8-b", Signal::Prompt { text: "third".into() }), false).name.is_none());
    }

    #[test]
    fn only_a_run_heard_through_its_hooks_is_running() {
        let mut track = AgentTrack::default();
        track.presence(Some(Agent::Claude));
        assert_eq!(track.running(), None, "a process name is not a run");
        track.apply(&event("7-a", Signal::Started), true);
        assert_eq!(track.running(), Some(Agent::Claude));
        track.apply(&event("7-a", Signal::Ended), true);
        assert_eq!(track.running(), None);
    }

    #[test]
    fn a_name_from_the_agent_keeps_the_prompt_from_naming_until_the_next_run() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true);
        track.titled();
        assert!(track.apply(&event("7-a", Signal::Prompt { text: "first".into() }), true).name.is_none());
        track.apply(&event("8-b", Signal::Started), true);
        assert!(track.apply(&event("8-b", Signal::Prompt { text: "next".into() }), true).name.is_some());
    }

    #[test]
    fn a_late_hook_of_a_replaced_or_ended_run_changes_nothing() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true);
        track.apply(&event("8-b", Signal::Started), true);
        assert_eq!(track.apply(&event("7-a", Signal::Waiting { what: "Bash".into() }), true), Changed::default());
        assert_eq!(track.apply(&event("7-a", Signal::Started), true), Changed::default(), "a closed run stays closed");
        assert!(track.apply(&event("8-b", Signal::Ended), true).shown);
        assert!(track.info().is_none());
        assert_eq!(track.apply(&event("8-b", Signal::Working), true), Changed::default());
    }

    #[test]
    fn the_same_request_again_keeps_seen_and_typing_ends_waiting() {
        let mut track = AgentTrack::default();
        let waiting = event("7-a", Signal::Waiting { what: "Bash".into() });
        track.apply(&waiting, true);
        assert!(track.mark_seen());
        assert!(!track.apply(&waiting, true).shown, "a repeated hook is not news");
        assert_eq!(state(&track), Some((AgentState::Waiting, true)));
        assert!(track.typed());
        assert_eq!(state(&track), Some((AgentState::Working, true)));
        assert!(!track.typed());
    }

    #[test]
    fn idle_ends_working_but_leaves_done_until_seen() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Working), true);
        track.apply(&event("7-a", Signal::Idle), true);
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        track.apply(&event("7-a", Signal::Done), true);
        track.apply(&event("7-a", Signal::Idle), true);
        assert_eq!(state(&track), Some((AgentState::Done, false)));
    }

    #[test]
    fn a_process_name_says_present_as_unknown_and_its_absence_ends_it() {
        let mut track = AgentTrack::default();
        assert!(track.presence(Some(Agent::Codex)));
        assert_eq!(state(&track), Some((AgentState::Unknown, true)));
        assert!(!track.presence(Some(Agent::Codex)));
        assert!(track.presence(None));
        assert!(track.info().is_none());
        // An agent with a run is ended by its run, not by a process name.
        track.apply(&event("7-a", Signal::Working), true);
        assert!(!track.presence(None));
    }

    /// D295: the conversation is the current run's, kept quietly, and gone
    /// with the run; idle is a prompt waiting for the person, not a turn.
    #[test]
    fn the_conversation_belongs_to_the_run_and_idle_is_between_turns() {
        let conversation =
            |id: &str| Signal::Conversation { id: id.into(), transcript: format!("/c/{id}.jsonl").into() };
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true);
        assert!(!track.apply(&event("7-a", conversation("one")), true).shown, "nothing the list shows");
        assert_eq!(track.conversation().map(|c| c.id.as_str()), Some("one"));
        assert!(track.idle());
        track.apply(&event("7-a", Signal::Working), true);
        assert!(!track.idle());
        track.apply(&event("7-a", Signal::Waiting { what: "Bash".into() }), true);
        assert!(!track.idle(), "a permission asked is inside the turn");
        track.apply(&event("7-a", Signal::Done), true);
        assert!(track.idle());
        // `/clear`: the same run starts a new conversation.
        track.apply(&event("7-a", Signal::Started), true);
        assert_eq!(track.conversation(), None);
        track.apply(&event("7-a", conversation("two")), true);
        assert_eq!(track.conversation().map(|c| c.id.as_str()), Some("two"));
        // A late hook of another run names nothing.
        track.apply(&event("6-z", conversation("old")), true);
        assert_eq!(track.conversation().map(|c| c.id.as_str()), Some("two"));
        track.apply(&event("7-a", Signal::Ended), true);
        assert_eq!(track.conversation(), None);
        assert!(!track.idle());
    }

    fn never(_: &Path, _: Option<SystemTime>) -> bool {
        false
    }

    /// D457: Esc ends a turn without a hook; the title's glyph at rest
    /// after spinning, looked at twice, with the input line on the screen,
    /// ends "working".
    #[test]
    fn a_turn_stopped_with_esc_ends_working_on_a_resting_title_at_the_prompt() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true);
        track.apply(&event("7-a", Signal::Prompt { text: "go".into() }), true);
        track.title_busy(Some(true));
        assert!(track.may_rest(), "watched while it works");
        assert_eq!(track.rest(|| true, never), Rest::Again);
        assert_eq!(track.rest(|| true, never), Rest::No, "spinning, and no stop on record");
        track.title_busy(Some(false));
        assert_eq!(track.rest(|| unreachable!("the first look does not read the screen"), never), Rest::Again);
        assert_eq!(track.rest(|| false, never), Rest::No, "a dialog, or a line being typed");
        assert_eq!(state(&track), Some((AgentState::Working, true)));
        assert_eq!(track.rest(|| true, |_, _| unreachable!("a resting glyph needs no record")), Rest::Ended);
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        assert!(track.idle());
        assert!(!track.may_rest());
        // A finished turn stays finished: Done is not "working".
        track.apply(&event("7-a", Signal::Prompt { text: "again".into() }), true);
        track.title_busy(Some(true));
        track.apply(&event("7-a", Signal::Done), true);
        track.title_busy(Some(false));
        assert_eq!(track.rest(|| true, never), Rest::No);
        assert_eq!(state(&track), Some((AgentState::Done, false)));
    }

    /// D457: a background agent keeps the glyph spinning after Esc; the
    /// stop on record, newer than the last hook, ends "working" then.
    #[test]
    fn a_spinning_title_ends_working_only_on_a_stop_newer_than_the_last_hook() {
        let conversation = Signal::Conversation { id: "c".into(), transcript: "/c/c.jsonl".into() };
        let at = |seconds| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true);
        track.apply(&event("7-a", conversation), true);
        track.apply(&event("7-a", Signal::Prompt { text: "go".into() }), true);
        track.heard(at(100));
        track.title_busy(Some(true));
        assert_eq!(track.rest(|| true, never), Rest::Again);
        // The spinner's other frame is the same glyph: the look stands.
        track.title_busy(Some(true));
        let mut asked = None;
        assert_eq!(
            track.rest(
                || true,
                |path, after| {
                    asked = Some((path.to_path_buf(), after));
                    false
                }
            ),
            Rest::No
        );
        assert_eq!(asked, Some(("/c/c.jsonl".into(), Some(at(100)))));
        assert_eq!(track.rest(|| false, |_, _| true), Rest::No, "not at the prompt");
        assert_eq!(track.rest(|| true, |_, _| true), Rest::Ended);
        assert_eq!(state(&track), Some((AgentState::Present, true)));
        // Without a conversation there is no record to read.
        let mut bare = AgentTrack::default();
        bare.apply(&event("8-b", Signal::Prompt { text: "go".into() }), true);
        bare.title_busy(Some(true));
        assert_eq!(bare.rest(|| true, |_, _| true), Rest::Again);
        assert_eq!(bare.rest(|| true, |_, _| true), Rest::No);
    }

    #[test]
    fn a_title_says_nothing_until_the_run_has_spun() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Started), true);
        // Under a multiplexer the glyph rests throughout.
        track.title_busy(Some(false));
        track.apply(&event("7-a", Signal::Prompt { text: "go".into() }), true);
        assert!(!track.may_rest());
        assert_eq!(track.rest(|| true, |_, _| true), Rest::No);
        // The spin of an earlier run counts for nothing in a new one.
        track.title_busy(Some(true));
        track.title_busy(Some(false));
        assert!(track.may_rest());
        track.apply(&event("8-b", Signal::Started), true);
        track.apply(&event("8-b", Signal::Prompt { text: "go".into() }), true);
        assert!(!track.may_rest());
        // Nor does a title that is not the agent's.
        track.title_busy(Some(true));
        track.title_busy(None);
        assert!(!track.may_rest());
    }

    #[test]
    fn every_hook_typing_or_change_of_glyph_starts_the_looking_over() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Prompt { text: "go".into() }), true);
        track.title_busy(Some(true));
        track.title_busy(Some(false));
        assert_eq!(track.rest(|| true, never), Rest::Again);
        // A dialog: its hook lands between the looks and the turn waits.
        track.apply(&event("7-a", Signal::Waiting { what: "Bash".into() }), true);
        assert_eq!(track.rest(|| true, never), Rest::No, "waiting is not working");
        // Esc at the dialog: typing makes it "working" under the same glyph,
        // and the looking starts over.
        assert!(track.typed());
        assert_eq!(track.rest(|| true, never), Rest::Again);
        // The same resting title again (a rename) is no new look.
        track.title_busy(Some(false));
        assert_eq!(track.rest(|| true, never), Rest::Ended);
        // A hook that leaves "working" as it is starts it over too.
        track.apply(&event("7-a", Signal::Prompt { text: "more".into() }), true);
        assert_eq!(track.rest(|| true, never), Rest::Again);
        track.apply(&event("7-a", Signal::Working), true);
        assert_eq!(track.rest(|| true, never), Rest::Again);
        // And spinning in between.
        track.title_busy(Some(true));
        track.title_busy(Some(false));
        assert_eq!(track.rest(|| true, never), Rest::Again);
        assert_eq!(track.rest(|| true, never), Rest::Ended);
    }

    #[test]
    fn only_a_gone_run_process_reaps() {
        let mut track = AgentTrack::default();
        track.apply(&event("7-a", Signal::Working), true);
        assert!(!track.reap(|_| false));
        assert!(track.reap(|pid| pid == 7));
        assert!(track.info().is_none());
        assert_eq!(track.apply(&event("7-a", Signal::Working), true), Changed::default(), "and the run is closed");
    }
}
