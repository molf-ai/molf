//! Agents and git worktrees from the window, Orca's way (D315–D319): a new
//! agent where the work is (`workspace::NewAgent`), a new worktree for a
//! task with its agent in it (`workspace::NewWorktree`, `sheet`), and a
//! worktree removed without losing what the person did not agree to lose,
//! with an undo (`remove`); what the host knows of a worktree under the
//! pointer (`card`, D353) and the old ones cleaned up together (`cleanup`,
//! D354). The git and the files are the host's
//! daemon's (`CreateWorktree`, `RemoveWorktree`); here is what is typed
//! into the terminals, and when.

pub(crate) mod card;
pub(crate) mod cleanup;
pub(crate) mod remove;
pub(crate) mod sheet;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui_kit::Context;
use molf_layout::{Place, WindowId};
use molf_proto::{AgentState, Call, CallResult, Spawn, Update, WirePath, WorktreeFailure};

use crate::{
    gui::{
        shell::Shell,
        table::{HostId, Key, key, wire},
    },
    t,
};

/// How long a new agent is given after it said it started before its
/// first prompt goes in: Claude Code's `SessionStart` comes as it starts,
/// a moment before its prompt takes a paste.
const SETTLE: Duration = Duration::from_millis(1500);

/// How long a first prompt waits for its agent — through a setup that
/// installs a project's packages — before it is given up.
const PATIENCE: Duration = Duration::from_secs(30 * 60);

/// First prompts waiting for the agent of a new worktree to be ready
/// (D315): sent with `Submit` (D291), once.
#[derive(Default)]
pub(in crate::gui) struct Prompts {
    waiting: HashMap<Key, Waiting>,
}

struct Waiting {
    text: String,
    incarnation: u32,
    since: Instant,
    /// Its turn to go is taken: the settle is running, or the call is on
    /// its way.
    going: bool,
}

/// The words of `agent.command` as a command line; `None` for none.
pub(crate) fn command_line(command: &str) -> Option<String> {
    let command = command.trim();
    (!command.is_empty()).then(|| command.to_string())
}

/// Whether `command` runs Claude Code: its first word that is not a
/// variable set for it is `claude`, by any path. A conversation of Claude
/// Code is resumed with it; with another agent's command it is resumed by
/// `claude`.
pub(crate) fn runs_claude(command: &str) -> bool {
    command
        .split_whitespace()
        .find(|word| !word.contains('='))
        .and_then(|program| Path::new(program).file_name())
        .is_some_and(|name| name == "claude")
}

/// `text` in single quotes for the host's shell.
pub(crate) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// What is typed into a new worktree's shell: its setup, and the agent
/// only once the setup succeeded — a failed one stays on screen with the
/// shell under it.
pub(crate) fn start_line(setup: Option<&Path>, agent: Option<&str>) -> Option<String> {
    let setup = setup.map(|script| format!("bash {}", quote(&script.to_string_lossy())));
    match (setup, agent) {
        (Some(setup), Some(agent)) => Some(format!("{setup} && {agent}")),
        (Some(setup), None) => Some(setup),
        (None, agent) => agent.map(str::to_string),
    }
}

/// Why a worktree call did nothing, in words (PR8): the host's own words of
/// git quoted.
pub(crate) fn describe(failure: &WorktreeFailure) -> String {
    match failure {
        WorktreeFailure::NotARepository { path } => t!("worktree-not-a-repository", path = path.display()),
        WorktreeFailure::Exists { path } => t!("worktree-exists", path = path.display()),
        WorktreeFailure::BadBranch { branch } => t!("worktree-bad-branch", branch = branch.as_str()),
        WorktreeFailure::Main => t!("worktree-main"),
        WorktreeFailure::Dirty { changes } => {
            let count = *changes;
            t!("worktree-dirty", count = count)
        }
        WorktreeFailure::Git { said } => t!("worktree-git", said = said.as_str()),
    }
}

