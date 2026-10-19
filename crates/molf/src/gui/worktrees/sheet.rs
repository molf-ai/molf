//! "New worktree" (D315): a task's name, the project it is of, what it
//! starts from, and what comes with it — the `.env*` files, the setup, an
//! agent with a first prompt. The host's daemon makes it
//! (`CreateWorktree`); the sheet then opens its terminal and is done. What
//! the daemon says on the way — the repository it found, why it made
//! nothing — is said here, in the sheet, not in a toast.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, Focusable as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Subscription, Window, div, prelude::*,
};
use molf_core::projects::Kind;
use molf_layout::{Place, WindowId};
use molf_proto::{Call, CallResult, NewWorktree, WirePath, WorktreeBases, worktree};

use super::{refusal, start_line};
use crate::gui::{
    scale::{rems_from_px, scaled_px},
    shell::{self, Shell},
    table::HostId,
};
use crate::t;

/// A project a worktree can be made of: a folder of the list with a root.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub host: HostId,
    pub root: PathBuf,
    /// As the menu shows it: the project's name, and its host's when the
    /// window has more than one.
    pub label: String,
}

/// What the daemon said of the chosen project's repository.
enum Bases {
    Asking,
    Known(WorktreeBases),
    Refused(String),
}

/// Where the sheet is.
#[derive(PartialEq)]
enum Phase {
    Editing,
    /// `CreateWorktree` is on its way: the folder being made.
    Creating(String),
    Failed(String),
}

pub(crate) struct WorktreeSheet {
    window: WindowId,
    handle: AnyWindowHandle,
    targets: Vec<Target>,
    chosen: usize,
    bases: Bases,
    /// Which question about bases the answer is to: a project changed
    /// meanwhile drops the older answer.
    asked: u64,
    /// The base picked; `None` is the repository's default.
    base: Option<String>,
    name: Entity<InputState>,
    prompt: Entity<InputState>,
    copy_env: bool,
    setup: bool,
    agent: bool,
    phase: Phase,
    _subscriptions: Vec<Subscription>,
}

/// The projects a worktree can be made of, from `window`'s point of view,
/// and the one it is about: the folder of the session in front.
pub(crate) fn targets(shell: &Shell, window: WindowId) -> (Vec<Target>, usize) {
    let folders = shell.list_folders();
    let front = shell.front_of(window);
    let several = shell.hosts().len() > 1;
    let mut targets = Vec::new();
    let mut chosen = 0;
    for folder in folders.iter().filter(|f| !matches!(f.kind, Kind::Other(_)) && shell.connected_to(f.host)) {
        let Some(root) = folder.root.clone() else { continue };
        if front.is_some_and(|front| folder.rows.iter().any(|row| row.key == front))
            || (front.is_none() && shell.model().window(window).and_then(|w| w.space()) == Some(&folder.space()))
        {
            chosen = targets.len();
        }
        let label = match shell.far_name(folder.host).filter(|_| several) {
            Some(host) => t!("worktree-sheet-project-on", project = folder.name.as_str(), host = host),
            None => folder.name.clone(),
        };
        targets.push(Target { host: folder.host, root, label });
    }
    (targets, chosen)
}

/// `workspace::NewWorktree` in `window_id`.
pub fn open(window_id: WindowId, window: &mut Window, cx: &mut App) {
    open_for(window_id, None, window, cx);
}

/// The sheet with the project at `project` — a host and its folder —
/// chosen: "New worktree…" of a project's menu.
pub fn open_for(window_id: WindowId, project: Option<(HostId, PathBuf)>, window: &mut Window, cx: &mut App) {
    let (targets, mut chosen) = targets(shell::shell(cx).read(cx), window_id);
    if let Some((host, root)) = project
        && let Some(index) = targets.iter().position(|t| t.host == host && t.root == root)
    {
        chosen = index;
    }
    let handle = window.window_handle();
    let view = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("worktree-sheet-name-placeholder")));
        let prompt = cx.new(|cx| InputState::new(window, cx).placeholder(t!("worktree-sheet-prompt-placeholder")));
        let subscriptions = vec![
            cx.subscribe_in(&name, window, |this: &mut WorktreeSheet, _, event, _, cx| match event {
                InputEvent::PressEnter { .. } => this.create(cx),
                InputEvent::Change => {
                    if matches!(this.phase, Phase::Failed(_)) {
                        this.phase = Phase::Editing;
                    }
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&prompt, window, |this: &mut WorktreeSheet, _, event, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.create(cx);
                }
            }),
        ];
        let mut sheet = WorktreeSheet {
            window: window_id,
            handle,
            targets,
            chosen,
            bases: Bases::Asking,
            asked: 0,
            base: None,
            name,
            prompt,
            copy_env: true,
            setup: true,
            agent: true,
            phase: Phase::Editing,
            _subscriptions: subscriptions,
        };
        sheet.ask_bases(cx);
        sheet
    });
    let focus = view.read(cx).name.read(cx).focus_handle(cx);
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .title(SharedString::from(t!("worktree-sheet-title")))
            .w(scaled_px(520., window))
            // Enter is the fields' own Create: the dialog's would close it
            // before the daemon answered.
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

