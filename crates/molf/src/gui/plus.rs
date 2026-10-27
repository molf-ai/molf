//! What a "+" starts (D445): Claude Code, Codex or a plain terminal, chosen
//! from a small menu at the button — the tab bar's and a project head's.
//! Each item says its key, so the menu teaches the keys; it remembers
//! nothing. With `agent.plus_menu` off, or nothing but a terminal to offer
//! — no agent's command line, no program of the person's, no DeepSeek on
//! that host — there is no menu at all: "+" opens a terminal at once, as it
//! did before. The switch is its own, so that getting the old "+" back
//! costs neither the agent key nor a new worktree's agent, as emptying the
//! lines would.
//!
//! Between Codex and Terminal (D459): DeepSeek, a submenu of the models of
//! `openrouter.models`, each Claude Code on that model through OpenRouter —
//! there only while the host the "+" starts on has its OpenRouter key, as a
//! way to publish is there only while a paste service is — and then the
//! person's own programs of `agent.programs`. These have no key, so an item
//! of theirs is always its own click.
//!
//! What the person does not use, they tick off (D460): a right click on
//! either "+" opens the chooser — every entry that "+" could offer but a
//! terminal, ticked while it is shown — and the menu ends in the same
//! chooser, a submenu; a click writes `agent.plus_hidden`. The empty island
//! leaves out the same. The keys stay: hiding is the menu's, not the
//! command's.

use std::rc::Rc;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, App, Context, InteractiveElement as _, ParentElement as _, SharedString, Window, div};
use molf_keymap::actions::workspace as ws_actions;
use molf_layout::{Place, WindowId};
use molf_proto::{Call, CallResult, OPENROUTER, WirePath, openrouter_flag_ok, openrouter_model_ok};

use crate::{
    gui::{
        shell::{self, Shell},
        table::HostId,
        worktrees::{command_line, runs_claude},
    },
    t,
};

/// One thing a "+" starts, in the menu's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// `agent.command` (D318): Claude Code unless the person said another.
    Agent,
    /// `agent.codex_command`.
    Codex,
    /// Claude Code on this OpenRouter model (D459): the host's daemon makes
    /// its environment from the key it keeps.
    OpenRouter(String),
    /// One of `agent.programs` (D459): the command line typed.
    Program(String),
    /// A plain shell.
    Terminal,
}

/// What an item does when picked, where its command's key would do
/// something else: a project head's starts in the project's folder.
pub(crate) type Pick = Rc<dyn Fn(Start, &mut App)>;

/// An entry the person can take out of the "+" (D460), as the chooser
/// lists it. Terminal is not one: "+" always has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Agent,
    Codex,
    /// DeepSeek's submenu, whole.
    DeepSeek,
    /// One of `agent.programs`, by its label.
    Program(String),
}

impl Entry {
    /// The word `agent.plus_hidden` names it by: a program by its label,
    /// what the person sees and wrote, since its command may change.
    pub fn word(&self) -> String {
        match self {
            Entry::Agent => "agent".to_string(),
            Entry::Codex => "codex".to_string(),
            Entry::DeepSeek => "deepseek".to_string(),
            Entry::Program(label) => format!("program:{label}"),
        }
    }

    /// Whether the "+" shows it: the person has not ticked it off.
    pub fn shown(&self, shell: &Shell) -> bool {
        let word = self.word();
        !shell.settings().agent.plus_hidden.contains(&word)
    }

    /// What the chooser calls it: what the "+" menu does.
    fn label(&self, shell: &Shell) -> String {
        match self {
            Entry::Agent => Start::Agent.label(shell),
            Entry::Codex => Start::Codex.label(shell),
            Entry::DeepSeek => t!("plus-openrouter"),
            Entry::Program(label) => label.clone(),
        }
    }
}

impl Start {
    /// What the menu offers that has a key. An agent whose command line is
    /// empty is left out: "Terminal" opens the same thing; so is one the
    /// person ticked off (D460).
    pub fn offered(shell: &Shell) -> Vec<Start> {
        let agent = (shell.agent_command().is_some() && Entry::Agent.shown(shell)).then_some(Start::Agent);
        let codex = (shell.codex_command().is_some() && Entry::Codex.shown(shell)).then_some(Start::Codex);
        agent.into_iter().chain(codex).chain([Start::Terminal]).collect()
    }

    /// The line typed into the new terminal's shell, so that its `PATH`,
    /// the agents' shims among it, finds the program as for one typed by
    /// hand (D318); none for a terminal, nor for OpenRouter's, which the
    /// daemon types itself.
    pub fn line(&self, shell: &Shell) -> Option<String> {
        match self {
            Start::Agent => shell.agent_command(),
            Start::Codex => shell.codex_command(),
            Start::Program(command) => command_line(command),
            Start::OpenRouter(_) | Start::Terminal => None,
        }
    }

