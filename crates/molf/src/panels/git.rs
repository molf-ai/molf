//! Source control as a dock panel, with the widget library's text area for
//! the commit message — the first thing in the assembly that needed a real
//! input field.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
};
use molf_model::WindowId;

use crate::{t, workspace::Workspace};

pub const NAME: &str = "Git";

pub struct GitPanel {
    workspace: Entity<Workspace>,
    window: WindowId,
    message: Entity<TextareaState>,
    focus: FocusHandle,
    _observe: Subscription,
}

impl GitPanel {
    pub fn new(window: WindowId, workspace: Entity<Workspace>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| TextareaState::new(w, cx).placeholder(t!("git-message")).auto_grow(1, 5));
        let _observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self { workspace, window, message, focus: cx.focus_handle(), _observe }
    }
}

impl EventEmitter<PanelEvent> for GitPanel {}

impl Focusable for GitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for GitPanel {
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

impl Panel for GitPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(t!("panel-git"))
    }
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().primary;
        let (danger, success, info) = (cx.theme().danger, cx.theme().success, cx.theme().info);
        let mono = cx.theme().mono_font_family.clone();
        let ws = self.workspace.read(cx);
        let active = ws.windows.get(&self.window).and_then(|r| r.active_tab).and_then(|id| ws.tabs.get(&id));
        let empty = |text: String| v_flex().size_full().p(px(12.)).text_color(muted).child(SharedString::from(text)).into_any_element();

        let Some(tab) = active else { return empty(t!("git-none")) };
        if tab.branch.is_none() {
            return empty(t!("git-none"));
        }
        let root = tab.worktree.clone();
        let Some(status) = ws.git.get(&root) else { return empty(t!("git-loading")) };
        let staged: Vec<_> = status.staged().cloned().collect();
        let unstaged: Vec<_> = status.unstaged().cloned().collect();
        let message_text = self.message.read(cx).value();
        let can_commit = !staged.is_empty() && !message_text.trim().is_empty();

        let header = h_flex()
            .gap(px(8.))
            .items_center()
            .px(px(4.))
            .child(div().text_color(accent).font_family(mono.clone()).child(SharedString::from(format!("⑂ {}", status.branch))))
            .child(div().flex_1())
            .child(div().text_xs().text_color(muted).whitespace_nowrap().overflow_hidden().child(SharedString::from(root.to_string_lossy().into_owned())));

        let commit = {
            let (workspace, message, root) = (self.workspace.clone(), self.message.clone(), root.clone());
            Button::new("commit")
                .primary()
                .small()
                .label(t!("git-commit"))
                .disabled(!can_commit)
                .on_click(move |_, window, cx| {
                    let text = message.read(cx).value().to_string();
                    workspace.update(cx, |ws, _| ws.commit(root.clone(), text));
                    message.update(cx, |state, cx| state.set_value("", window, cx));
                })
        };

        let mut body = v_flex().size_full().gap(px(8.)).p(px(8.)).child(header).child(Textarea::new(&self.message)).child(commit);

        if staged.is_empty() && unstaged.is_empty() {
            return body.child(div().p(px(4.)).text_color(muted).child(SharedString::from(t!("git-clean")))).into_any_element();
        }

        let mut lists = v_flex().flex_1().min_h_0().gap(px(2.)).font_family(mono);
        for (title, entries, is_staged) in [
            (t!("git-staged", count = staged.len()), staged, true),
            (t!("git-changes", count = unstaged.len()), unstaged, false),
        ] {
            if entries.is_empty() {
                continue;
            }
            lists = lists.child(div().px(px(4.)).pt(px(8.)).pb(px(4.)).text_xs().text_color(muted).child(SharedString::from(title)));
            for (i, entry) in entries.into_iter().enumerate() {
                let (workspace, root, path) = (self.workspace.clone(), root.clone(), entry.path.clone());
                let code = if is_staged { entry.index } else { entry.worktree };
                let code_color = match code {
                    'A' | '?' => info,
                    'D' => danger,
                    _ => success,
                };
                lists = lists.child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(4.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(cx.theme().list_hover))
                        .child(div().w(px(12.)).text_color(code_color).child(SharedString::from(code.to_string())))
                        .child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_sm().child(SharedString::from(entry.path.clone())))
                        .child(
                            Button::new(("toggle", i + if is_staged { 0 } else { 10_000 }))
                                .icon(if is_staged { IconName::Minus } else { IconName::Plus })
                                .ghost()
                                .xsmall()
                                .tooltip(if is_staged { t!("git-unstage") } else { t!("git-stage") })
                                .on_click(move |_, _, cx| {
                                    let (root, path) = (root.clone(), path.clone());
                                    workspace.update(cx, |ws, _| ws.stage(root, path, is_staged));
                                }),
                        ),
                );
            }
        }
        body.child(div().id("git-lists").flex_1().min_h_0().overflow_y_scroll().child(lists)).into_any_element()
    }
}
