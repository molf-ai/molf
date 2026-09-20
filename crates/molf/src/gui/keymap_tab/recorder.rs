//! Capture before action resolution, scoped to this recorder's focus.
use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Keystroke, Render, Subscription, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, button::Button, h_flex, input::{Input, InputState, InputEvent}, v_flex};
use molf_keymap::{actions::keymap::CancelRecording, edit::rebind_changes};
use serde_json::Value;
use super::{Row, apply};
use crate::{t, gui::workspace::Workspace};

struct Recorder {
    workspace: Entity<Workspace>,
    row: Row,
    focus: FocusHandle,
    args: Entity<InputState>,
    context: Entity<InputState>,
    strokes: Vec<Keystroke>,
    revision: String,
    error: Option<String>,
    _interceptor: Subscription,
    _subscriptions: Vec<Subscription>,
}

pub(super) fn open(workspace: Entity<Workspace>, row: Row, window: &mut Window, cx: &mut App) {
    let revision = workspace.read(cx).keymap.revision().to_owned();
    let view = cx.new(|cx| {
        let args = cx.new(|cx| InputState::new(window, cx));
        args.update(cx, |input, cx| input.set_value(row.args.as_ref().map(Value::to_string).unwrap_or_default(), window, cx));
        let context = cx.new(|cx| InputState::new(window, cx).placeholder(t!("keymap-context-global")));
        context.update(cx, |input, cx| input.set_value(row.context.clone().unwrap_or_default(), window, cx));
        let subscriptions = vec![cx.subscribe(&args, |_, _, _: &InputEvent, cx| cx.notify()), cx.subscribe(&context, |_, _, _: &InputEvent, cx| cx.notify())];
        let weak = cx.weak_entity();
        let interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            let _ = weak.update(cx, |this: &mut Recorder, cx| {
                if !this.focus.is_focused(window) { return; }
                cx.stop_propagation();
                this.capture(&event.keystroke, window, cx);
            });
        });
        Recorder { workspace, row, args, context, focus: cx.focus_handle(), strokes: Vec::new(), revision, error: None, _interceptor: interceptor, _subscriptions: subscriptions }
    });
    let focus = view.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let view = view.clone();
        dialog.w(px(680.)).close_button(false).content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

impl Recorder {
    fn capture(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(key.key.as_str(), "shift" | "control" | "alt" | "platform" | "function" | "") { return; }
        self.strokes.push(key.clone());
        if let Some(binding) = window.highest_precedence_binding_for_action_in(&CancelRecording, &self.focus) {
            let keys = binding.keystrokes();
            if self.strokes.len() >= keys.len() && self.strokes[self.strokes.len()-keys.len()..].iter().zip(keys).all(|(pressed, target)| pressed.should_match(target)) {
                window.close_dialog(cx);
                return;
            }
        }
        self.error = None;
        cx.notify();
    }
    fn spelling(&self) -> String { self.strokes.iter().map(Keystroke::unparse).collect::<Vec<_>>().join(" ") }
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.strokes.is_empty() { return; }
        let raw = self.args.read(cx).value();
        let args = if raw.trim().is_empty() { None } else {
            match serde_json::from_str::<Value>(&raw) {
                Ok(args) => Some(args),
                Err(_) => { self.error = Some(t!("keymap-invalid-arguments")); cx.notify(); return; }
            }
        };
        let context = self.context.read(cx).value().trim().to_owned();
        let context = (!context.is_empty()).then_some(context);
        let changes = rebind_changes(self.row.binding.as_ref(), context.as_deref(), &self.spelling(), self.row.command, args.as_ref());
        match apply(&self.workspace, &self.revision, &changes, cx) {
            Ok(()) => { window.close_dialog(cx); }
            Err(error) => { self.error = Some(error); cx.notify(); }
        }
    }
}

impl Render for Recorder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = self.spelling();
        let context = self.context.read(cx).value().trim().to_owned();
        let holders: Vec<String> = self.workspace.read(cx).keymap.loaded()
            .holders(&keys, (!context.is_empty()).then_some(context.as_str()), molf_keymap::Platform::current())
            .into_iter().filter(|b| b.command.as_deref() != Some(self.row.command) || b.args != self.row.args)
            .filter_map(|b| b.command.clone()).collect();
        v_flex().key_context("KeymapWindow").gap_3()
            .on_action(cx.listener(|_, _: &CancelRecording, window, cx| { window.close_dialog(cx); }))
            .child(div().text_lg().child(self.row.label.clone()))
            .child(div().text_xs().child(self.row.command))
            .child(div().text_sm().whitespace_normal().child(t!("keymap-record-help")))
            .child(div().id("capture").track_focus(&self.focus).p_4().border_2().border_color(cx.theme().ring).rounded_md()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
                .child(if keys.is_empty() { t!("keymap-record-prompt") } else { keys }))
            .child(Button::new("clear").small().label(t!("keymap-clear-recording")).on_click(cx.listener(|this, _, window, cx| { this.strokes.clear(); this.focus.focus(window, cx); cx.notify(); })))
            .child(div().text_sm().child(t!("keymap-context")))
            .child(Input::new(&self.context))
            .child(div().text_sm().child(t!("keymap-arguments")))
            .child(Input::new(&self.args))
            .children(holders.into_iter().map(|command| div().text_sm().text_color(cx.theme().warning).child(t!("keymap-conflict-preview", command = command.as_str()))))
            .when_some(self.error.clone(), |view, error| view.child(div().text_sm().text_color(cx.theme().danger).child(error)))
            .child(h_flex().gap_3()
                .child(Button::new("save").label(t!("keymap-save")).disabled(self.strokes.is_empty()).on_click(cx.listener(|this, _, window, cx| this.save(window, cx))))
                .child(Button::new("cancel").label(t!("keymap-cancel")).on_click(|_, window, cx| { window.close_dialog(cx); })))
    }
}
