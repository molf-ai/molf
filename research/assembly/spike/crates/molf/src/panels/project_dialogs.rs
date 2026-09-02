//! The two dialogs of the projects list: "New project…" and "Move to…".
//!
//! "New project…" is the only way a project comes to exist (D22). It asks
//! for one thing, a path, prefilled from the terminal in front of the
//! person, and says what that path would become before anything happens.
//! "Move to…" is the keyboard's way to file a session: the same palette
//! widget as the session switcher, over the projects.

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, PathPromptOptions, Render,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    command::{Command, CommandItem, CommandState},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use molf_model::{TabId, WindowId, project};

use crate::{
    actions::ConfirmDialog,
    t,
    workspace::{PathCheck, Workspace, folder_name, home_dir},
};

pub struct NewProjectDialog {
    workspace: Entity<Workspace>,
    window_id: WindowId,
    /// "Move to new project…": the session to file under what gets made.
    tab: Option<TabId>,
    input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl NewProjectDialog {
    /// Open the dialog, prefilled from the given session or the window's
    /// active one: the repository root when the folder is in one, else the
    /// folder itself (П3).
    pub fn open(workspace: Entity<Workspace>, window_id: WindowId, tab: Option<TabId>, window: &mut Window, cx: &mut App) {
        let initial = {
            let ws = workspace.read(cx);
            let source = tab.or_else(|| ws.windows.get(&window_id).and_then(|r| r.active_tab));
            let cwd = source.and_then(|t| ws.tabs.get(&t)).map(|t| t.cwd.clone()).unwrap_or_else(home_dir);
            let resolved = project::resolve(&cwd);
            if resolved.git.is_some() { resolved.root } else { cwd }
        };
        let view = cx.new(|cx| Self::new(workspace, window_id, tab, initial, window, cx));
        let input = view.read(cx).input.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog.title(SharedString::from(t!("new-project-title"))).w(px(560.)).content(move |content, _, _| content.child(view.clone()))
        });
        // The field exists once the dialog is drawn; focus it then.
        window.defer(cx, move |window, cx| {
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
    }

    fn new(workspace: Entity<Workspace>, window_id: WindowId, tab: Option<TabId>, initial: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("new-project-path")));
        input.update(cx, |state, cx| state.set_value(initial.to_string_lossy().into_owned(), window, cx));
        // The hint under the field follows every keystroke. Enter is not
        // taken from here: the dialog closes on it before the event lands,
        // and a closed dialog drops this view with the subscription. The
        // `ConfirmDialog` binding in `render` catches it first.
        let subscriptions = vec![cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        Self { workspace, window_id, tab, input, _subscriptions: subscriptions }
    }

    fn check(&self, cx: &App) -> PathCheck {
        self.workspace.read(cx).check_project_path(&self.input.read(cx).value())
    }

    /// Create, or show the project that already covers the path.
    fn primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.check(cx) {
            PathCheck::NoSuchFolder => {}
            PathCheck::Exists(root) | PathCheck::Inside(root) => {
                window.close_dialog(cx);
                self.reveal(root, window, cx);
            }
            PathCheck::Git { .. } | PathCheck::Folder(_) => {
                let typed = self.input.read(cx).value().to_string();
                let tab = self.tab;
                let created = self.workspace.update(cx, |ws, cx| {
                    let root = ws.create_project(&typed, cx);
                    if let (Some(root), Some(tab)) = (root.clone(), tab) {
                        ws.move_home(tab, Some(root), cx);
                    }
                    root
                });
                if created.is_some() {
                    window.close_dialog(cx);
                }
            }
        }
    }

    /// Put the list's cursor on a project, so "Show" means something.
    fn reveal(&self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.workspace.read(cx).windows.get(&self.window_id).and_then(|r| r.projects_panel.clone()).and_then(|p| p.upgrade());
        if let Some(panel) = panel {
            panel.update(cx, |panel, cx| panel.reveal_project(root, window, cx));
        }
    }

    /// The platform's folder picker; its answer lands in the field.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from(t!("new-project-title"))),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.input.update(cx, |state, cx| state.set_value(path.to_string_lossy().into_owned(), window, cx));
                });
            }
        })
        .detach();
    }
}