    /// The command of the same start: its key is said beside the item, and
    /// in the tab bar a pick is that command. None for what has no key.
    pub fn action(&self) -> Option<Box<dyn Action>> {
        match self {
            Start::Agent => Some(Box::new(ws_actions::NewAgent)),
            Start::Codex => Some(Box::new(ws_actions::NewCodex)),
            Start::Terminal => Some(Box::new(ws_actions::NewTerminal)),
            Start::OpenRouter(_) | Start::Program(_) => None,
        }
    }

    /// The item's name: the product's, unless `agent.command` starts
    /// another agent than Claude Code; a model's or a program's own.
    fn label(&self, shell: &Shell) -> String {
        match self {
            Start::Agent if shell.agent_command().is_some_and(|line| runs_claude(&line)) => t!("plus-claude"),
            Start::Agent => t!("plus-agent"),
            Start::Codex => t!("plus-codex"),
            Start::OpenRouter(model) => model_label(model).to_string(),
            Start::Program(command) => command.clone(),
            Start::Terminal => t!("plus-terminal"),
        }
    }
}

/// A model as DeepSeek's submenu shows it: the id without the leading `~`
/// of "the latest" and without the vendor the submenu already names.
pub(crate) fn model_label(id: &str) -> &str {
    let id = id.strip_prefix('~').unwrap_or(id);
    id.strip_prefix("deepseek/").unwrap_or(id)
}

/// The models DeepSeek offers on `host`: none while the host has no
/// OpenRouter key (D459), and none that is not a model's id — the daemon
/// would refuse it.
fn models_on(shell: &Shell, host: HostId) -> Vec<String> {
    if shell.openrouter_of(host).is_none() {
        return Vec::new();
    }
    shell
        .settings()
        .openrouter
        .models
        .iter()
        .map(|id| id.trim())
        .filter(|id| openrouter_model_ok(id))
        .map(str::to_string)
        .collect()
}

/// The person's programs (`agent.programs`) with a label and a command line.
fn programs(shell: &Shell) -> Vec<(String, String)> {
    shell
        .settings()
        .agent
        .programs
        .iter()
        .filter_map(|program| {
            let label = program.label.trim();
            (!label.is_empty()).then(|| Some((label.to_string(), command_line(&program.command)?))).flatten()
        })
        .collect()
}

/// The models DeepSeek's submenu shows on `host`: none while the person
/// has ticked DeepSeek off (D460).
fn shown_models(shell: &Shell, host: HostId) -> Vec<String> {
    if !Entry::DeepSeek.shown(shell) {
        return Vec::new();
    }
    models_on(shell, host)
}

/// The programs the menu shows: those the person has not ticked off.
fn shown_programs(shell: &Shell) -> Vec<(String, String)> {
    programs(shell).into_iter().filter(|(label, _)| Entry::Program(label.clone()).shown(shell)).collect()
}

/// The model the empty island's DeepSeek starts on `host` (D460): the
/// first the "+" menu would offer there, if it offers DeepSeek at all.
pub(crate) fn first_model(shell: &Shell, host: HostId) -> Option<String> {
    shown_models(shell, host).into_iter().next()
}

/// Whether a "+" starting on `host` opens the menu: the person has not
/// turned it off, and there is something besides a terminal that is not
/// ticked off (D460) — a menu of a terminal alone is none.
pub(crate) fn has_menu(shell: &Shell, host: HostId) -> bool {
    shell.settings().agent.plus_menu
        && (Start::offered(shell).len() > 1
            || !shown_programs(shell).is_empty()
            || !shown_models(shell, host).is_empty())
}

