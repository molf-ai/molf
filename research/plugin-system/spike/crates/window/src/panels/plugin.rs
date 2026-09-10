//! Native rendering is generic; Git and recipe behavior live in the components.
use crate::{t, workspace::Workspace};
use futures::{StreamExt, channel::mpsc::unbounded};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window,
    div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
};
use molf_model::WindowId;
use molf_proto::{Call, CallResult, plugin::*};
use std::{
    collections::BTreeMap,
    sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    time::Duration,
};

pub struct PluginPanel {
    workspace: Entity<Workspace>,
    window: WindowId,
    plugin: &'static str,
    input: Entity<TextareaState>,
    focus: FocusHandle,
    _observe: Vec<Subscription>,
    requests: SyncSender<PluginRequest>,
    snapshot: PluginSnapshot,
    root: String,
    epoch: u64,
    nonce: u64,
    revision: u64,
    last_text: String,
    drafts: BTreeMap<String, String>,
    error: Option<String>,
}
impl PluginPanel {
    pub fn new(
        window: WindowId,
        workspace: Entity<Workspace>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_plugin("git", window, workspace, w, cx)
    }
    pub fn for_plugin(
        plugin: &'static str,
        window: WindowId,
        workspace: Entity<Workspace>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(t!("lab-draft"))
                .auto_grow(1, 4)
        });
        let observe = vec![
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.observe(&input, |_, _, cx| cx.notify()),
        ];
        let root = active_root(&workspace, window, cx);
        let client = workspace.read(cx).client.clone();
        let (requests, receive) = sync_channel(64);
        let (updates, mut inbox) = unbounded();
        // Socket waits stay off the UI thread. One serial worker preserves context/action order.
        std::thread::spawn(move || {
            let mut view = None;
            loop {
                let request = match receive.recv_timeout(Duration::from_millis(200)) {
                    Ok(r) => r,
                    Err(RecvTimeoutError::Timeout) => match view {
                        Some(view) => PluginRequest::Poll { view },
                        None => continue,
                    },
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                let result = client.call(Call::Plugin { request });
                if let CallResult::Plugin { snapshot } = &result {
                    if snapshot.view != 0 {
                        view = Some(snapshot.view);
                    }
                }
                if updates.unbounded_send(result).is_err() {
                    break;
                }
            }
            if let Some(view) = view {
                client.call(Call::Plugin {
                    request: PluginRequest::Close { view },
                });
            }
        });
        let _ = requests.try_send(PluginRequest::Open {
            plugin: plugin.into(),
            root: root.clone(),
        });
        cx.spawn_in(w, async move |this, cx| {
            while let Some(result) = inbox.next().await {
                if this
                    .update_in(cx, |this, w, cx| this.receive(result, w, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            workspace,
            window,
            plugin,
            input,
            focus: cx.focus_handle(),
            _observe: observe,
            requests,
            snapshot: Default::default(),
            root,
            epoch: 1,
            nonce: 0,
            revision: 1,
            last_text: String::new(),
            drafts: BTreeMap::new(),
            error: None,
        }
    }
    fn read_draft(&mut self, cx: &App) {
        let value = self.input.read(cx).value().to_string();
        if value != self.last_text {
            self.last_text = value;
            self.revision += 1;
        }
    }
    fn context(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let root = active_root(&self.workspace, self.window, cx);
        if self.snapshot.view == 0 || root == self.root {
            return;
        }
        self.read_draft(cx);
        let request = PluginRequest::Context {
            view: self.snapshot.view,
            epoch: self.epoch + 1,
            root: root.clone(),
        };
        if self.requests.try_send(request).is_err() {
            self.error = Some(t!("lab-queue-full"));
            return;
        }
        self.drafts
            .insert(self.root.clone(), self.last_text.clone());
        self.last_text = self.drafts.get(&root).cloned().unwrap_or_default();
        self.revision += 1;
        self.input
            .update(cx, |s, cx| s.set_value(self.last_text.clone(), w, cx));
        self.root = root;
        self.epoch += 1;
        self.error = None;
    }
    fn receive(&mut self, result: CallResult, w: &mut Window, cx: &mut Context<Self>) {
        match result {
            CallResult::Plugin { mut snapshot } => {
                if snapshot.epoch != self.epoch || snapshot.root != self.root {
                    return;
                }
                self.read_draft(cx);
                if snapshot
                    .clear
                    .as_ref()
                    .is_some_and(|c| c.epoch == self.epoch && c.revision == self.revision)
                {
                    self.last_text.clear();
                    self.revision += 1;
                    self.input.update(cx, |s, cx| s.set_value("", w, cx));
                }
                if let Some(session) = snapshot.reveal.take() {
                    let here = self.window;
                    self.workspace
                        .update(cx, |ws, cx| ws.reveal_plugin_session(session, here, cx));
                }
                if self.snapshot != snapshot {
                    self.snapshot = snapshot;
                    cx.notify();
                }
            }
            CallResult::Error { message, .. } => {
                self.error = Some(message);
                cx.notify();
            }
            _ => {}
        }
    }
    fn action(&mut self, action: String, w: &mut Window, cx: &mut Context<Self>) {
        self.context(w, cx);
        if self.snapshot.epoch != self.epoch || self.snapshot.view == 0 {
            return;
        }
        self.read_draft(cx);
        self.nonce += 1;
        let request = if action == "reload" {
            PluginRequest::Reload {
                view: self.snapshot.view,
            }
        } else {
            PluginRequest::Action {
                view: self.snapshot.view,
                epoch: self.epoch,
                nonce: self.nonce,
                action,
                value: self.last_text.clone(),
                revision: self.revision,
            }
        };
        if self.requests.try_send(request).is_err() {
            self.error = Some(t!("lab-queue-full"));
        }
        cx.notify();
    }
    fn button(&self, b: PluginButton, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = b.enabled && self.snapshot.epoch == self.epoch;
        Button::new(SharedString::from(b.action.clone()))
            .small()
            .ghost()
            .label(b.label)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _, w, cx| this.action(b.action.clone(), w, cx)))
    }
}
fn active_root(workspace: &Entity<Workspace>, window: WindowId, cx: &App) -> String {
    let ws = workspace.read(cx);
    ws.windows
        .get(&window)
        .and_then(|w| w.active_tab)
        .and_then(|t| ws.tabs.get(&t))
        .map(|t| t.worktree.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
}
impl EventEmitter<PanelEvent> for PluginPanel {}
impl Focusable for PluginPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for PluginPanel {
    fn panel_name(&self) -> &'static str {
        if self.plugin == "git" {
            "Git"
        } else {
            "Runbook"
        }
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn zoomable(&self, _: &App) -> bool {
        true
    }
}
impl Panel for PluginPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(if self.plugin == "git" {
            t!("lab-git")
        } else {
            t!("lab-runbook")
        })
    }
}
impl Render for PluginPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.context(w, cx);
        self.read_draft(cx);
        let muted = cx.theme().muted_foreground;
        let mut body = v_flex()
            .size_full()
            .gap(px(8.))
            .p(px(10.))
            .text_sm()
            .child(
                div()
                    .text_color(cx.theme().primary)
                    .child(SharedString::from(self.snapshot.title.clone())),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(self.root.clone())),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(t!(
                        "lab-scope",
                        window = self.window.0,
                        view = self.snapshot.view,
                        epoch = self.epoch,
                        generation = self.snapshot.generation
                    ))),
            );
        if self.snapshot.input.is_some() {
            body = body.child(Textarea::new(&self.input));
        }
        let mut buttons = h_flex().flex_wrap().gap(px(4.));
        for b in self.snapshot.buttons.clone() {
            buttons = buttons.child(self.button(b, cx));
        }
        body = body.child(buttons).child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(self.snapshot.subtitle.clone())),
        );
        let error = if self.snapshot.error.is_some() { Some(t!("lab-stopped")) } else { self.error.clone() };
        if let Some(error) = error {
            body = body.child(div().max_h(px(64.)).overflow_hidden().text_color(cx.theme().danger).child(SharedString::from(error)));
        }
        let mut rows = v_flex().gap(px(8.));
        for row in self.snapshot.rows.clone() {
            let mut controls = h_flex().flex_wrap().gap(px(4.));
            for b in row.buttons {
                controls = controls.child(self.button(b, cx));
            }
            let detail = row
                .detail
                .lines()
                .rev()
                .take(3)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            let mut card = v_flex()
                .p(px(8.))
                .gap(px(4.))
                .rounded(px(5.))
                .bg(cx.theme().muted)
                .child(SharedString::from(row.text));
            if !detail.is_empty() {
                card = card.child(
                    div()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(muted)
                        .h(px(54.))
                        .overflow_hidden()
                        .child(SharedString::from(detail)),
                );
            }
            rows = rows.child(card.child(controls));
        }
        body.child(
            div()
                .id("plugin-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(rows),
        )
        .child(
            h_flex()
                .gap(px(4.))
                .child(
                    Button::new("crash-fixture")
                        .xsmall()
                        .ghost()
                        .label(t!("lab-crash"))
                        .on_click(cx.listener(|this, _, w, cx| this.action("crash".into(), w, cx))),
                )
                .child(
                    Button::new("reload-fixture")
                        .xsmall()
                        .ghost()
                        .label(t!("lab-reload"))
                        .on_click(
                            cx.listener(|this, _, w, cx| this.action("reload".into(), w, cx)),
                        ),
                ),
        )
    }
}