/// What the answer to a worktree call says when it is not the answer
/// asked for: its own refusal, or any call's error — "not connected" too.
pub(crate) fn refusal(result: &CallResult) -> String {
    match result {
        CallResult::WorktreeRefused(failure) => describe(failure),
        CallResult::Error(error) => crate::errors::describe(error),
        other => format!("{other:?}"),
    }
}

impl Shell {
    /// `agent.command` as a command line; `None` when it is empty.
    pub fn agent_command(&self) -> Option<String> {
        command_line(&self.settings().agent.command)
    }

    /// `agent.codex_command` as a command line (D445); `None` when it is
    /// empty.
    pub fn codex_command(&self) -> Option<String> {
        command_line(&self.settings().agent.codex_command)
    }

    /// Where a new agent of `window` works (D318): the top of the worktree
    /// of the session in front — the folder Claude Code keys its
    /// conversations by — else that session's folder, on its host; from an
    /// empty window, where a new terminal would open.
    pub fn agent_folder(&self, window: WindowId) -> (HostId, PathBuf) {
        let front = self.front_of(window).and_then(|session| Some((session, self.session(session)?)));
        if let Some((session, info)) = front {
            let folder = info.repo.as_ref().map_or(info.cwd.as_path(), |repo| repo.worktree.as_path());
            return (session.host, folder.to_path_buf());
        }
        self.new_terminal_at(window, None)
    }

    /// `workspace::NewAgent` (D318): a new terminal in the window's active
    /// group with `agent.command` typed into its shell.
    pub fn new_agent(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let (host, folder) = self.agent_folder(window);
        let line = self.agent_command();
        self.start_in(host, folder, line, None, Place::Window(window), cx);
    }

    /// `workspace::NewCodex` (D445): the same, with `agent.codex_command`
    /// — "Codex" of the tab bar's "+".
    pub fn new_codex(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let (host, folder) = self.agent_folder(window);
        let line = self.codex_command();
        self.start_in(host, folder, line, None, Place::Window(window), cx);
    }

    /// A new terminal on `host` in `cwd`, shown at `place`, with `line`
    /// submitted into its shell — the daemon pastes it and presses Enter
    /// itself, whole across the network (D291) — and `prompt` given to its
    /// agent once that is ready.
    pub fn start_in(
        &mut self,
        host: HostId,
        cwd: PathBuf,
        line: Option<String>,
        prompt: Option<String>,
        place: Place,
        cx: &mut Context<Self>,
    ) {
        let target = self.spawn_place(place);
        self.start_in_at(host, cwd, line, prompt, target, cx);
    }

    pub(in crate::gui) fn start_in_at(
        &mut self,
        host: HostId,
        cwd: PathBuf,
        line: Option<String>,
        prompt: Option<String>,
        place: crate::gui::shell::spaces::SpawnPlace,
        _: &mut Context<Self>,
    ) {
        if !self.connected_to(host) {
            return;
        }
        let request =
            Spawn { cwd: WirePath::new(cwd), program: None, args: Vec::new(), cols: 80, rows: 24, name: None };
        self.request(host, Call::Spawn(request), move |shell, result, cx| match result {
            CallResult::Spawned { session } => {
                let (id, incarnation) = (session.id, session.incarnation);
                shell.show_spawned(host, session, place, cx);
                if let Some(text) = prompt.filter(|text| !text.trim().is_empty()) {
                    let waiting = Waiting { text, incarnation, since: Instant::now(), going: false };
                    shell.prompts.waiting.insert(key(host, id), waiting);
                }
                if let Some(text) = line {
                    let call = Call::Submit { session: id, incarnation, text, attachments: Vec::new() };
                    shell.request(host, call, move |shell, result, cx| {
                        if let CallResult::Error(error) = result {
                            shell.prompts.waiting.remove(&key(host, id));
                            shell.fail(host, &error, cx);
                        }
                    });
                }
            }
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {}
        });
    }