/// What a "+" starting on `host` could offer but a terminal (D460), shown
/// or not: an agent with a command line, DeepSeek where the host has the
/// key and there are models, each program with a label — once, since the
/// word that hides it hides every program of that label.
fn entries(shell: &Shell, host: HostId) -> Vec<Entry> {
    let agent = shell.agent_command().is_some().then_some(Entry::Agent);
    let codex = shell.codex_command().is_some().then_some(Entry::Codex);
    let deepseek = (!models_on(shell, host).is_empty()).then_some(Entry::DeepSeek);
    let mut entries: Vec<Entry> = agent.into_iter().chain(codex).chain(deepseek).collect();
    for (label, _) in programs(shell) {
        let entry = Entry::Program(label);
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries
}

/// Whether a "+" starting on `host` has anything to tick in its chooser
/// (D460): no agent line, no program, no DeepSeek there — nothing.
pub(crate) fn has_choices(shell: &Shell, host: HostId) -> bool {
    !entries(shell, host).is_empty()
}

/// The chooser of a "+" starting on `host` (D460), which a right click on
/// it opens: "Show in +", then each entry it could offer. Nothing to
/// choose, no items — and an empty menu is not drawn.
pub(crate) fn chooser(menu: PopupMenu, host: HostId, cx: &mut Context<PopupMenu>) -> PopupMenu {
    if !has_choices(shell::shell(cx).read(cx), host) {
        return menu;
    }
    choices(menu.label(t!("plus-show-in")), host, cx)
}

/// Each entry a "+" starting on `host` could offer, ticked while it does;
/// a click ticks it off or on, in the window's `settings.json`.
fn choices(mut menu: PopupMenu, host: HostId, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let items: Vec<(Entry, String, bool)> = {
        let shell = shell::shell(cx).read(cx);
        entries(shell, host)
            .into_iter()
            .map(|entry| {
                let (label, shown) = (entry.label(shell), entry.shown(shell));
                (entry, label, shown)
            })
            .collect()
    };
    for (entry, label, shown) in items {
        // Named for the window's tests, as the chat's choices are: an item
        // without a key has nothing else to be found by.
        let selector = format!("plus-show-{}", entry.word());
        let label = SharedString::from(label);
        let item = PopupMenuItem::element(move |_, _| {
            let selector = selector.clone();
            div().debug_selector(move || selector.clone()).child(label.clone())
        })
        .checked(shown)
        .on_click(move |_, _, cx| {
            let entry = entry.clone();
            shell::later(cx, move |shell, cx| shell.toggle_plus(entry, cx));
        });
        menu = menu.item(item);
    }
    menu
}

/// The menu's items for a "+" that starts on `host`, read from the
/// settings as it opens. Without `pick` an item with a key runs its
/// command, as its key would, and one without starts where the key of a
/// new agent of the window `here` would.
pub(crate) fn menu(
    mut menu: PopupMenu,
    host: HostId,
    here: WindowId,
    pick: Option<Pick>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    // Read out before a submenu, which wants the menu's context whole.
    let (keyed, models, programs) = {
        let shell = shell::shell(cx).read(cx);
        let keyed: Vec<(Start, String)> =
            Start::offered(shell).into_iter().map(|start| (start.clone(), start.label(shell))).collect();
        (keyed, shown_models(shell, host), shown_programs(shell))
    };
    let picked: Pick = pick.clone().unwrap_or_else(|| {
        Rc::new(move |start, cx| shell::later(cx, move |shell, cx| shell.launch_front(here, start, cx)))
    });
    for (start, label) in keyed {
        if start == Start::Terminal {
            if !models.is_empty() {
                let (models, picked) = (models.clone(), picked.clone());
                menu = menu.submenu(t!("plus-openrouter"), window, cx, move |menu, _, _| {
                    models.iter().fold(menu, |menu, model| {
                        let (start, picked) = (Start::OpenRouter(model.clone()), picked.clone());
                        menu.item(
                            PopupMenuItem::new(model_label(model).to_string())
                                .on_click(move |_, _, cx| picked(start.clone(), cx)),
                        )
                    })
                });
            }
            for (label, command) in &programs {
                let (start, picked) = (Start::Program(command.clone()), picked.clone());
                menu = menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| picked(start.clone(), cx)));
            }
        }
        let mut item = PopupMenuItem::new(label);
        if let Some(action) = start.action() {
            item = item.action(action);
        }
        if let Some(pick) = pick.clone() {
            item = item.on_click(move |_, _, cx| pick(start.clone(), cx));
        }
        menu = menu.item(item);
    }
    // The ticks where a click on "+" goes too (D460): the owner asked for
    // them there. Last, under a line, so that every item above keeps its
    // place; a right click on "+" opens them alone.
    menu.separator().submenu(t!("plus-show-in"), window, cx, move |menu, _, cx| choices(menu, host, cx))
}

/// The words of `agent.command` after its program, when that is Claude
/// Code: what Claude Code on OpenRouter is started with too (D459) —
/// `--dangerously-skip-permissions` as shipped. Another agent's flags are
/// not Claude Code's, and the line's own model is not OpenRouter's: a
/// `--model` and its value are left out — the model picked is the one.
fn claude_flags(command: &str) -> Vec<String> {
    if !runs_claude(command) {
        return Vec::new();
    }
    let mut words = command.split_whitespace().skip_while(|word| word.contains('=')).skip(1);
    let mut flags = Vec::new();
    while let Some(word) = words.next() {
        match word {
            "--model" => {
                words.next();
            }
            word if word.starts_with("--model=") => {}
            word => flags.push(word.to_string()),
        }
    }
    flags
}

