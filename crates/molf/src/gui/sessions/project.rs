//! A project in the list (S12): its head — mark, name, how many sessions,
//! a "+" for a terminal in its folder, a menu — and under its sessions the
//! agents' past conversations it offers to resume (S13).

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::{AnyElement, ClickEvent, Context, DragMoveEvent, Hsla, Role, SharedString, div, prelude::*};
use molf_layout::Place;
use molf_proto::Conversation;

use super::{Fold, SessionList, Slot};
use crate::gui::{
    control::control_with_id,
    scale::rems_from_px,
    shell::{self, Dragged, Shell, projects::Shown},
    table::HostId,
};
use crate::t;

/// The mark of a conversation to resume: Lucide's `message-square-text`, from the
/// catalogue behind the library's icons (`assets`).
pub(crate) const RESUME: &str = "icons/message-square-text.svg";

/// Folded or open, as the head of a group shows it.
pub(super) fn chevron(folded: bool, theme: &Theme) -> impl IntoElement {
    Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown })
        .xsmall()
        .text_color(theme.muted_foreground)
}

/// A project's mark: its Lucide icon in its colour; else the first letter
/// of its name on that colour, as Orca draws a repository without an icon.
fn mark(project: &Shown, theme: &Theme) -> AnyElement {
    let color: Hsla = project.color.map_or(theme.muted_foreground, |rgb| gpui_kit::rgb(rgb).into());
    if let Some(path) = project.icon.as_deref().and_then(crate::gui::assets::lucide) {
        return Icon::default().path(path).xsmall().text_color(color).flex_none().into_any_element();
    }
    let initial: String = project.name.chars().next().map(String::from).unwrap_or_default();
    div()
        .size(rems_from_px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(rems_from_px(3.))
        .bg(color)
        .text_color(gpui_kit::white())
        .text_size(rems_from_px(9.))
        .font_weight(gpui_kit::FontWeight::BOLD)
        .child(SharedString::from(initial))
        .into_any_element()
}

impl SessionList {
    /// The head of a project's group (S12). A click folds it here; "+" opens
    /// a terminal in its folder on its host; a row dropped on it joins the
    /// rows that are not pinned, before the group's first.
    pub(super) fn project_head(
        &self,
        project: &Shown,
        count: usize,
        target: Slot,
        folded: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme: &Theme = cx.theme();
        let index = project.index;
        let selector = format!("project-{index}");
        let fold = Fold::Project(project.host, project.root.clone());
        let (host, root, path) = (project.host, project.root.clone(), project.path.clone());
        let here = self.window;
        let connected = shell.connected_to(host);
        let plus_selector = format!("project-new-{index}");
        let plus = Button::new(SharedString::from(plus_selector.clone()))
            .icon(IconName::Plus)
            .ghost()
            .xsmall()
            .accessibility_label(t!("project-new-terminal"))
            .invisible()
            .when(connected, |b| b.group_hover("project-head", |s| s.visible()))
            .on_click(cx.listener({
                let root = root.clone();
                move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    let root = root.clone();
                    shell::later(cx, move |shell, cx| shell.spawn_at(host, root, Place::Window(here), cx));
                    this.keyboard_to_terminal(cx);
                }
            }));
        let tooltip: SharedString = root.display().to_string().into();
        control_with_id(SharedString::from(selector.clone()), Role::ListItem, project.name.clone())
            .debug_selector(move || selector.clone())
            .group("project-head")
            .flex()
            .items_center()
            .gap_2()
            .h(rems_from_px(26.))
            .pl_2()
            .pr_1()
            .mt_1()
            .rounded(theme.radius)
            .text_xs()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(theme.foreground)
            .cursor_pointer()
            .hover(|s| s.bg(theme.list_hover))
            .when(self.drop_index == Some(target), |s| s.bg(theme.drop_target))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(chevron(folded, theme))
            .child(mark(project, theme))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(project.name.clone()))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui_kit::FontWeight::NORMAL)
                    .text_color(theme.muted_foreground)
                    .child(SharedString::from(count.to_string())),
            )
            // Another host's projects say whose they are, as its rows do
            // (D211).
            .children(shell.far_name(host).map(|far| {
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_weight(gpui_kit::FontWeight::NORMAL)
                    .text_color(theme.muted_foreground)
                    .child(SharedString::from(far))
            }))
            .child(div().flex_1())
            .child(div().flex_none().debug_selector(move || plus_selector.clone()).child(plus))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_fold(fold.clone(), cx)))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| this.track_drop(event, target, cx)),
            )
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, target, cx)))
            .context_menu(move |menu, _, _| project_menu(menu, host, index, root.clone(), path.clone(), here))
            .into_any_element()
    }

    /// The conversations `project` offers to resume (S13), at most
    /// `sidebar.conversations` of them, newest first: a line each, its
    /// title; a click resumes it in a new terminal of this window.
    pub(super) fn conversations(&self, project: &Shown, shell: &Shell, cx: &Context<Self>) -> Vec<AnyElement> {
        let limit = usize::from(shell.settings().sidebar.conversations);
        let shown = shell.projects();
        let here = self.window;
        let theme: &Theme = cx.theme();
        shell
            .conversations_of(project, &shown)
            .into_iter()
            .take(limit)
            .map(|conversation| {
                let host: HostId = project.host;
                let selector = format!("conversation-{}", conversation.id);
                let tooltip: SharedString = conversation.cwd.display_from(shell.home_of(host)).into();
                let resumed: Conversation = conversation.clone();
                control_with_id(SharedString::from(selector.clone()), Role::Button, conversation.title.clone())
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(rems_from_px(24.))
                    .pl(rems_from_px(26.))
                    .pr_1()
                    .rounded(theme.radius)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.list_hover).text_color(theme.foreground))
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .child(Icon::default().path(RESUME).xsmall().flex_none())
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(SharedString::from(conversation.title.clone())),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let resumed = resumed.clone();
                        shell::later(cx, move |shell, cx| shell.resume(host, &resumed, Place::Window(here), cx));
                        this.keyboard_to_terminal(cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// A project head's menu: a terminal there, another folder of it, out of
/// the list.
fn project_menu(
    menu: PopupMenu,
    host: HostId,
    index: usize,
    root: std::path::PathBuf,
    path: String,
    here: molf_layout::WindowId,
) -> PopupMenu {
    menu.item(PopupMenuItem::new(t!("project-new-terminal")).on_click(move |_, _, cx| {
        let root = root.clone();
        shell::later(cx, move |shell, cx| shell.spawn_at(host, root, Place::Window(here), cx))
    }))
    .item(
        PopupMenuItem::new(t!("project-add-folder"))
            .on_click(move |_, window, cx| super::add_project::open_folder(index, window, cx)),
    )
    .separator()
    .item(PopupMenuItem::new(t!("project-remove")).on_click(move |_, _, cx| {
        let path = path.clone();
        shell::later(cx, move |shell, cx| shell.remove_project(index, &path, cx))
    }))
}
