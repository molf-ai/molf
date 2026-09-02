//! The projects list: the projects a person registered, each with the
//! sessions filed under it, and the sessions filed under none.
//!
//! The rows are drawn here rather than with the widget library's sidebar
//! menu: a row needs a second line, hover affordances, a double-click, a
//! drop target and a keyboard cursor, and the menu has none of those. It is
//! a map, not a feed (D20): it redraws on [`ListChanged`] and on nothing
//! else, its rows are keyed by session id, and nothing in it animates.
//! Nothing here registers a project (D22): that is the dialog's job.

use std::{collections::HashSet, path::PathBuf};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    Pixels, Point, Render, SharedString, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};
use molf_model::{TabId, WindowId};

use crate::{
    actions::*,
    agent::AgentState,
    config::LiveTitle,
    panels::project_dialogs::{NewProjectDialog, open_move_picker},
    t,
    workspace::{ListChanged, Tab, Workspace, home_dir, short_path},
};

pub const NAME: &str = "Projects";

/// What the keyboard cursor can rest on.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Row {
    Project(PathBuf),
    Session(TabId),
    /// The header of the sessions filed under no project.
    Free,
}

/// A session row being dragged: onto a project group, onto "No project",
/// or out of the window (the window root watches for that, as it does for
/// the dock's tabs).
pub struct DragSession {
    pub tab: TabId,
    pub label: SharedString,
}

struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().popover_foreground)
            .child(self.label.clone())
    }
}

struct Editing {
    target: Row,
    input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

pub struct ProjectsPanel {
    workspace: Entity<Workspace>,
    window: WindowId,
    focus: FocusHandle,
    cursor: Option<Row>,
    /// Per window: a group folded here stays open in the other window.
    collapsed: HashSet<PathBuf>,
    free_collapsed: bool,
    editing: Option<Editing>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectsPanel {
    pub fn new(window: WindowId, workspace: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        // The list, not the weather: only `ListChanged` redraws it.
        let subscriptions = vec![cx.subscribe(&workspace, |_, _, _: &ListChanged, cx| cx.notify())];
        let this = cx.weak_entity();
        workspace.update(cx, |ws, _| {
            if let Some(record) = ws.windows.get_mut(&window) {
                record.projects_panel = Some(this);
            }
        });
        Self {
            workspace,
            window,
            focus: cx.focus_handle(),
            cursor: None,
            collapsed: HashSet::new(),
            free_collapsed: false,
            editing: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// Focus the list; the cursor lands on this window's active session,
    /// else on the first session (a closed tab, most likely what the person
    /// came for), else on the first row.
    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cursor.is_none() {
            let active = self.workspace.read(cx).windows.get(&self.window).and_then(|r| r.active_tab);
            let rows = self.rows(cx);
            self.cursor = active
                .map(Row::Session)
                .or_else(|| rows.iter().find(|r| matches!(r, Row::Session(_))).cloned())
                .or_else(|| rows.into_iter().next());
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// "Show" in the new-project dialog: the cursor on that project.
    pub fn reveal_project(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.collapsed.remove(&root);
        self.cursor = Some(Row::Project(root));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    // -------------------------------------------------------------- the rows

    /// Projects by name, each with its sessions unless folded here; then
    /// the free sessions — under a header when there are projects, as the
    /// whole list when there are none (П16).
    fn rows(&self, cx: &App) -> Vec<Row> {
        let ws = self.workspace.read(cx);
        let mut rows = Vec::new();
        let projects = sorted_projects(ws);
        for root in &projects {
            rows.push(Row::Project(root.clone()));
            if !self.collapsed.contains(root) {
                rows.extend(ws.tabs.iter().filter(|(_, t)| t.home.as_ref() == Some(root)).map(|(id, _)| Row::Session(*id)));
            }
        }
        if !projects.is_empty() {
            rows.push(Row::Free);
        }
        if projects.is_empty() || !self.free_collapsed {
            rows.extend(ws.tabs.iter().filter(|(_, t)| t.home.is_none()).map(|(id, _)| Row::Session(*id)));
        }
        rows
    }

    fn cursor_index(&self, rows: &[Row]) -> Option<usize> {
        self.cursor.as_ref().and_then(|c| rows.iter().position(|r| r == c))
    }

    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        if rows.is_empty() {
            return;
        }
        let next = match self.cursor_index(&rows) {
            Some(i) => (i as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
            None => 0,
        };
        self.cursor = Some(rows[next].clone());
        cx.notify();
    }

    fn home_of(&self, tab: TabId, cx: &App) -> Option<PathBuf> {
        self.workspace.read(cx).tabs.get(&tab).and_then(|t| t.home.clone())
    }

    fn toggle(&mut self, row: &Row) {
        match row {
            Row::Project(root) => {
                if !self.collapsed.remove(root) {
                    self.collapsed.insert(root.clone());
                }
            }
            Row::Free => self.free_collapsed = !self.free_collapsed,
            Row::Session(_) => {}
        }
    }

    // --------------------------------------------------------------- actions

    fn on_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(1, cx);
    }

    fn on_select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(-1, cx);
    }

    /// Left: a session goes to its group; an open group folds.
    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Session(tab)) => {
                self.cursor = Some(match self.home_of(tab, cx) {
                    Some(root) => Row::Project(root),
                    None if !self.workspace.read(cx).projects.is_empty() => Row::Free,
                    None => Row::Session(tab),
                });
            }
            Some(Row::Project(root)) => {
                self.collapsed.insert(root);
            }
            Some(Row::Free) => self.free_collapsed = true,
            None => self.move_cursor(0, cx),
        }
        cx.notify();
    }