impl Shell {
    /// `entry` ticked off the "+" or back on (D460): `agent.plus_hidden`
    /// written without its word or with it, the rest of the list as it was.
    pub fn toggle_plus(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let word = entry.word();
        let mut hidden = self.settings().agent.plus_hidden.clone();
        if hidden.contains(&word) {
            hidden.retain(|hidden| *hidden != word);
        } else {
            hidden.push(word);
        }
        self.edit_settings(vec![molf_settings::Edit::set(&["agent", "plus_hidden"], hidden)], cx);
    }

    /// `start` in a new terminal on `host` in `cwd`, shown at `place`.
    pub fn launch(
        &mut self,
        start: Start,
        host: HostId,
        cwd: std::path::PathBuf,
        place: Place,
        cx: &mut Context<Self>,
    ) {
        match start {
            Start::OpenRouter(model) => self.start_openrouter(host, cwd, model, place, cx),
            start => {
                let line = start.line(self);
                self.start_in(host, cwd, line, None, place, cx);
            }
        }
    }

    /// `start` where a new agent of `window` would start (D318): what the
    /// tab bar's "+" starts that has no key of its own.
    pub fn launch_front(&mut self, window: WindowId, start: Start, cx: &mut Context<Self>) {
        let (host, folder) = self.agent_folder(window);
        self.launch(start, host, folder, Place::Window(window), cx);
    }

    /// Claude Code on OpenRouter's `model` in a new terminal (D459): the
    /// small model of the settings — the model itself when that is no
    /// model's id — and the flags of `agent.command`. A word of those that
    /// the daemon would refuse is said by name, here, and nothing starts:
    /// left out, it could leave its flag to take the next word for its
    /// value. The key never comes here: the daemon has it.
    fn start_openrouter(
        &mut self,
        host: HostId,
        cwd: std::path::PathBuf,
        model: String,
        place: Place,
        cx: &mut Context<Self>,
    ) {
        if !self.connected_to(host) {
            return;
        }
        let small = self.settings().openrouter.small_model.trim().to_string();
        let small_model = if openrouter_model_ok(&small) { small } else { model.clone() };
        let flags = self.agent_command().map(|line| claude_flags(&line)).unwrap_or_default();
        if let Some(word) = flags.iter().find(|word| !openrouter_flag_ok(word)) {
            self.notice(t!("plus-openrouter-word", word = word.as_str()), cx);
            return;
        }
        let target = self.spawn_place(place);
        let call = Call::SpawnOpenRouter {
            cwd: WirePath::new(cwd),
            model,
            small_model,
            flags,
            cols: 80,
            rows: 24,
            name: None,
        };
        self.request(host, call, move |shell, result, cx| match result {
            CallResult::Spawned { session } => shell.show_spawned(host, session, target, cx),
            CallResult::Error(error) => shell.fail_about(host, Some(OPENROUTER), &error, cx),
            _ => {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_entry_is_hidden_by_its_own_word() {
        assert_eq!(Entry::Agent.word(), "agent");
        assert_eq!(Entry::Codex.word(), "codex");
        assert_eq!(Entry::DeepSeek.word(), "deepseek");
        assert_eq!(Entry::Program("fleffy-agent".into()).word(), "program:fleffy-agent");
    }

    #[test]
    fn a_model_is_shown_without_the_latest_mark_and_its_vendor() {
        assert_eq!(model_label("~deepseek/deepseek-pro-latest"), "deepseek-pro-latest");
        assert_eq!(model_label("deepseek/deepseek-v3.2"), "deepseek-v3.2");
        assert_eq!(model_label("qwen/qwen3-coder"), "qwen/qwen3-coder");
    }

    #[test]
    fn claude_on_openrouter_takes_the_flags_of_the_claude_line_only() {
        assert_eq!(claude_flags("claude --dangerously-skip-permissions"), ["--dangerously-skip-permissions"]);
        assert_eq!(claude_flags("FOO=1 /usr/bin/claude --verbose -c"), ["--verbose", "-c"]);
        assert!(claude_flags("claude").is_empty());
        assert!(claude_flags("codex --yolo").is_empty(), "another agent's flags are not Claude Code's");
    }

    #[test]
    fn the_model_of_the_claude_line_is_left_to_the_one_picked() {
        let line = "claude --model opus --dangerously-skip-permissions --model=claude-opus-4-1 -c";
        assert_eq!(claude_flags(line), ["--dangerously-skip-permissions", "-c"]);
        assert!(claude_flags("claude --model").is_empty());
    }
}
