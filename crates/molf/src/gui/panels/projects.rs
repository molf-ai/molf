//! The projects list: the projects a person registered, each with the sessions
//! filed under it, and the sessions filed under none.
//!
//! It is a map, not a feed (D20): it redraws on [`MapChanged`] and on nothing
//! else, its rows are keyed by session id, and nothing in it animates. What it
//! shows comes from the daemon as it is — order, names, marks — and what a
//! person does here goes back as a call (P29, P30). The one thing it knows by
//! itself is where a session is *shown*, because showing is the window's
//! business (P34).
//!
//! The rows are drawn here rather than with the widget library's sidebar menu:
//! a row needs a second line, hover affordances, a double click, a drop target
//! and a keyboard cursor, and the menu has none of those.

use std::{collections::HashSet, path::PathBuf};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Point, Render,
    SharedString, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};
use molf_keymap::registry::actions::projects::*;
use molf_proto::{AgentState, SessionId, SessionInfo};

use crate::{
    gui::{
        control::control,
        dialogs,
        state::WindowId,
        workspace::{MapChanged, Source, Workspace, home_dir, short_path},
    },
    t,
};

pub const NAME: &str = "Projects";

/// What the keyboard cursor can rest on.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Row {
    Project(PathBuf),
    Session(SessionId),
    /// The header of the sessions filed under no project.
    Free,
}

/// A session row being dragged: onto a project group, onto "No project", or
/// out of the window (the window root watches for that, as for the dock's tabs).
pub struct DragSession {
    pub session: SessionId,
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
    pub fn new(window: WindowId, workspace: Entity<Workspace>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        // The list, not the weather: only `MapChanged` redraws it.
        let subscriptions = vec![cx.subscribe(&workspace, |_, _, _: &MapChanged, cx| cx.notify())];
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

    /// Focus the list; the cursor lands on this window's active session, else
    /// on the first session (a closed tab, most likely what the person came
    /// for), else on the first row.
    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cursor.is_none() {
            let active = {
                let ws = self.workspace.read(cx);
                ws.windows.get(&self.window).and_then(|r| r.active_tab).and_then(|t| ws.tabs.get(&t)).and_then(|t| t.session())
            };
            let rows = self.rows(cx);
            self.cursor = active
                .map(Row::Session)
                .filter(|row| rows.contains(row))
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

    // ------------------------------------------------------------ the rows

    fn sessions_under(&self, home: Option<&PathBuf>, cx: &App) -> Vec<SessionInfo> {
        // In the order the daemon sends them: creation order (P4).
        self.workspace
            .read(cx)
            .sessions
            .iter()
            .filter(|s| s.home.as_ref().map(|h| &h.0) == home)
            .cloned()
            .collect()
    }

    /// Projects in the daemon's order, each with its sessions unless folded
    /// here; then the free sessions — under a header when there are projects,
    /// as the whole list when there are none (P9).
    fn rows(&self, cx: &App) -> Vec<Row> {
        let projects: Vec<PathBuf> = self.workspace.read(cx).map.projects.iter().map(|p| p.root.0.clone()).collect();
        let mut rows = Vec::new();
        for root in &projects {
            rows.push(Row::Project(root.clone()));
            if !self.collapsed.contains(root) {
                rows.extend(self.sessions_under(Some(root), cx).iter().map(|s| Row::Session(s.id)));
            }
        }
        if !projects.is_empty() {
            rows.push(Row::Free);
        }
        if projects.is_empty() || !self.free_collapsed {
            rows.extend(self.sessions_under(None, cx).iter().map(|s| Row::Session(s.id)));
        }
        rows
    }

    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        if rows.is_empty() {
            return;
        }
        let current = self.cursor.as_ref().and_then(|c| rows.iter().position(|r| r == c));
        let next = match current {
            Some(i) => (i as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
            None => 0,
        };
        self.cursor = Some(rows[next].clone());
        cx.notify();
    }

    fn home_of(&self, session: SessionId, cx: &App) -> Option<PathBuf> {
        self.workspace.read(cx).session(session).and_then(|s| s.home.clone()).map(PathBuf::from)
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

    // ------------------------------------------------------------ actions

    fn on_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(1, cx);
    }

    fn on_select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(-1, cx);
    }

    /// Left: a session goes to its group; an open group folds.
    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Session(session)) => {
                let has_projects = !self.workspace.read(cx).map.projects.is_empty();
                self.cursor = Some(match self.home_of(session, cx) {
                    Some(root) => Row::Project(root),
                    None if has_projects => Row::Free,
                    None => Row::Session(session),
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

    /// Right: a folded group opens; an open one hands the cursor to its first
    /// session.
    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Project(root)) => {
                if !self.collapsed.remove(&root)
                    && let Some(first) = self.sessions_under(Some(&root), cx).first()
                {
                    self.cursor = Some(Row::Session(first.id));
                }
            }
            Some(Row::Free) => {
                if self.free_collapsed {
                    self.free_collapsed = false;
                } else if let Some(first) = self.sessions_under(None, cx).first() {
                    self.cursor = Some(Row::Session(first.id));
                }
            }
            Some(Row::Session(_)) => {}
            None => self.move_cursor(0, cx),
        }
        cx.notify();
    }

