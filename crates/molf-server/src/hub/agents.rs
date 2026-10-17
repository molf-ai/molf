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
        if entry.meta.lock().unwrap().agent.typed() {
            self.changed(entry);
        }
    }

    /// One hook of an agent adapter, already translated into our terms.
    pub fn agent_event(self: &Arc<Self>, event: molf_agents::HookEvent) {
        let Ok(entry) = self.find(SessionId(event.session)) else { return };
        let config = self.config();
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            // A hook of the process that was here before a restart must not
            // touch what is here now (S8).
            if entry.incarnation() != event.incarnation || !meta.lifecycle.is_running() {
                return;
            }
            let changed = meta.agent.apply(&event, config.agents.names_from_prompt);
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
        if shown {
            self.changed(&entry);
        }
    }

    /// Notices an agent that dies without saying so: its process's end is
    /// handed in as the `Ended` it never sent.
    fn watch_agent(self: &Arc<Self>, entry: &Entry, event: &molf_agents::HookEvent, pid: u32) {
        let hub = Arc::downgrade(self);
        let ended = molf_agents::HookEvent { signal: molf_agents::Signal::Ended, ..event.clone() };
        match crate::process_watch::watch(pid, move || {
            if let Some(hub) = hub.upgrade() {
                hub.agent_event(ended);
            }
        }) {
            Ok(watch) => entry.meta.lock().unwrap().agent.adopt_watch(&event.run, watch),
            Err(error) => tracing::warn!("agent exit observation unavailable: {error}"),
        }
    }
}

// Signal zero checks existence without signalling the process. Never let an
// untrusted run token turn into kill(0) or a negative process-group target.
#[cfg(windows)]
pub(super) fn process_is_gone(pid: u32) -> bool {
    pid != 0 && !molf_platform::windows::process_alive(pid)
}

#[cfg(unix)]
pub(super) fn process_is_gone(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    if pid <= 0 {
        return false;
    }
    (unsafe { libc::kill(pid, 0) }) == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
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

#[cfg(test)]
mod tests {
    use super::process_is_gone;

    #[test]
    fn only_a_missing_positive_pid_proves_exit() {
        assert!(!process_is_gone(0));
        // A negative process group on Unix; on Windows a pid like any other.
        #[cfg(unix)]
        assert!(!process_is_gone(u32::MAX));
        assert!(!process_is_gone(std::process::id()));
        #[cfg(unix)]
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        #[cfg(windows)]
        let mut child = std::process::Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(!process_is_gone(pid));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(process_is_gone(pid));
    }
}