impl Render for NewProjectDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let check = self.check(cx);
        let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
        let name_of = |root: &PathBuf| self.workspace.read(cx).projects.get(root).map(|p| p.name.clone()).unwrap_or_else(|| folder_name(root));
        let (hint, primary, enabled) = match &check {
            PathCheck::NoSuchFolder => (t!("check-no-folder"), t!("new-project-create"), false),
            PathCheck::Exists(root) => {
                let name = name_of(root);
                (t!("check-exists", name = name.as_str()), t!("new-project-show"), true)
            }
            PathCheck::Inside(root) => {
                let name = name_of(root);
                (t!("check-inside", name = name.as_str()), t!("new-project-show"), true)
            }
            PathCheck::Git { root, branch, typed } => {
                let root_text = root.to_string_lossy().into_owned();
                let hint = match branch {
                    Some(branch) if root == typed => t!("check-git", branch = branch.as_str()),
                    Some(branch) => t!("check-git-root", root = root_text.as_str(), branch = branch.as_str()),
                    None => t!("check-git-nobranch"),
                };
                (hint, t!("new-project-create"), true)
            }
            PathCheck::Folder(_) => (t!("check-folder"), t!("new-project-create"), true),
        };
        let refused = matches!(check, PathCheck::NoSuchFolder);

        v_flex()
            .key_context("NewProjectDialog")
            .on_action(cx.listener(|this, _: &ConfirmDialog, window, cx| this.primary(window, cx)))
            .gap(px(10.))
            .child(div().text_sm().text_color(muted).child(SharedString::from(t!("new-project-path"))))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.input)))
                    .child(
                        Button::new("browse")
                            .label(t!("new-project-browse"))
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .child(div().text_xs().text_color(if refused { warning } else { muted }).child(SharedString::from(hint)))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(Button::new("cancel").label(t!("new-project-cancel")).small().ghost().on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(
                        Button::new("primary")
                            .label(primary)
                            .small()
                            .primary()
                            .disabled(!enabled)
                            .on_click(cx.listener(|this, _, window, cx| this.primary(window, cx))),
                    ),
            )
    }
}

/// Where the picker can file a session.
#[derive(Clone)]
enum Target {
    Free,
    Project(PathBuf),
    New,
}

/// "Move to…": the projects, "No project", and a way to make a new one,
/// in the palette widget so it works from the terminal without the list.
pub fn open_move_picker(workspace: Entity<Workspace>, window_id: WindowId, tab: TabId, window: &mut Window, cx: &mut App) {
    let search = cx.new(|cx| CommandState::new(window, cx));
    let focus_on_mount = Rc::new(Cell::new(true));
    window.open_dialog(cx, move |dialog, _, _| {
        let (search, workspace, focus_on_mount) = (search.clone(), workspace.clone(), focus_on_mount.clone());
        dialog.close_button(false).overlay_closable(true).p_0().w(px(480.)).content(move |content, window, cx| {
            if focus_on_mount.replace(false) {
                let search = search.clone();
                window.defer(cx, move |window, cx| search.update(cx, |state, cx| state.focus(window, cx)));
            }
            let (targets, items) = picker_entries(&workspace, tab, cx);
            let confirm = {
                let workspace = workspace.clone();
                move |index: IndexPath, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    match targets.get(index.row).cloned() {
                        Some(Target::Free) => workspace.update(cx, |ws, cx| ws.move_home(tab, None, cx)),
                        Some(Target::Project(root)) => workspace.update(cx, |ws, cx| ws.move_home(tab, Some(root), cx)),
                        Some(Target::New) => {
                            // After this dialog has gone, not on top of it.
                            let workspace = workspace.clone();
                            window.defer(cx, move |window, cx| NewProjectDialog::open(workspace, window_id, Some(tab), window, cx));
                        }
                        None => {}
                    }
                }
            };
            content.child(
                Command::new(&search)
                    .bordered(false)
                    .placeholder(t!("picker-placeholder"))
                    .items(items)
                    .min_h(px(200.))
                    .max_h(px(320.))
                    .on_confirm(confirm),
            )
        })
    });
}

fn picker_entries(workspace: &Entity<Workspace>, tab: TabId, cx: &App) -> (Vec<Target>, Vec<CommandItem>) {
    let ws = workspace.read(cx);
    let home = ws.tabs.get(&tab).and_then(|t| t.home.clone());
    let mut targets = vec![Target::Free];
    let mut items = vec![CommandItem::new().label(SharedString::from(t!("group-no-project"))).checked(home.is_none())];
    let mut projects: Vec<(PathBuf, String, u8)> = ws.projects.values().map(|p| (p.root.clone(), p.name.clone(), p.color)).collect();
    projects.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
    for (root, name, color) in projects {
        let color = ws.palette(color, cx);
        let (label, path) = (SharedString::from(name.clone()), SharedString::from(root.to_string_lossy().into_owned()));
        let muted = cx.theme().muted_foreground;
        items.push(
            CommandItem::new()
                .label(SharedString::from(name))
                .keywords([root.to_string_lossy().into_owned()])
                .checked(home.as_ref() == Some(&root))
                .child(move |_, _| {
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .w_full()
                        .child(div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(color).flex_none())
                        .child(div().text_sm().child(label.clone()))
                        .child(div().flex_1().min_w_0().text_xs().text_color(muted).whitespace_nowrap().overflow_hidden().child(path.clone()))
                }),
        );
        targets.push(Target::Project(root));
    }
    targets.push(Target::New);
    items.push(CommandItem::new().label(SharedString::from(t!("projects-new-project"))));
    (targets, items)
}