    fn on_activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // The input propagates Enter. Handle it once here so submitting a
        // rename cannot also activate the row and steal focus into the terminal.
        if self.editing.is_some() {
            self.commit_rename(window, cx);
            return;
        }
        let here = self.window;
        match self.cursor.clone() {
            Some(Row::Session(session)) => self.workspace.update(cx, |ws, cx| ws.activate_session(session, here, cx)),
            Some(row) => {
                self.toggle(&row);
                cx.notify();
            }
            None => self.move_cursor(0, cx),
        }
    }

    fn on_rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row @ (Row::Session(_) | Row::Project(_))) = self.cursor.clone() {
            self.start_rename(row, window, cx);
        }
    }

    fn on_close(&mut self, _: &Close, window: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Session(session)) => dialogs::close_session(&self.workspace, session, window, cx),
            Some(Row::Project(root)) => dialogs::remove_project(&self.workspace, root, window, cx),
            _ => {}
        }
    }

    /// The source rule (P5, P31) from the list: the row under the cursor says
    /// where the terminal goes and what it is filed under.
    fn on_new_terminal_at_cursor(&mut self, _: &NewTerminalAtCursor, _: &mut Window, cx: &mut Context<Self>) {
        let here = self.window;
        let source = match self.cursor.clone() {
            Some(Row::Project(root)) => Source { cwd: root.clone(), home: Some(root) },
            Some(Row::Session(session)) => match self.workspace.read(cx).session(session) {
                Some(info) => Source { cwd: info.cwd.0.clone(), home: info.home.clone().map(PathBuf::from) },
                None => return,
            },
            Some(Row::Free) => Source { cwd: home_dir(), home: None },
            None => return cx.propagate(),
        };
        self.workspace.update(cx, |ws, cx| ws.new_terminal(here, source, None, cx));
    }

    /// "Move to…" for the session under the cursor; anything else is the
    /// window's business (the active session).
    fn on_move_session(&mut self, _: &MoveSession, window: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.clone() {
            Some(Row::Session(session)) => dialogs::move_picker(self.workspace.clone(), self.window, session, window, cx),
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
        let view = self.workspace.read(cx).windows.get(&self.window).and_then(|r| r.view.clone()).and_then(|v| v.upgrade());
        if let Some(view) = view {
            view.update(cx, |view, cx| view.focus_active_tab(window, cx));
        }
    }

    // ------------------------------------------------------------ rename

    fn start_rename(&mut self, target: Row, window: &mut Window, cx: &mut Context<Self>) {
        let (label, placeholder) = {
            let ws = self.workspace.read(cx);
            match &target {
                Row::Session(session) => match ws.session(*session) {
                    Some(s) => (s.name.clone(), t!("session-name-placeholder")),
                    None => return,
                },
                Row::Project(root) => match ws.project(root) {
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
        let subscriptions = vec![cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| match event {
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
        self.workspace.update(cx, |ws, cx| match editing.target {
            Row::Session(session) => ws.rename_session(session, &value, cx),
            Row::Project(root) => ws.rename_project(root, &value, cx),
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

    // ------------------------------------------------------------ pieces

    fn render_project(&self, root: &PathBuf, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let Some(project) = ws.project(root) else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, hover, active, ring, warning) = (theme.muted_foreground, theme.list_hover, theme.list_active, theme.ring, theme.warning);
        let color = ws.project_color(project.color, cx);
        let count = ws.sessions.iter().filter(|s| s.home.as_ref().is_some_and(|h| h.as_path() == root)).count();
        let open = !self.collapsed.contains(root);
        let name = SharedString::from(project.name.clone());
        let at_cursor = focused && self.cursor == Some(Row::Project(root.clone()));
        let missing = project.missing;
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

        control(gpui::Role::TreeItem, name.clone())
            .id(SharedString::from(format!("project-{}", root.display())))
            .group("row")
            .flex()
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
                    let (session, root) = (drag.session, root.clone());
                    workspace.update(cx, |ws, cx| ws.move_session(session, Some(root), cx));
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
                                let source = Source { cwd: root.clone(), home: Some(root.clone()) };
                                workspace.update(cx, |ws, cx| ws.new_terminal(here, source, None, cx));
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
                            let source = Source { cwd: root.clone(), home: Some(root.clone()) };
                            workspace.update(cx, |ws, cx| ws.new_terminal(here, source, None, cx));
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
                        PopupMenuItem::new(t!("projects-open-folder")).on_click(move |_, _, cx| cx.open_with_system(&root))
                    };
                    let close_all = {
                        let (workspace, root) = (workspace.clone(), root.clone());
                        PopupMenuItem::new(t!("projects-close-all")).on_click(move |_, window, cx| dialogs::close_project_sessions(&workspace, root.clone(), window, cx))
                    };
                    let remove = {
                        let (workspace, root) = (workspace.clone(), root.clone());
                        PopupMenuItem::new(t!("projects-remove")).on_click(move |_, window, cx| dialogs::remove_project(&workspace, root.clone(), window, cx))
                    };
                    menu.item(new_terminal).item(rename).item(open_folder).separator().item(close_all).item(remove)
                }
            })
            .into_any_element()
    }

    /// The header of the free sessions: a group like the others, without a
    /// path, and the target that files a session under nothing.
    fn render_free_header(&self, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, active, ring) = (theme.muted_foreground, theme.list_hover, theme.list_active, theme.ring);
        let count = self.sessions_under(None, cx).len();
        let open = !self.free_collapsed;
        let at_cursor = focused && self.cursor == Some(Row::Free);
        let workspace = self.workspace.clone();

        control(gpui::Role::TreeItem, t!("group-no-project"))
            .id("free-header")
            .group("row")
            .flex()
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
                    let session = drag.session;
                    workspace.update(cx, |ws, cx| ws.move_session(session, None, cx));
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
            .into_any_element()
    }

    fn render_session(&self, session: &SessionInfo, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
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
        let id = session.id;
        // Shown here, shown in another window, or a closed tab shown nowhere:
        // that is the window's knowledge, everything else is the daemon's (P34).
        let shown_in = ws.tab_of(id).and_then(|t| t.window);
        let foreign = shown_in.is_some_and(|w| w != here);
        let closed = shown_in.is_none();
        let active = shown_in == Some(here) && ws.windows.get(&here).and_then(|w| w.active_tab) == ws.tab_of(id).map(|t| t.id);
        let at_cursor = focused && self.cursor == Some(Row::Session(id));
        let project = session.home.as_ref().and_then(|h| ws.project(h.as_path()));
        let color = project.map(|p| ws.project_color(p.color, cx)).unwrap_or(muted);
        let label = SharedString::from(if session.name.is_empty() { t!("tab-untitled") } else { session.name.clone() });
        let editing = self.editing_input(&Row::Session(id));
        let workspace = self.workspace.clone();
        let other_windows = ws.other_windows(here);
        let home = session.home.clone().map(PathBuf::from);
        let projects: Vec<(PathBuf, String)> =
            ws.map.projects.iter().filter(|p| Some(&p.root.0) != home.as_ref()).map(|p| (p.root.0.clone(), p.name.clone())).collect();

        // The dot: what the adapter said, else that an agent is there at all.
        // Colour is never the only signal — waiting is a ring, a finished turn
        // a filled dot, nothing known a hollow one (UX2). It does not pulse.
        let (dot, hollow, thick) = match session.agent.as_ref().map(|a| (a.state, a.seen)) {
            Some((AgentState::Waiting, _)) => (warning, true, true),
            Some((AgentState::Done, false)) => (success, false, false),
            Some((AgentState::Working, _)) => (color, false, false),
            Some((AgentState::Done, true)) | Some((AgentState::Present, _)) => (color, true, false),
            Some((AgentState::Unknown, _)) => (muted, true, false),
            None => (muted, true, false),
        };
        let has_agent = session.agent.is_some();

        // The second line (P7): the mark when the folder stands in another
        // registered project, else the branch inside the home, else the folder.
        let elsewhere = session.elsewhere.clone();
        let second = match (&elsewhere, &session.branch, project.is_some()) {
            (Some(mark), _, _) => match &mark.branch {
                Some(branch) => t!("session-elsewhere-branch", project = mark.project_name.as_str(), branch = branch.as_str()),
                None => t!("session-elsewhere", project = mark.project_name.as_str()),
            },
            (None, Some(branch), true) if home.as_ref().is_some_and(|h| session.cwd.as_path().starts_with(h)) => branch.clone(),
            (None, Some(branch), _) => t!("session-folder-branch", folder = short_path(session.cwd.as_path()), branch = branch.as_str()),
            (None, None, _) => short_path(session.cwd.as_path()),
        };

        let tooltip = {
            let cwd = session.cwd.display();
            SharedString::from(if session.title.is_empty() { cwd } else { format!("{}\n{cwd}", session.title) })
        };

        let name_line: AnyElement = match editing {
            Some(input) => Input::new(&input).xsmall().appearance(false).into_any_element(),
            None => div().text_sm().overflow_hidden().whitespace_nowrap().child(label.clone()).into_any_element(),
        };

        // Right of the row: where the session is when not here, and the cross
        // that ends the session (D23) — a different act from closing a tab.
        let mut right = h_flex().gap(px(2.)).items_center().flex_none();
        if closed {
            right = right.child(div().text_xs().text_color(muted).whitespace_nowrap().child(SharedString::from(t!("session-not-open"))));
        }
        if let Some(other) = shown_in.filter(|w| *w != here) {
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
                            workspace.update(cx, |ws, cx| ws.show_session(id, here, None, cx));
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
                        dialogs::close_session(&workspace, id, window, cx);
                    }
                }),
        );

        // The mark's click files the session where its folder is: an explicit
        // gesture, the only kind that moves a home (P6).
        let mark_button = elsewhere.map(|mark| {
            let workspace = workspace.clone();
            let target = mark.project.0.clone();
            Button::new("elsewhere")
                .icon(IconName::ExternalLink)
                .ghost()
                .xsmall()
                .tooltip(t!("session-move-to", project = mark.project_name.as_str()))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let target = target.clone();
                    workspace.update(cx, |ws, cx| ws.move_session(id, Some(target), cx));
                })
        });

        control(gpui::Role::TreeItem, label.clone())
            .id(SharedString::from(format!("session-{}", id.0)))
            .group("row")
            .flex()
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
            .on_drag(DragSession { session: id, label: label.clone() }, |drag, _: Point<Pixels>, _, cx| {
                let label = drag.label.clone();
                cx.new(|_| DragPreview { label })
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.cursor = Some(Row::Session(id));
                if event.click_count() == 2 {
                    this.start_rename(Row::Session(id), window, cx);
                } else {
                    this.workspace.update(cx, |ws, cx| ws.activate_session(id, here, cx));
                }
            }))
            .child(
                div()
                    .w(px(7.))
                    .h(px(7.))
                    .rounded_full()
                    .flex_none()
                    .when(!has_agent, |d| d.opacity(0.4))
                    .when(hollow && thick, |d| d.border_2().border_color(dot))
                    .when(hollow && !thick, |d| d.border_1().border_color(dot))
                    .when(!hollow, |d| d.bg(dot)),
            )
            .child(
                v_flex().flex_1().min_w_0().gap(px(1.)).child(name_line).child(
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
                let mut menu = menu.item(PopupMenuItem::new(t!("session-rename")).action(Box::new(RenameSession { session: id.0 })));
                // "Move to ›": every other project, "No project", a new one.
                menu = menu.submenu(t!("session-move-to-menu"), window, cx, {
                    let (workspace, projects, home) = (workspace.clone(), projects.clone(), home.clone());
                    move |mut sub, _, _| {
                        if home.is_some() {
                            let workspace = workspace.clone();
                            sub = sub.item(PopupMenuItem::new(t!("group-no-project")).on_click(move |_, _, cx| {
                                workspace.update(cx, |ws, cx| ws.move_session(id, None, cx));
                            }));
                        }
                        for (root, name) in &projects {
                            let (workspace, root) = (workspace.clone(), root.clone());
                            sub = sub.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                                let root = root.clone();
                                workspace.update(cx, |ws, cx| ws.move_session(id, Some(root), cx));
                            }));
                        }
                        if home.is_some() || !projects.is_empty() {
                            sub = sub.separator();
                        }
                        sub.item(PopupMenuItem::new(t!("session-move-to-new-project")).action(Box::new(NewProjectFromSession { session: id.0 })))
                    }
                });
                menu = menu.separator();
                if foreign || closed {
                    let workspace = workspace.clone();
                    menu = menu.item(PopupMenuItem::new(t!("session-bring-here")).on_click(move |_, _, cx| {
                        workspace.update(cx, |ws, cx| ws.show_session(id, here, None, cx));
                    }));
                }
                for other in other_windows.iter().filter(|w| Some(**w) != shown_in) {
                    let (workspace, target) = (workspace.clone(), *other);
                    menu = menu.item(PopupMenuItem::new(t!("session-move-to-window", n = other.0)).on_click(move |_, _, cx| {
                        workspace.update(cx, |ws, cx| ws.show_session(id, target, None, cx));
                    }));
                }
                let open_in_window = {
                    let workspace = workspace.clone();
                    PopupMenuItem::new(t!("session-open-in-window")).on_click(move |_, _, cx| {
                        workspace.update(cx, |ws, cx| {
                            if ws.tab_of(id).and_then(|t| t.window).is_none() {
                                ws.show_session(id, here, None, cx);
                            }
                            if let Some(tab) = ws.tab_of(id).map(|t| t.id) {
                                ws.detach(tab, None, cx);
                            }
                        });
                    })
                };
                let close = {
                    let workspace = workspace.clone();
                    PopupMenuItem::new(t!("session-close")).on_click(move |_, window, cx| dialogs::close_session(&workspace, id, window, cx))
                };
                menu.item(open_in_window).separator().item(close)
            })
            .into_any_element()
    }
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

    /// The header's "+" makes a project (P1); a terminal comes from a row.
    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        let (workspace, window) = (self.workspace.clone(), self.window);
        Some(vec![
            Button::new("new-project")
                .icon(IconName::Plus)
                .ghost()
                .xsmall()
                .tooltip(t!("projects-new-project"))
                .on_click(move |_, win, cx| dialogs::new_project(workspace.clone(), window, None, win, cx)),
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
            let ws = self.workspace.read(cx);
            let gone = match &editing.target {
                Row::Session(session) => ws.session(*session).is_none(),
                Row::Project(root) => ws.project(root).is_none(),
                Row::Free => true,
            };
            if gone {
                self.editing = None;
            }
        }

        let projects: Vec<PathBuf> = self.workspace.read(cx).map.projects.iter().map(|p| p.root.0.clone()).collect();
        let free = self.sessions_under(None, cx);
        let mut list = v_flex().gap(px(1.));
        for root in &projects {
            list = list.child(self.render_project(root, focused, cx));
            if self.collapsed.contains(root) {
                continue;
            }
            let mut sessions = v_flex().gap(px(1.)).ml(px(14.));
            for session in self.sessions_under(Some(root), cx) {
                sessions = sessions.child(self.render_session(&session, focused, cx));
            }
            list = list.child(sessions);
        }
        if projects.is_empty() {
            // No projects: a flat list that hints at nothing (P9).
            for session in &free {
                list = list.child(self.render_session(session, focused, cx));
            }
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(10.))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(SharedString::from(t!("projects-empty"))),
            );
        } else {
            list = list.child(self.render_free_header(focused, cx));
            if !self.free_collapsed {
                let mut sessions = v_flex().gap(px(1.)).ml(px(14.));
                for session in &free {
                    sessions = sessions.child(self.render_session(session, focused, cx));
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
            .on_action(cx.listener(|this, action: &RenameSession, window, cx| {
                this.start_rename(Row::Session(SessionId(action.session)), window, cx)
            }))
            .child(div().id("projects-scroll").flex_1().min_h_0().overflow_y_scroll().px(px(4.)).py(px(4.)).child(list))
    }
}
