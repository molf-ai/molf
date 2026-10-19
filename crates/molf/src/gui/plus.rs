//! What a "+" starts (D445): Claude Code, Codex or a plain terminal, chosen
//! from a small menu at the button — the tab bar's and a project head's.
//! Each item says its key, so the menu teaches the keys; it remembers
//! nothing. With `agent.plus_menu` off, or no agent's command line left,
//! there is no menu at all: "+" opens a terminal at once, as it did before.
//! The switch is its own, so that getting the old "+" back costs neither
//! the agent key nor a new worktree's agent, as emptying the lines would.

use std::rc::Rc;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, App};
use molf_keymap::actions::workspace as ws_actions;

use crate::{
    gui::{shell::Shell, worktrees::runs_claude},
    t,
};

/// One thing a "+" starts, in the menu's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// `agent.command` (D318): Claude Code unless the person said another.
    Agent,
    /// `agent.codex_command`.
    Codex,
    /// A plain shell.
    Terminal,
}

/// What an item does when picked, where its command's key would do
/// something else: a project head's starts in the project's folder.
pub(crate) type Pick = Rc<dyn Fn(Start, &mut App)>;

impl Start {
    /// What the menu offers. An agent whose command line is empty is left
    /// out: "Terminal" opens the same thing.
    pub fn offered(shell: &Shell) -> Vec<Start> {
        let agent = shell.agent_command().is_some().then_some(Start::Agent);
        let codex = shell.codex_command().is_some().then_some(Start::Codex);
        agent.into_iter().chain(codex).chain([Start::Terminal]).collect()
    }

    /// The line typed into the new terminal's shell, so that its `PATH`,
    /// the agents' shims among it, finds the program as for one typed by
    /// hand (D318); none for a terminal.
    pub fn line(self, shell: &Shell) -> Option<String> {
        match self {
            Start::Agent => shell.agent_command(),
            Start::Codex => shell.codex_command(),
            Start::Terminal => None,
        }
    }

    /// The command of the same start: its key is said beside the item, and
    /// in the tab bar a pick is that command.
    pub fn action(self) -> Box<dyn Action> {
        match self {
            Start::Agent => Box::new(ws_actions::NewAgent),
            Start::Codex => Box::new(ws_actions::NewCodex),
            Start::Terminal => Box::new(ws_actions::NewTerminal),
        }
    }

    /// The item's name: the product's, unless `agent.command` starts
    /// another agent than Claude Code.
    fn label(self, shell: &Shell) -> String {
        match self {
            Start::Agent if shell.agent_command().is_some_and(|line| runs_claude(&line)) => t!("plus-claude"),
            Start::Agent => t!("plus-agent"),
            Start::Codex => t!("plus-codex"),
            Start::Terminal => t!("plus-terminal"),
        }
    }
}

/// Whether a "+" opens the menu: the person has not turned it off, and
/// there is something besides a terminal.
pub(crate) fn has_menu(shell: &Shell) -> bool {
    shell.settings().agent.plus_menu && Start::offered(shell).len() > 1
}

/// The menu's items, read from the settings as it opens. Without `pick`
/// an item runs its command, as its key would.
pub(crate) fn menu(mut menu: PopupMenu, shell: &Shell, pick: Option<Pick>) -> PopupMenu {
    for start in Start::offered(shell) {
        let mut item = PopupMenuItem::new(start.label(shell)).action(start.action());
        if let Some(pick) = pick.clone() {
            item = item.on_click(move |_, _, cx| pick(start, cx));
        }
        menu = menu.item(item);
    }
    menu
}

impl Shell {
    /// `start` in a new terminal on `host` in `cwd`, shown at `place`.
    pub fn launch(
        &mut self,
        start: Start,
        host: crate::gui::table::HostId,
        cwd: std::path::PathBuf,
        place: molf_layout::Place,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let line = start.line(self);
        self.start_in(host, cwd, line, None, place, cx);
    }
}
