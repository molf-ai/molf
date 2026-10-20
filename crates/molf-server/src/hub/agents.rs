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
        let shown = {
            let mut meta = entry.meta.lock().unwrap();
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
        if entry.meta.lock().unwrap().agent.prompt() {
            self.changed(entry);
        }
    }
}

/// The name the session's agent put into the terminal title, taken onto the
/// ladder (S4, D106). Returns whether the name changed. Called for every
/// title, and an agent redraws its title often while it works: the same name
/// again is no news.
pub(super) fn name_from_agent(meta: &mut Meta, enabled: bool) -> bool {
    if !enabled {
        return false;
    }
    let Some(app) = meta.agent.app() else { return false };
    let Some(name) = names::agent_title(app, &meta.title).and_then(names::from_title) else { return false };
    if meta.agent_name.as_ref() == Some(&name) {
        return false;
    }
    meta.agent_name = Some(name);
    true
}