impl WorktreeSheet {
    fn target(&self) -> Option<&Target> {
        self.targets.get(self.chosen)
    }

    /// The chosen project's daemon is asked what a worktree of it starts
    /// from.
    fn ask_bases(&mut self, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        self.bases = Bases::Asking;
        self.base = None;
        let Some(target) = self.target().cloned() else { return };
        let me = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            let call = Call::WorktreeBases { folder: WirePath::new(&target.root) };
            shell.request(target.host, call, move |_, result, cx| {
                let _ = me.update(cx, |sheet, cx| sheet.take_bases(asked, result, cx));
            });
        });
    }

    fn take_bases(&mut self, asked: u64, result: CallResult, cx: &mut Context<Self>) {
        if asked != self.asked {
            return;
        }
        self.bases = match result {
            CallResult::WorktreeBases(bases) => Bases::Known(bases),
            other => Bases::Refused(refusal(&other)),
        };
        cx.notify();
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.chosen && index < self.targets.len() {
            self.chosen = index;
            self.phase = Phase::Editing;
            self.ask_bases(cx);
            cx.notify();
        }
    }

    /// The branch the typed name makes.
    fn branch(&self, cx: &App) -> String {
        worktree::slug(&self.name.read(cx).value())
    }

    /// Asked of the daemon, unless there is nothing to ask yet; the sheet
    /// stays until it answers.
    fn create(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Creating(_)) {
            return;
        }
        let (Some(target), Bases::Known(bases)) = (self.target().cloned(), &self.bases) else { return };
        let branch = self.branch(cx);
        if branch.is_empty() {
            self.phase = Phase::Failed(t!("worktree-sheet-name-empty"));
            cx.notify();
            return;
        }
        let request = NewWorktree {
            repo: bases.repo.clone(),
            branch: branch.clone(),
            base: Some(self.base.clone().unwrap_or_else(|| bases.default.clone())),
            path: None,
            fetch: true,
            copy_env: self.copy_env && !bases.env_files.is_empty(),
            setup: self.setup && bases.setup.is_some(),
        };
        let folder = worktree::folder_for(bases.repo.as_path(), &branch);
        let shown =
            shell::shell(cx).read(cx).home_of(target.host).map(|home| WirePath::new(&folder).display_from(Some(home)));
        self.phase = Phase::Creating(shown.unwrap_or_else(|| folder.display().to_string()));
        cx.notify();
        let agent = self.agent;
        let prompt = agent.then(|| self.prompt.read(cx).value().to_string()).filter(|p| !p.trim().is_empty());
        let (me, handle, window) = (cx.weak_entity(), self.handle, self.window);
        shell::later(cx, move |shell, cx| {
            let space =
                molf_layout::Space { host: target.host, root: Some(target.root.to_string_lossy().into_owned()) };
            shell.enter_space(window, Some(space), cx);
            let place = shell.spawn_place(Place::Window(window));
            shell.request(target.host, Call::CreateWorktree(request), move |shell, result, cx| match result {
                CallResult::WorktreeCreated(made) => {
                    let command = agent.then(|| shell.agent_command()).flatten();
                    shell.ask_worktrees(Some(target.host), true, cx);
                    let setup = made.setup.as_ref().map(|script| script.as_path());
                    let line = start_line(setup, command.as_deref());
                    let prompt = prompt.filter(|_| command.is_some());
                    let path = made.path.as_path().to_path_buf();
                    shell.start_in_at(target.host, path, line, prompt, place, cx);
                    // Outside the shell's update: closing it updates a window.
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| window.close_dialog(cx));
                    });
                }
                other => {
                    let said = refusal(&other);
                    let shown = me.update(cx, |sheet, cx| {
                        sheet.phase = Phase::Failed(said.clone());
                        cx.notify();
                    });
                    // The sheet was closed meanwhile: said in the window.
                    if shown.is_err() {
                        shell.notice(said, cx);
                    }
                }
            });
        });
    }

    fn project_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.target().map(|t| t.label.clone()).unwrap_or_default();
        let labels: Vec<String> = self.targets.iter().map(|t| t.label.clone()).collect();
        let (me, chosen) = (cx.weak_entity(), self.chosen);
        dropdown("worktree-project", current, move |menu| {
            labels.iter().enumerate().fold(menu, |menu, (index, label)| {
                let me = me.clone();
                menu.item(PopupMenuItem::new(label.clone()).checked(index == chosen).on_click(move |_, _, cx| {
                    let _ = me.update(cx, |sheet, cx| sheet.choose(index, cx));
                }))
            })
        })
    }

    fn base_menu(&self, bases: &WorktreeBases, cx: &mut Context<Self>) -> AnyElement {
        let current = self.base.clone().unwrap_or_else(|| bases.default.clone());
        let branches = bases.branches.clone();
        let me = cx.weak_entity();
        let picked = current.clone();
        dropdown("worktree-base", current, move |menu| {
            branches.iter().fold(menu, |menu, branch| {
                let (me, chosen) = (me.clone(), branch.clone());
                menu.item(PopupMenuItem::new(branch.clone()).checked(*branch == picked).on_click(move |_, _, cx| {
                    let chosen = chosen.clone();
                    let _ = me.update(cx, |sheet, cx| {
                        sheet.base = Some(chosen);
                        cx.notify();
                    });
                }))
            })
        })
    }

    /// A box to tick, with what it does under it.
    fn tick(&self, tick: Tick, cx: &mut Context<Self>) -> AnyElement {
        let Tick { id, label, detail, on, enabled, set } = tick;
        let muted = cx.theme().muted_foreground;
        let me = cx.weak_entity();
        let tick =
            Checkbox::new(id).checked(on && enabled).disabled(!enabled).label(label).on_click(move |checked, _, cx| {
                let checked = *checked;
                let _ = me.update(cx, |sheet, cx| {
                    set(sheet, checked);
                    cx.notify();
                });
            });
        v_flex()
            .gap_1()
            .child(div().debug_selector(move || id.into()).child(tick))
            .child(div().pl(rems_from_px(24.)).text_xs().text_color(muted).child(SharedString::from(detail)))
            .into_any_element()
    }

    /// What the repository offers: the base, the boxes, the prompt.
    fn offered(&self, bases: &WorktreeBases, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let label = |text: String| div().text_sm().child(SharedString::from(text));
        let mut parts =
            vec![v_flex().gap_2().child(label(t!("worktree-sheet-base"))).child(self.base_menu(bases, cx)).into_any()];
        let env = if bases.env_files.is_empty() {
            t!("worktree-sheet-copy-env-none")
        } else {
            t!("worktree-sheet-copy-env-files", files = bases.env_files.join(", "))
        };
        let copy = Tick {
            id: "worktree-copy-env",
            label: t!("worktree-sheet-copy-env"),
            detail: env,
            on: self.copy_env,
            enabled: !bases.env_files.is_empty(),
            set: |sheet, on| sheet.copy_env = on,
        };
        parts.push(self.tick(copy, cx));
        if let Some(file) = &bases.setup {
            let setup = Tick {
                id: "worktree-setup",
                label: t!("worktree-sheet-setup"),
                detail: t!("worktree-sheet-setup-from", file = file.as_str()),
                on: self.setup,
                enabled: true,
                set: |sheet, on| sheet.setup = on,
            };
            parts.push(self.tick(setup, cx));
        }
        let command = shell::shell(cx).read(cx).agent_command();
        let agent = Tick {
            id: "worktree-agent",
            label: t!("worktree-sheet-agent"),
            detail: match &command {
                Some(command) => t!("worktree-sheet-agent-command", command = command.as_str()),
                None => t!("worktree-sheet-agent-none"),
            },
            on: self.agent,
            enabled: command.is_some(),
            set: |sheet, on| sheet.agent = on,
        };
        parts.push(self.tick(agent, cx));
        if self.agent && command.is_some() {
            parts.push(div().debug_selector(|| "worktree-prompt".into()).child(Input::new(&self.prompt)).into_any());
        }
        parts
    }

    /// Where the asking is: making the worktree, or why it was not made.
    fn progress(&self, host: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        match &self.phase {
            Phase::Editing => None,
            Phase::Creating(folder) => Some(
                h_flex()
                    .debug_selector(|| "worktree-creating".into())
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .text_color(muted)
                    .child(Spinner::new().xsmall().color(muted))
                    .child(SharedString::from(t!("worktree-sheet-creating", folder = folder.as_str(), host = host)))
                    .into_any(),
            ),
            Phase::Failed(said) => Some(
                div()
                    .debug_selector(|| "worktree-error".into())
                    .text_sm()
                    .text_color(danger)
                    .child(SharedString::from(said.clone()))
                    .into_any(),
            ),
        }
    }
}