    /// Right: a folded group opens; an open one hands the cursor to its
    /// first session.
    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Project(root)) => {
                if !self.collapsed.remove(&root) {
                    let first = self.workspace.read(cx).tabs.iter().find(|(_, t)| t.home.as_ref() == Some(&root)).map(|(id, _)| *id);
                    if let Some(tab) = first {
                        self.cursor = Some(Row::Session(tab));
                    }
                }
            }
            Some(Row::Free) => {
                if self.free_collapsed {
                    self.free_collapsed = false;
                } else if let Some(tab) = self.workspace.read(cx).tabs.iter().find(|(_, t)| t.home.is_none()).map(|(id, _)| *id) {
                    self.cursor = Some(Row::Session(tab));
                }
            }
            Some(Row::Session(_)) => {}
            None => self.move_cursor(0, cx),
        }
        cx.notify();
    }

    fn on_activate(&mut self, _: &Activate, _: &mut Window, cx: &mut Context<Self>) {
        let here = self.window;
        match self.cursor.clone() {
            Some(Row::Session(tab)) => self.workspace.update(cx, |ws, cx| ws.activate(tab, here, cx)),
            Some(row) => {
                self.toggle(&row);
                cx.notify();
            }
            None => self.move_cursor(0, cx),
        }
    }

    fn on_rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(row @ (Row::Session(_) | Row::Project(_))) => self.start_rename(row, window, cx),
            _ => {}
        }
    }

    fn on_close(&mut self, _: &Close, window: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Session(tab)) => close_session(&self.workspace, tab, window, cx),
            Some(Row::Project(root)) => remove_project(&self.workspace, root, window, cx),
            _ => {}
        }
    }

    /// The source rule (П4) from the list: the row under the cursor says
    /// where the terminal goes and what it is filed under.
    fn on_new_terminal_at_cursor(&mut self, _: &NewTerminalAtCursor, _: &mut Window, cx: &mut Context<Self>) {
        let here = self.window;
        match self.cursor.clone() {
            Some(Row::Project(root)) => self.workspace.update(cx, |ws, cx| {
                ws.new_terminal(here, root.clone(), None, None, Some(root), cx);
            }),
            Some(Row::Session(tab)) => self.workspace.update(cx, |ws, cx| {
                let (cwd, home) = ws.tabs.get(&tab).map(|t| (t.cwd.clone(), t.home.clone())).unwrap_or_else(|| (home_dir(), None));
                ws.new_terminal(here, cwd, None, None, home, cx);
            }),
            Some(Row::Free) => self.workspace.update(cx, |ws, cx| {
                ws.new_terminal(here, home_dir(), None, None, None, cx);
            }),
            None => cx.propagate(),
        }
    }

    /// "Move to…" for the session under the cursor; anything else is the
    /// window's business (the active session).
    fn on_move_session(&mut self, _: &MoveSession, window: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Session(tab)) => open_move_picker(self.workspace.clone(), self.window, tab, window, cx),
            _ => cx.propagate(),
        }
    }

    /// Escape: out of a rename first, out of the list second.
    fn on_leave(&mut self, _: &LeaveList, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let here = self.window;
        self.workspace.update(cx, |ws, cx| {
            if let Some(active) = ws.windows.get(&here).and_then(|r| r.active_tab) {
                ws.focus_tab(active, cx);
            }
        });
    }

    // ---------------------------------------------------------------- rename

    fn start_rename(&mut self, target: Row, window: &mut Window, cx: &mut Context<Self>) {
        let (label, placeholder) = {
            let ws = self.workspace.read(cx);
            match &target {
                Row::Session(tab) => match ws.tabs.get(tab) {
                    Some(t) => (t.label(), t!("session-name-placeholder")),
                    None => return,
                },
                Row::Project(root) => match ws.projects.get(root) {
                    Some(p) => (p.name.clone(), t!("projects-name-placeholder")),
                    None => return,
                },
                Row::Free => return,
            }
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |state, cx| {
            state.set_value(label, window, cx);
            state.select_all(window, cx);
        });
        let subscriptions = vec![cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.commit_rename(window, cx),
            InputEvent::Blur => this.cancel_rename(cx),
            _ => {}
        })];
        self.cursor = Some(target.clone());
        self.editing = Some(Editing { target, input: input.clone(), _subscriptions: subscriptions });
        // The field exists on the next frame; focus it then.
        window.defer(cx, move |window, cx| {
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        let value = editing.input.read(cx).value().to_string();
        // Safe from a listener: the state save is deferred and coalesced in
        // `Workspace::save`, so nothing reads this panel while it is leased.
        self.workspace.update(cx, |ws, cx| match editing.target {
            Row::Session(tab) => ws.rename(tab, &value, cx),
            Row::Project(root) => ws.rename_project(&root, &value, cx),
            Row::Free => {}
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            cx.notify();
        }
    }

    fn editing_input(&self, target: &Row) -> Option<Entity<InputState>> {
        self.editing.as_ref().filter(|e| &e.target == target).map(|e| e.input.clone())
    }

    // ---------------------------------------------------------------- pieces

    fn render_project(&self, root: &PathBuf, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let Some(project) = ws.projects.get(root) else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, hover, active, ring, warning) = (theme.muted_foreground, theme.list_hover, theme.list_active, theme.ring, theme.warning);
        let color = ws.palette(project.color, cx);
        let count = ws.tabs.values().filter(|t| t.home.as_ref() == Some(root)).count();
        let open = !self.collapsed.contains(root);
        let name = SharedString::from(project.name.clone());
        let at_cursor = focused && self.cursor == Some(Row::Project(root.clone()));
        let missing = !root.is_dir();
        let root_string = root.to_string_lossy().into_owned();
        let workspace = self.workspace.clone();
        let panel: WeakEntity<Self> = cx.weak_entity();
        let here = self.window;
        let editing = self.editing_input(&Row::Project(root.clone()));
        let root = root.clone();

        let name_line: AnyElement = match editing {
            Some(input) => div().flex_1().min_w_0().child(Input::new(&input).xsmall().appearance(false)).into_any_element(),
            None => div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(missing, |d| d.text_color(muted))
                .child(name.clone())
                .into_any_element(),
        };

        h_flex()
            .id(SharedString::from(format!("project-{root_string}")))
            .group("row")
            .h(px(28.))
            .px(px(6.))
            .gap(px(6.))
            .items_center()
            .rounded(theme.radius)
            .text_sm()
            .hover(|s| s.bg(hover))
            .when(at_cursor, |s| s.border_1().border_color(ring))
            .when(missing, |s| s.tooltip(|window, cx| Tooltip::new(t!("project-missing")).build(window, cx)))
            .drag_over::<DragSession>(move |style, _, _, _| style.bg(active))
            .on_drop({
                let (workspace, root) = (workspace.clone(), root.clone());
                move |drag: &DragSession, _, cx| {
                    let (tab, root) = (drag.tab, root.clone());
                    workspace.update(cx, |ws, cx| ws.move_home(tab, Some(root), cx));
                }
            })
            .on_click(cx.listener({
                let root = root.clone();
                move |this, _, _, cx| {
                    this.toggle(&Row::Project(root.clone()));
                    this.cursor = Some(Row::Project(root.clone()));
                    cx.notify();
                }
            }))
            .child(Icon::new(IconName::ChevronRight).size_3().text_color(muted).when(open, |i| i.rotate(gpui::percentage(0.25))))
            .child(Icon::new(IconName::Folder).size_4().text_color(if missing { warning } else { color }))
            .child(name_line)
            .child(div().text_xs().text_color(muted).child(SharedString::from(count.to_string())))
            .when(!missing, |el| {
                el.child(
                    Button::new("new-in-project")
                        .icon(IconName::Plus)
                        .ghost()
                        .xsmall()
                        .tooltip(t!("projects-new-terminal"))
                        .invisible()
                        .group_hover("row", |s| s.visible())
                        .on_click({
                            let (workspace, root) = (workspace.clone(), root.clone());
                            move |_, _, cx| {
                                cx.stop_propagation();
                                let root = root.clone();
                                workspace.update(cx, |ws, cx| {
                                    ws.new_terminal(here, root.clone(), None, None, Some(root), cx);
                                });
                            }
                        }),
                )
            })
            .context_menu({
                let root = root.clone();
                move |menu, _, _| {
                    let new_terminal = {
                        let (workspace, root) = (workspace.clone(), root.clone());
                        PopupMenuItem::new(t!("projects-new-terminal")).on_click(move |_, _, cx| {
                            let root = root.clone();
                            workspace.update(cx, |ws, cx| {
                                ws.new_terminal(here, root.clone(), None, None, Some(root), cx);
                            });
                        })
                    };
                    let rename = {
                        let (panel, root) = (panel.clone(), root.clone());
                        PopupMenuItem::new(t!("projects-rename")).on_click(move |_, window, cx| {
                            let root = root.clone();
                            let _ = panel.update(cx, |panel, cx| panel.start_rename(Row::Project(root), window, cx));
                        })
                    };
                    let open_folder = {
                        let root = root.clone();
                        PopupMenuItem::new(t!("projects-open-folder")).on_click(move |_, _, _| crate::workspace::open_folder(&root))
                    };
                    let close_all = {
                        let (workspace, root, name) = (workspace.clone(), root.clone(), name.clone());
                        PopupMenuItem::new(t!("projects-close-all")).on_click(move |_, window, cx| {
                            let any_agent = workspace.read(cx).tabs.values().any(|t| t.home.as_ref() == Some(&root) && t.agent_alive());
                            if any_agent {
                                confirm(window, cx, t!("confirm-close-title"), t!("confirm-close-project", project = name.as_ref()), {
                                    let (workspace, root) = (workspace.clone(), root.clone());
                                    move |cx| workspace.update(cx, |ws, cx| ws.close_project_sessions(&root, cx))
                                });
                            } else {
                                workspace.update(cx, |ws, cx| ws.close_project_sessions(&root, cx));
                            }
                        })
                    };
                    let remove = {
                        let (workspace, root) = (workspace.clone(), root.clone());
                        PopupMenuItem::new(t!("projects-remove")).on_click(move |_, window, cx| remove_project(&workspace, root.clone(), window, cx))
                    };
                    menu.item(new_terminal).item(rename).item(open_folder).separator().item(close_all).item(remove)
                }
            })
            .into_any_element()
    }

    /// The header of the free sessions: a group like the others, without a
    /// path, and the target that files a session under nothing.
    fn render_free_header(&self, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let theme = cx.theme();
        let (muted, hover, active, ring) = (theme.muted_foreground, theme.list_hover, theme.list_active, theme.ring);
        let count = ws.tabs.values().filter(|t| t.home.is_none()).count();
        let open = !self.free_collapsed;
        let at_cursor = focused && self.cursor == Some(Row::Free);
        let workspace = self.workspace.clone();
        let here = self.window;

        h_flex()
            .id("free-header")
            .group("row")
            .h(px(28.))
            .px(px(6.))
            .gap(px(6.))
            .items_center()
            .rounded(theme.radius)
            .text_sm()
            .text_color(muted)
            .hover(|s| s.bg(hover))
            .when(at_cursor, |s| s.border_1().border_color(ring))
            .drag_over::<DragSession>(move |style, _, _, _| style.bg(active))
            .on_drop({
                let workspace = workspace.clone();
                move |drag: &DragSession, _, cx| {
                    let tab = drag.tab;
                    workspace.update(cx, |ws, cx| ws.move_home(tab, None, cx));
                }
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.free_collapsed = !this.free_collapsed;
                this.cursor = Some(Row::Free);
                cx.notify();
            }))
            .child(Icon::new(IconName::ChevronRight).size_3().when(open, |i| i.rotate(gpui::percentage(0.25))))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(SharedString::from(t!("group-no-project"))))
            .child(div().text_xs().child(SharedString::from(count.to_string())))
            .child(
                Button::new("new-free")
                    .icon(IconName::Plus)
                    .ghost()
                    .xsmall()
                    .tooltip(t!("projects-new-terminal"))
                    .invisible()
                    .group_hover("row", |s| s.visible())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        workspace.update(cx, |ws, cx| {
                            ws.new_terminal(here, home_dir(), None, None, None, cx);
                        });
                    }),
            )
            .into_any_element()
    }

    fn render_session(&self, tab: TabId, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let Some(record) = ws.tabs.get(&tab) else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, hover, accent, accent_fg, ring, warning, success) = (
            theme.muted_foreground,
            theme.list_hover,
            theme.sidebar_accent,
            theme.sidebar_accent_foreground,
            theme.ring,
            theme.warning,
            theme.success,
        );
        let here = self.window;
        // Shown here, shown in another window, or a closed tab shown nowhere.
        let foreign = record.window.is_some_and(|w| w != here);
        let closed = record.window.is_none();
        let active = record.window == Some(here) && ws.windows.get(&here).is_some_and(|w| w.active_tab == Some(tab));
        let at_cursor = focused && self.cursor == Some(Row::Session(tab));
        let project = record.home.as_ref().and_then(|h| ws.projects.get(h));
        let color = project.map(|p| ws.palette(p.color, cx)).unwrap_or(muted);
        let label = SharedString::from(record.label());
        let editing = self.editing_input(&Row::Session(tab));
        let workspace = self.workspace.clone();
        let other_windows = ws.other_windows(here);
        let tab_window = record.window;
        let home = record.home.clone();
        let away_target = record.away.then(|| record.live_project.clone()).flatten();
        let away_name = away_target.as_ref().and_then(|r| ws.projects.get(r)).map(|p| p.name.clone());
        let mut projects: Vec<(PathBuf, String)> = sorted_projects(ws).into_iter().map(|r| (r.clone(), ws.projects[&r].name.clone())).collect();
        projects.retain(|(r, _)| Some(r) != home.as_ref());

        // The dot: what the hooks say, else whether an agent is there at all.
        // A finished turn stays green until the person looks (`seen`).
        let (dot, hollow) = match (&record.agent_state, record.agent.is_some(), record.seen) {
            (Some(AgentState::Waiting(_)), _, _) => (warning, false),
            (Some(AgentState::Done), _, false) => (success, false),
            (Some(AgentState::Working), _, _) => (color, false),
            (Some(AgentState::Done), true, true) | (None, true, _) => (color, false),
            (Some(AgentState::Done), false, true) | (None, false, _) => (muted, true),
        };

        let (second, mark) = match (&away_name, &record.branch) {
            (Some(name), Some(branch)) => (t!("session-elsewhere-branch", project = name.as_str(), branch = branch.as_str()), true),
            (Some(name), None) => (t!("session-elsewhere", project = name.as_str()), true),
            (None, _) => (second_line(record), false),
        };

        let tooltip = {
            let title = match ws.config.projects.live_title {
                LiveTitle::Tooltip if !record.title.is_empty() => Some(record.title.clone()),
                _ => None,
            };
            let cwd = record.cwd.to_string_lossy().into_owned();
            SharedString::from(match title {
                Some(title) => format!("{title}\n{cwd}"),
                None => cwd,
            })
        };

        let name_line: AnyElement = match editing {
            Some(input) => Input::new(&input).xsmall().appearance(false).into_any_element(),
            None => div().text_sm().overflow_hidden().whitespace_nowrap().child(label.clone()).into_any_element(),
        };

        // Right of the row: where the session is when not here (a closed
        // tab's click opens it here, so it gets no arrow), and the cross
        // that ends the session (D23) — a plain cross, by the owner's choice.
        let mut right = h_flex().gap(px(2.)).items_center().flex_none();
        if closed {
            right = right.child(Icon::new(IconName::EyeOff).size_3().text_color(muted));
        }
        if let Some(other) = record.window.filter(|w| *w != here) {
            right = right.child(div().text_xs().text_color(muted).whitespace_nowrap().child(SharedString::from(t!("session-in-window", n = other.0))));
        }
        if foreign {
            right = right.child(
                Button::new("bring")
                    .icon(IconName::ArrowLeft)
                    .ghost()
                    .xsmall()
                    .tooltip(t!("session-bring-here"))
                    .invisible()
                    .group_hover("row", |s| s.visible())
                    .on_click({
                        let workspace = workspace.clone();
                        move |_, _, cx| {
                            cx.stop_propagation();
                            workspace.update(cx, |ws, cx| ws.bring(tab, here, cx));
                        }
                    }),
            );
        }
        right = right.child(
            Button::new("close")
                .icon(IconName::Close)
                .ghost()
                .xsmall()
                .tooltip(t!("session-close"))
                .invisible()
                .group_hover("row", |s| s.visible())
                .on_click({
                    let workspace = workspace.clone();
                    move |_, window, cx| {
                        cx.stop_propagation();
                        close_session(&workspace, tab, window, cx);
                    }
                }),
        );

        // The mark's click files the session where its folder is (П15).
        let mark_button = mark.then(|| {
            let (workspace, name) = (workspace.clone(), away_name.clone().unwrap_or_default());
            Button::new("elsewhere")
                .icon(IconName::ExternalLink)
                .ghost()
                .xsmall()
                .tooltip(t!("session-move-to", project = name.as_str()))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    workspace.update(cx, |ws, cx| ws.move_home_to_cwd(tab, cx));
                })
        });

        h_flex()
            .id(SharedString::from(format!("session-{}", tab.0)))
            .group("row")
            .h(px(40.))
            .px(px(6.))
            .gap(px(8.))
            .items_center()
            .rounded(theme.radius)
            .hover(|s| s.bg(hover))
            .when(active, |s| s.bg(accent).text_color(accent_fg))
            .when(foreign || closed, |s| s.opacity(0.6))
            .when(at_cursor, |s| s.border_1().border_color(ring))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_drag(DragSession { tab, label: label.clone() }, |drag, _: Point<Pixels>, _, cx| {
                let label = drag.label.clone();
                cx.new(|_| DragPreview { label })
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.cursor = Some(Row::Session(tab));
                if event.click_count() == 2 {
                    this.start_rename(Row::Session(tab), window, cx);
                } else {
                    this.workspace.update(cx, |ws, cx| ws.activate(tab, here, cx));
                }
            }))
            .child(
                div()
                    .w(px(7.))
                    .h(px(7.))
                    .rounded_full()
                    .flex_none()
                    .when(hollow, |d| d.border_1().border_color(dot))
                    .when(!hollow, |d| d.bg(dot)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(name_line)
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .text_xs()
                            .text_color(muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .when_some(mark_button, |el, button| el.child(button))
                            .child(SharedString::from(second)),
                    ),
            )
            .child(right)
            .context_menu(move |menu, window, cx| {
                let mut menu = menu;
                menu = menu.item(PopupMenuItem::new(t!("session-rename")).action(Box::new(RenameSession { tab: tab.0 })));
                // "Move to ›": every other project, "No project", a new one.
                menu = menu.submenu(t!("session-move-to-menu"), window, cx, {
                    let (workspace, projects, home) = (workspace.clone(), projects.clone(), home.clone());
                    move |mut sub, _, _| {
                        if home.is_some() {
                            let workspace = workspace.clone();
                            sub = sub.item(PopupMenuItem::new(t!("group-no-project")).on_click(move |_, _, cx| {
                                workspace.update(cx, |ws, cx| ws.move_home(tab, None, cx));
                            }));
                        }
                        for (root, name) in &projects {
                            let (workspace, root) = (workspace.clone(), root.clone());
                            sub = sub.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                                let root = root.clone();
                                workspace.update(cx, |ws, cx| ws.move_home(tab, Some(root), cx));
                            }));
                        }
                        if home.is_some() || !projects.is_empty() {
                            sub = sub.separator();
                        }
                        sub.item(PopupMenuItem::new(t!("session-move-to-new-project")).action(Box::new(NewProjectFromSession { tab: tab.0 })))
                    }
                });
                menu = menu.separator();
                if foreign || closed {
                    let workspace = workspace.clone();
                    menu = menu.item(PopupMenuItem::new(t!("session-bring-here")).on_click(move |_, _, cx| {
                        workspace.update(cx, |ws, cx| ws.bring(tab, here, cx));
                    }));
                }
                for other in other_windows.iter().filter(|w| Some(**w) != tab_window) {
                    let (workspace, target) = (workspace.clone(), *other);
                    menu = menu.item(PopupMenuItem::new(t!("session-move-to-window", n = other.0)).on_click(move |_, _, cx| {
                        workspace.update(cx, |ws, cx| ws.move_tab(tab, target, cx));
                    }));
                }
                let open_in_window = {
                    let workspace = workspace.clone();
                    PopupMenuItem::new(t!("session-open-in-window")).on_click(move |_, _, cx| {
                        workspace.update(cx, |ws, cx| ws.detach(tab, cx));
                    })
                };
                let close = {
                    let workspace = workspace.clone();
                    PopupMenuItem::new(t!("session-close")).on_click(move |_, window, cx| close_session(&workspace, tab, window, cx))
                };
                menu.item(open_in_window).separator().item(close)
            })
            .into_any_element()
    }
}

