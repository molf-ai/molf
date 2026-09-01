//! The two panels of the first version: projects and source control.
//!
//! Both are plain functions over the workspace — no state of their own, no
//! entity. That is deliberate: a plugin's panel would be a snapshot rendered
//! by the host, and these two should not enjoy a mechanism it will not have.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use gpui::{AnyElement, Context, MouseButton, SharedString, div, prelude::*, px};
use molf_model::{TabId, WindowId};

use crate::{agent::AgentState, t, theme::Theme, window_view::WindowView, workspace::{Tab, Workspace}};

fn row_second_line(tab: &Tab) -> String {
    match &tab.branch {
        Some(branch) if tab.linked_worktree => format!("⑂ {branch} · {}", tab.worktree.to_string_lossy()),
        Some(branch) => branch.clone(),
        None => format!("{} · {}", tab.cwd.to_string_lossy(), t!("session-no-git")),
    }
}

pub fn projects(window: WindowId, ws: &Workspace, theme: &Arc<Theme>, cx: &Context<WindowView>) -> AnyElement {
    let t = theme.clone();
    let mut by_project: BTreeMap<&PathBuf, Vec<(TabId, &Tab)>> = BTreeMap::new();
    for (id, tab) in &ws.tabs {
        by_project.entry(&tab.project).or_default().push((*id, tab));
    }

    let mut list = div().flex().flex_col().gap(px(2.)).p(px(6.)).text_size(px(12.5));
    if ws.projects.is_empty() {
        return list.child(div().p(px(8.)).text_color(t.muted).child(SharedString::from(t!("projects-none")))).into_any_element();
    }

    for pinned in [true, false] {
        let group: Vec<_> = ws.projects.values().filter(|p| p.pinned == pinned).collect();
        if group.is_empty() {
            continue;
        }
        list = list.child(
            div()
                .px(px(10.))
                .pt(px(8.))
                .pb(px(4.))
                .text_size(px(10.5))
                .font_family(t.mono_font.clone())
                .text_color(t.muted)
                .child(SharedString::from(if pinned { t!("projects-pinned") } else { t!("projects-transient") })),
        );
        for project in group {
            let root = project.root.clone();
            let sessions = by_project.get(&project.root).cloned().unwrap_or_default();
            let count = sessions.len();
            list = list.child(
                div()
                    .id(SharedString::from(format!("project-{}", project.root.display())))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .child(div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(t.project(project.color)).flex_none())
                    .child(SharedString::from(project.name.clone()))
                    .child(div().flex_1())
                    .child(
                        div()
                            .font_family(t.mono_font.clone())
                            .text_size(px(10.5))
                            .text_color(t.muted)
                            .child(SharedString::from(count.to_string())),
                    )
                    .child(
                        div()
                            .text_color(if project.pinned { t.foreground } else { t.muted })
                            .text_size(px(11.))
                            .child(if project.pinned { "◉" } else { "◌" }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            let root = root.clone();
                            this.workspace.update(cx, |ws, cx| ws.toggle_pin(&root, cx));
                        }),
                    ),
            );
            for (id, tab) in sessions {
                let elsewhere = ws.window_of(id).filter(|w| *w != window);
                let color = t.project(project.color);
                let second = row_second_line(tab);
                let mut row = div()
                    .id(("session", id.0 as usize))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .pl(px(28.))
                    .pr(px(10.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.workspace.update(cx, |ws, cx| ws.activate(id, cx));
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child({
                                // Presence fills the dot with the project colour;
                                // the hooks recolour it: amber waits, green is done.
                                let dot = div().w(px(6.)).h(px(6.)).rounded(px(3.)).flex_none();
                                match (&tab.agent_state, tab.agent.is_some()) {
                                    (Some(AgentState::Waiting(_)), _) => dot.bg(t.warning),
                                    (Some(AgentState::Done), _) => dot.bg(t.success),
                                    (Some(AgentState::Working), _) | (None, true) => dot.bg(color),
                                    (None, false) => dot.border_1().border_color(t.muted),
                                }
                            })
                            .child(SharedString::from(tab.label()))
                            .child(div().flex_1())
                            .when_some(elsewhere, |el, w| {
                                el.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(t.muted)
                                        .child(SharedString::from(t!("session-in-window", n = w.0))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .pl(px(14.))
                            .font_family(t.mono_font.clone())
                            .text_size(px(10.5))
                            .text_color(t.muted)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(SharedString::from(second)),
                    );
                if elsewhere.is_some() {
                    row = row.border_1().border_dashed().border_color(t.border);
                }
                list = list.child(row);
            }
        }
    }
    list.into_any_element()
}

pub fn git(window: WindowId, ws: &Workspace, theme: &Arc<Theme>, cx: &Context<WindowView>) -> AnyElement {
    let t = theme.clone();
    let active = ws.windows.get(&window).and_then(|r| r.active_tab()).and_then(|id| ws.tabs.get(&id));
    let Some(tab) = active else {
        return div().p(px(10.)).text_color(t.muted).child(SharedString::from(t!("git-none"))).into_any_element();
    };
    if tab.branch.is_none() {
        return div().p(px(10.)).text_color(t.muted).child(SharedString::from(t!("git-none"))).into_any_element();
    }
    let root = tab.worktree.clone();
    let Some(status) = ws.git.get(&root) else {
        return div().p(px(10.)).text_color(t.muted).child(SharedString::from(t!("git-loading"))).into_any_element();
    };

    let staged: Vec<_> = status.staged().cloned().collect();
    let unstaged: Vec<_> = status.unstaged().cloned().collect();
    let mut body = div().flex().flex_col().p(px(8.)).text_size(px(12.)).font_family(t.mono_font.clone());
    body = body.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .px(px(4.))
            .pb(px(8.))
            .child(div().text_color(t.accent).child(SharedString::from(format!("⑂ {}", status.branch))))
            .child(div().flex_1())
            .child(div().text_size(px(10.5)).text_color(t.muted).child(SharedString::from(root.to_string_lossy().into_owned()))),
    );
    if staged.is_empty() && unstaged.is_empty() {
        return body.child(div().p(px(4.)).text_color(t.muted).child(SharedString::from(t!("git-clean")))).into_any_element();
    }

    for (title, entries, is_staged) in [
        (t!("git-staged", count = staged.len()), staged, true),
        (t!("git-changes", count = unstaged.len()), unstaged, false),
    ] {
        if entries.is_empty() {
            continue;
        }
        body = body.child(
            div()
                .px(px(4.))
                .pt(px(6.))
                .pb(px(4.))
                .text_size(px(10.5))
                .text_color(t.muted)
                .child(SharedString::from(title)),
        );
        for (i, entry) in entries.into_iter().enumerate() {
            let path = entry.path.clone();
            let root = root.clone();
            let code = if is_staged { entry.index } else { entry.worktree };
            let code_color = match code {
                'A' | '?' => t.accent,
                'D' => t.danger,
                _ => t.success,
            };
            body = body.child(
                div()
                    .id(("git-entry", i + if is_staged { 0 } else { 10_000 }))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .px(px(4.))
                    .py(px(3.))
                    .rounded(px(4.))
                    .hover(|s| s.bg(t.hover))
                    .child(div().w(px(12.)).text_color(code_color).child(SharedString::from(code.to_string())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(SharedString::from(entry.path.clone())),
                    )
                    .child(
                        div()
                            .id(("git-toggle", i + if is_staged { 0 } else { 10_000 }))
                            .px(px(6.))
                            .text_color(t.muted)
                            .cursor_pointer()
                            .hover(|s| s.text_color(t.foreground))
                            .child(if is_staged { "−" } else { "+" })
                            .child(
                                div()
                                    .size_0()
                                    .overflow_hidden()
                                    .child(SharedString::from(if is_staged { t!("git-unstage") } else { t!("git-stage") })),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let (root, path) = (root.clone(), path.clone());
                                    this.workspace.update(cx, |ws, _| ws.stage(root, path, is_staged));
                                }),
                            ),
                    ),
            );
        }
    }
    body.into_any_element()
}