    /// A first prompt whose agent has just become ready goes in, after a
    /// moment's settle; one whose session ended is given up. Called with
    /// every change of a host's list.
    pub(in crate::gui) fn prompt_when_ready(&mut self, host: HostId, update: &Update, cx: &mut Context<Self>) {
        let session = match update {
            Update::SessionChanged { session } | Update::SessionAdded { session } => session,
            Update::SessionRemoved { session } => {
                self.prompts.waiting.remove(&key(host, *session));
                return;
            }
            _ => return,
        };
        let id = key(host, session.id);
        let Some(waiting) = self.prompts.waiting.get_mut(&id) else { return };
        if waiting.since.elapsed() > PATIENCE || waiting.incarnation != session.incarnation {
            self.prompts.waiting.remove(&id);
            return;
        }
        let state = session.agent.as_ref().map(|agent| agent.state);
        // A turn began without it: the person typed first, and a prompt
        // arriving after their turn would be a surprise.
        if !waiting.going && matches!(state, Some(AgentState::Working | AgentState::Done)) {
            self.prompts.waiting.remove(&id);
            return;
        }
        if state != Some(AgentState::Present) || waiting.going {
            return;
        }
        waiting.going = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |shell, cx| shell.send_prompt(id, cx));
        })
        .detach();
    }

    /// The first prompt of `session`, into its agent. Refused because the
    /// agent asks something first — a folder to trust — it waits for the
    /// agent to be ready again.
    fn send_prompt(&mut self, session: Key, _: &mut Context<Self>) {
        let Some(waiting) = self.prompts.waiting.get(&session) else { return };
        let still = self.session(session).is_some_and(|info| {
            info.incarnation == waiting.incarnation
                && info.agent.as_ref().is_some_and(|agent| matches!(agent.state, AgentState::Present))
        });
        if !still {
            // Asked something meanwhile: the next "ready" starts the settle
            // again.
            if let Some(waiting) = self.prompts.waiting.get_mut(&session) {
                waiting.going = false;
            }
            return;
        }
        let call = Call::Submit {
            session: wire(session),
            incarnation: waiting.incarnation,
            text: waiting.text.clone(),
            attachments: Vec::new(),
        };
        let host = session.host;
        self.request(host, call, move |shell, result, cx| match result {
            CallResult::Error(error) if error.reason() == Some(molf_proto::RefusedReason::AgentAsking) => {
                if let Some(waiting) = shell.prompts.waiting.get_mut(&session) {
                    waiting.going = false;
                }
            }
            CallResult::Error(error) => {
                shell.prompts.waiting.remove(&session);
                shell.fail(host, &error, cx);
            }
            _ => {
                shell.prompts.waiting.remove(&session);
            }
        });
    }

    /// Whether a first prompt still waits for the agent of `session`.
    #[cfg(test)]
    pub(in crate::gui) fn prompt_waits(&self, session: Key) -> bool {
        self.prompts.waiting.contains_key(&session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_is_typed_after_a_setup_that_succeeded() {
        let script = Path::new("/home/u/Git/app/.git/worktrees/app-x/flof-setup.sh");
        assert_eq!(
            start_line(Some(script), Some("claude --dangerously-skip-permissions")).unwrap(),
            "bash '/home/u/Git/app/.git/worktrees/app-x/flof-setup.sh' && claude --dangerously-skip-permissions"
        );
        assert_eq!(start_line(None, Some("claude")).unwrap(), "claude");
        assert_eq!(start_line(Some(Path::new("/s's")), None).unwrap(), r"bash '/s'\''s'");
        assert_eq!(start_line(None, None), None, "a plain terminal");
    }

    #[test]
    fn claude_is_known_by_its_program_not_by_its_flags() {
        assert!(runs_claude("claude --dangerously-skip-permissions"));
        assert!(runs_claude("CLAUDE_CONFIG_DIR=/h/.claude-b /usr/local/bin/claude"));
        assert!(!runs_claude("codex --yolo"));
        assert!(!runs_claude("echo claude"));
        assert!(!runs_claude(""));
        assert_eq!(command_line("  claude  "), Some("claude".into()));
        assert_eq!(command_line(" "), None);
    }
}