/// Projects by name, then by path for two of one name (П12).
fn sorted_projects(ws: &Workspace) -> Vec<PathBuf> {
    let mut roots: Vec<(String, PathBuf)> = ws.projects.values().map(|p| (p.name.to_lowercase(), p.root.clone())).collect();
    roots.sort();
    roots.into_iter().map(|(_, root)| root).collect()
}

/// The second line when the folder is not in another registered project:
/// the branch inside the home project, the folder everywhere else (П8, П15).
fn second_line(tab: &Tab) -> String {
    let at_home = tab.home.is_some() && tab.live_project == tab.home;
    match (&tab.branch, at_home) {
        (Some(branch), true) if tab.linked_worktree => format!("⑂ {branch} · {}", tab.worktree.to_string_lossy()),
        (Some(branch), true) => branch.clone(),
        (None, true) => t!("session-no-git"),
        (Some(branch), false) => {
            let folder = short_path(&tab.cwd);
            t!("session-folder-branch", folder = folder.as_str(), branch = branch.as_str())
        }
        (None, false) => short_path(&tab.cwd),
    }
}

/// Close a session; a live agent gets a question first.
fn close_session(workspace: &Entity<Workspace>, tab: TabId, window: &mut Window, cx: &mut App) {
    let (alive, label) = {
        let ws = workspace.read(cx);
        match ws.tabs.get(&tab) {
            Some(t) => (t.agent_alive(), t.label()),
            None => return,
        }
    };
    if alive {
        let workspace = workspace.clone();
        confirm(window, cx, t!("confirm-close-title"), t!("confirm-close-session", name = label.as_str()), move |cx| {
            workspace.update(cx, |ws, cx| ws.close_session(tab, cx));
        });
    } else {
        workspace.update(cx, |ws, cx| ws.close_session(tab, cx));
    }
}

