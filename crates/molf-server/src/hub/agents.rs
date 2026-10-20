//! Agents (S7, S8): what they report about themselves and what their titles
//! name.

use std::sync::Arc;

use molf_session::ProgramStatus;

use super::Hub;
use crate::{
    entry::{Entry, Meta},
    names,
};

impl Hub {
    /// A program in the session reported its state (OSC 7501).
    pub fn agent_status(self: &Arc<Self>, entry: &Entry, report: &ProgramStatus) {
        let names_from_agent = self.config().agents.names_from_agent;
        // On Unix the process in front is the terminal's foreground group,
        // the program itself whatever it runs; Windows names the newest
        // descendant, which may be a tool the agent started and is about to
        // leave — taken for the agent, its end would read as a crash.
        // Looked up only while the record does not know it yet: an agent
        // reports often while it works, and the answer would be dropped.
        // The session's own shell reporting — a `printf` in a hook — is no
        // program to outlive: it lives as long as the session, and a prompt
        // kept from ending its record by its pid would never come.
        #[cfg(unix)]
        let front = entry
            .meta
            .lock()
            .unwrap()
            .agent
            .wants_process(report)
            .then(|| entry.live().and_then(|s| s.foreground()))
            .flatten()
            .filter(|f| !f.leader)
            .and_then(|f| u32::try_from(f.pid).ok());
        #[cfg(not(unix))]
        let front = None;
        let shown = {
            let mut meta = entry.meta.lock().unwrap();
            meta.agent.reporting(report, front);
            let changed = meta.agent.status(report);
            // A title set before the first report — a resumed conversation
            // shows its name at once — is looked at again now that there is
            // an agent it can belong to.
            changed | name_from_agent(&mut meta, names_from_agent)
        };
        if shown {
            self.changed(entry);
        }
    }

    /// A shell prompt began (OSC 133 A).
    pub fn prompt_began(&self, entry: &Entry) {
        let mut meta = entry.meta.lock().unwrap();
        let alive = meta.agent.process().is_some_and(molf_platform::process::alive);
        let changed = meta.agent.prompt(alive);
        drop(meta);
        if changed {
            self.changed(entry);
        }
    }
}

/// The name the session's agent gave the conversation, taken onto the
/// ladder (S4, D106): the label of its own report when it gives one — any
/// program that speaks the protocol — else what it put into the terminal
/// title, for the programs known to put the name there. Returns whether the
/// name changed. Called for every title and report, and an agent redraws
/// often while it works: the same name again is no news.
pub(super) fn name_from_agent(meta: &mut Meta, enabled: bool) -> bool {
    if !enabled {
        return false;
    }
    let Some(app) = meta.agent.app() else { return false };
    let given = meta.agent.title().or_else(|| names::agent_title(app, &meta.title));
    let Some(name) = given.and_then(names::from_title) else { return false };
    if meta.agent_name.as_ref() == Some(&name) {
        return false;
    }
    meta.agent_name = Some(name);
    true
}
