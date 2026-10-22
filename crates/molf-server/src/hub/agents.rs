//! Agents (S7, S8): what their hooks say, what their titles name, and which
//! adapters were found.

use std::sync::Arc;

use molf_proto::{InstalledAgent, SessionId};

use super::Hub;
use crate::{
    entry::{Entry, Meta},
    names,
};

impl Hub {
    /// The agent adapters as last looked at.
    pub fn agents(&self) -> Vec<InstalledAgent> {
        self.agents.lock().unwrap().clone()
    }

    /// Looks for the agents again — a CLI installed since the daemon
    /// started — and hands `then` what was found, from another thread.
    pub fn rescan_agents(&self, then: impl FnOnce(Vec<InstalledAgent>) + Send + 'static) {
        crate::adapters::install(&self.dirs, self.agents.clone(), then);
    }

    /// The person typed into the session: see `AgentTrack::typed`.
    pub fn typed_into(&self, entry: &Entry) {
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            entry.input_epoch.fetch_add(1, std::sync::atomic::Ordering::Release);
            meta.agent.typed()
        };
        entry.mark_active();
        if changed {
            self.changed(entry);
            // Answered in the terminal: the chat's question is over too.
            self.chat_follow_agent(entry, None);
        }
    }

    /// One hook of an agent adapter, already translated into our terms.
    pub fn agent_event(self: &Arc<Self>, event: molf_agents::HookEvent) {
        let Ok(entry) = self.find(SessionId(event.session)) else { return };
        let config = self.config();
        let mut asked = None;
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            // A hook of the process that was here before a restart must not
            // touch what is here now (S8).
            if entry.incarnation() != event.incarnation || !meta.lifecycle.is_running() {
                return;
            }
            if !meta.agent.accepts(&event) {
                return;
            }
            let before = meta.agent.info().map(|a| a.state);
            let changed = meta.agent.apply(&event, config.agents.names_from_prompt);
            meta.agent.heard(std::time::SystemTime::now());
            let after = meta.agent.info().map(|a| a.state);
            // `idle_prompt` or the end of the person's compaction: no turn
            // was cut by a limit there (D457).
            if matches!(event.signal, molf_agents::Signal::Idle)
                && before == Some(molf_proto::AgentState::Working)
                && after == Some(molf_proto::AgentState::Present)
            {
                super::events::forget_stopped_turn(&mut meta);
            }
            if matches!(
                event.signal,
                molf_agents::Signal::Started
                    | molf_agents::Signal::Prompt { .. }
                    | molf_agents::Signal::Working
                    | molf_agents::Signal::Ended
            ) {
                meta.last_reply = None;
                meta.queue.awaiting_turn = false;
            }
            if before != after
                && event.agent == molf_agents::Agent::Claude
                && matches!(after, Some(molf_proto::AgentState::Done | molf_proto::AgentState::Waiting))
            {
                meta.last_reply = meta.agent.conversation().and_then(|c| {
                    crate::contain::contain("reply preview", || crate::reply_preview::read(&c.transcript)).flatten()
                });
            }
            // A question of the run listened to, and only while it waits:
            // a late one of a run that is over asks nothing (D293).
            if let molf_agents::Signal::Asked { tool, input } = &event.signal
                && meta.agent.run() == Some(event.run.as_str())
                && meta.agent.info().is_some_and(|agent| agent.state == molf_proto::AgentState::Waiting)
            {
                asked = Some(Self::chat_ask(tool, input));
            }
            let mut renamed = changed.name.is_some() && changed.name != meta.agent_name;
            if renamed {
                meta.agent_name = changed.name.clone();
            }
            // A title set before the run was heard of — a resumed
            // conversation shows its name at once, before `SessionStart` is
            // delivered — is looked at again now that there is a run it can
            // belong to.
            renamed |= name_from_agent(&mut meta, config.agents.names_from_agent);
            (changed.shown || renamed, changed.watch)
        };
        let (shown, watch) = changed;
        if let Some(pid) = watch {
            self.watch_agent(&entry, &event, pid);
        }
        let background = self.refresh_background(&entry);
        if shown || background {
            self.changed(&entry);
        }
        match &event.signal {
            // How to resume it, read now while the run's command line can
            // be (D296): a restart has only what was written down.
            molf_agents::Signal::Conversation { id, .. } => {
                let argv = molf_agents::run_pid(&event.run)
                    .and_then(|pid| molf_session::arguments(pid as i32))
                    .unwrap_or_default();
                let resume = event.agent.resume_args(&argv, &self.dirs.runtime, id).and_then(Result::ok);
                entry.meta.lock().unwrap().agent.note_resume(id, resume);
                self.keep();
            }
            molf_agents::Signal::Ended => self.keep(),
            _ => {}
        }
        // A session waiting for its turn to end to move to the chosen
        // account moves now that it has (D295).
        self.revisit_move(&entry, false);
        self.chat_follow_agent(&entry, asked);
        self.drain_queue(&entry);
    }

    /// Called on hooks and the existing output-driven process poll, including
    /// hidden sessions. No timer or screen subscription of its own.
    pub(super) fn refresh_background(&self, entry: &Entry) -> bool {
        // Serialize readers with hooks: an older screen must not overwrite
        // a newer count or cross a run change. Session reads release the
        // engine lock before emitting callbacks (molf-session::Shared).
        let mut meta = entry.meta.lock().unwrap();
        if !meta.agent.idle() || meta.agent.running() != Some(molf_agents::Agent::Claude) {
            return false;
        }
        let Some(session) = entry.live() else { return false };
        let count = crate::background::read(&session);
        meta.agent.background(count)
    }

    /// Notices an agent that dies without saying so: its process's end is
    /// handed in as the `Ended` it never sent.
    fn watch_agent(self: &Arc<Self>, entry: &Entry, event: &molf_agents::HookEvent, pid: u32) {
        let hub = Arc::downgrade(self);
        let ended = molf_agents::HookEvent { signal: molf_agents::Signal::Ended, ..event.clone() };
        match molf_platform::process::watch(pid, move || {
            if let Some(hub) = hub.upgrade() {
                hub.agent_event(ended);
            }
        }) {
            Ok(watch) => entry.meta.lock().unwrap().agent.adopt_watch(&event.run, watch),
            Err(error) => tracing::warn!("agent exit observation unavailable: {error}"),
        }
    }
}

/// The name the session's current agent put into the terminal title, taken
/// onto the ladder (S4, D106). Returns whether the name changed. Called for
/// every title, and Claude Code redraws its glyph about once a second while
/// it works: the same name again is no news.
pub(super) fn name_from_agent(meta: &mut Meta, enabled: bool) -> bool {
    if !enabled {
        return false;
    }
    let Some(agent) = meta.agent.running() else { return false };
    let Some(name) = agent.name_from_title(&meta.title).and_then(names::from_title) else { return false };
    meta.agent.titled();
    if meta.agent_name.as_ref() == Some(&name) {
        return false;
    }
    meta.agent_name = Some(name);
    true
}