/// Remove a project from the list; its sessions stay open and become free
/// (П6), so the question is only asked when there are any.
fn remove_project(workspace: &Entity<Workspace>, root: PathBuf, window: &mut Window, cx: &mut App) {
    let (sessions, name) = {
        let ws = workspace.read(cx);
        let Some(project) = ws.projects.get(&root) else { return };
        (ws.tabs.values().filter(|t| t.home.as_ref() == Some(&root)).count(), project.name.clone())
    };
    if sessions > 0 {
        let workspace = workspace.clone();
        confirm(window, cx, t!("confirm-remove-title"), t!("confirm-remove-project", project = name.as_str()), move |cx| {
            workspace.update(cx, |ws, cx| ws.remove_project(&root, cx));
        });
    } else {
        workspace.update(cx, |ws, cx| ws.remove_project(&root, cx));
    }
}

/// A question with one consequence.
fn confirm(window: &mut Window, cx: &mut App, title: String, question: String, then: impl Fn(&mut App) + 'static) {
    let then = std::rc::Rc::new(then);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let then = then.clone();
        alert
            .confirm()
            .title(SharedString::from(title.clone()))
            .description(SharedString::from(question.clone()))
            .on_ok(move |_, _, cx| {
                then(cx);
                true
            })
    });
}

