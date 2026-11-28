//! Agents (S7, S8): what they report about themselves and what their titles
//! name.

use std::sync::Arc;

use molf_session::ProgramStatus;

use super::Hub;
use crate::entry::Entry;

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
            .agent_wants_process(report)
            .then(|| entry.live().and_then(|s| s.foreground()))
            .flatten()
            .filter(|f| !f.leader)
            .and_then(|f| u32::try_from(f.pid).ok());
        #[cfg(not(unix))]
        let front = None;
        if entry.agent_reported(report, front, names_from_agent) {
            self.changed(entry);
        }
    }

    /// A shell prompt began (OSC 133 A).
    pub fn prompt_began(&self, entry: &Entry) {
        if entry.prompt_began(molf_platform::process::alive) {
            self.changed(entry);
        }
    }
}