/// A box of the sheet: its id, what it says, and what it sets.
struct Tick {
    id: &'static str,
    label: String,
    detail: String,
    on: bool,
    enabled: bool,
    set: fn(&mut WorktreeSheet, bool),
}

/// A button that shows the current choice and opens the list of them.
fn dropdown(
    id: &'static str,
    current: String,
    items: impl Fn(gpui_kit::component::menu::PopupMenu) -> gpui_kit::component::menu::PopupMenu + 'static,
) -> AnyElement {
    let content = h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(SharedString::from(current)),
        )
        .child(Icon::new(IconName::ChevronDown).xsmall());
    div()
        .debug_selector(move || id.into())
        .child(
            Button::new(id)
                .outline()
                .small()
                .w_full()
                .child(content)
                .dropdown_menu(move |menu, window, _| items(menu.max_h(scaled_px(360., window)).scrollable(true))),
        )
        .into_any_element()
}

impl Render for WorktreeSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let mono = theme.mono_font_family.clone();
        let label = |text: String| div().text_sm().child(SharedString::from(text));
        if self.targets.is_empty() {
            return v_flex()
                .debug_selector(|| "worktree-sheet".into())
                .gap_4()
                .child(div().text_sm().child(SharedString::from(t!("worktree-sheet-no-project"))))
                .into_any_element();
        }
        let creating = matches!(self.phase, Phase::Creating(_));
        let host = self.target().map(|t| t.host);
        let host_name = host.map(|h| shell::shell(cx).read(cx).host_name(h)).unwrap_or_default();
        let branch = self.branch(cx);

        let mut body = v_flex().debug_selector(|| "worktree-sheet".into()).gap_4();
        body = body.child(v_flex().gap_2().child(label(t!("worktree-sheet-project"))).child(self.project_menu(cx)));

        // The name, and what it makes.
        let preview = match &self.bases {
            Bases::Known(bases) if !branch.is_empty() => {
                let folder = worktree::folder_for(bases.repo.as_path(), &branch);
                let home = host.and_then(|h| shell::shell(cx).read(cx).home_of(h).map(|p| p.to_path_buf()));
                let folder = WirePath::new(folder).display_from(home.as_deref());
                Some(t!("worktree-sheet-preview", branch = branch.as_str(), folder = folder))
            }
            _ => None,
        };
        body = body.child(
            v_flex()
                .gap_2()
                .child(label(t!("worktree-sheet-name")))
                .child(div().debug_selector(|| "worktree-name".into()).child(Input::new(&self.name)))
                .children(preview.map(|preview| {
                    div()
                        .debug_selector(|| "worktree-preview".into())
                        .text_xs()
                        .text_color(muted)
                        .font_family(mono.clone())
                        .child(SharedString::from(preview))
                })),
        );

        match &self.bases {
            Bases::Asking => {
                body = body.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().xsmall().color(muted))
                        .child(SharedString::from(t!("worktree-sheet-asking", host = host_name.as_str()))),
                );
            }
            Bases::Refused(said) => {
                body = body.child(
                    div()
                        .debug_selector(|| "worktree-refused".into())
                        .text_sm()
                        .text_color(danger)
                        .child(SharedString::from(said.clone())),
                );
            }
            Bases::Known(bases) => {
                let bases = bases.clone();
                body = body.children(self.offered(&bases, cx));
            }
        }
        body = body.children(self.progress(&host_name, cx));

        let ready = matches!(self.bases, Bases::Known(_)) && !creating;
        body.child(
            h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("worktree-cancel")
                        .label(t!("dialog-cancel"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    div().debug_selector(|| "worktree-create".into()).child(
                        Button::new("worktree-create")
                            .label(t!("worktree-sheet-create"))
                            .primary()
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    ),
                ),
        )
        .into_any_element()
    }
}