impl EventEmitter<PanelEvent> for ProjectsPanel {}

impl Focusable for ProjectsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for ProjectsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn zoomable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for ProjectsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(t!("panel-projects"))
    }

    /// The header's "+" makes a project (П3); a terminal comes from a row.
    fn toolbar_buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<Vec<Button>> {
        let (workspace, window) = (self.workspace.clone(), self.window);
        let _ = cx;
        Some(vec![
            Button::new("new-project")
                .icon(IconName::Plus)
                .ghost()
                .xsmall()
                .tooltip(t!("projects-new-project"))
                .on_click(move |_, win, cx| NewProjectDialog::open(workspace.clone(), window, None, win, cx)),
        ])
    }
}

impl Render for ProjectsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.contains_focused(window, cx);

        // A cursor on a row that is gone points at nothing; drop it.
        if let Some(cursor) = &self.cursor
            && !self.rows(cx).contains(cursor)
        {
            self.cursor = None;
        }
        if let Some(editing) = &self.editing {
            let gone = match &editing.target {
                Row::Session(tab) => !self.workspace.read(cx).tabs.contains_key(tab),
                Row::Project(root) => !self.workspace.read(cx).projects.contains_key(root),
                Row::Free => true,
            };
            if gone {
                self.editing = None;
            }
        }

        let projects = sorted_projects(self.workspace.read(cx));
        let mut list = v_flex().gap(px(1.));
        for root in &projects {
            list = list.child(self.render_project(root, focused, cx));
            if self.collapsed.contains(root) {
                continue;
            }
            let tabs: Vec<TabId> = self.workspace.read(cx).tabs.iter().filter(|(_, t)| t.home.as_ref() == Some(root)).map(|(id, _)| *id).collect();
            let mut sessions = v_flex().gap(px(1.)).ml(px(14.));
            for tab in tabs {
                sessions = sessions.child(self.render_session(tab, focused, cx));
            }
            list = list.child(sessions);
        }
        let free: Vec<TabId> = self.workspace.read(cx).tabs.iter().filter(|(_, t)| t.home.is_none()).map(|(id, _)| *id).collect();
        if projects.is_empty() {
            for tab in free {
                list = list.child(self.render_session(tab, focused, cx));
            }
        } else {
            list = list.child(self.render_free_header(focused, cx));
            if !self.free_collapsed {
                let mut sessions = v_flex().gap(px(1.)).ml(px(14.));
                for tab in free {
                    sessions = sessions.child(self.render_session(tab, focused, cx));
                }
                list = list.child(sessions);
            }
        }

        v_flex()
            .id("projects")
            .size_full()
            .key_context("ProjectsList")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_select_next))
            .on_action(cx.listener(Self::on_select_previous))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_activate))
            .on_action(cx.listener(Self::on_rename))
            .on_action(cx.listener(Self::on_close))
            .on_action(cx.listener(Self::on_new_terminal_at_cursor))
            .on_action(cx.listener(Self::on_move_session))
            .on_action(cx.listener(Self::on_leave))
            .on_action(cx.listener(|this, action: &RenameSession, window, cx| this.start_rename(Row::Session(TabId(action.tab)), window, cx)))
            .child(div().id("projects-scroll").flex_1().min_h_0().overflow_y_scroll().px(px(4.)).py(px(4.)).child(list))
    }
}
