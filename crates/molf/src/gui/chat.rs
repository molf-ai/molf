//! A Claude Code session as a chat (D161): the same run as its terminal,
//! shown as messages, with its permission requests as buttons and a field to
//! write in. Everything comes from the daemon (`Update::Chat`) and goes back
//! as calls; the agent stays in its pty, so the terminal is one switch away
//! and nothing here can leave it in a state it would not be in anyway.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, Hsla, Role, ScrollHandle, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    input::{InputEvent, Textarea, TextareaState},
    spinner::Spinner,
    text::TextView,
};
use molf_proto::{AgentState, Call, ChatAsk, ChatCommand, ChatItem, ChatLive, LineMark, SessionId};

use super::{control::control_with_id, shell};
use crate::gui::scale::rems_from_px;
use crate::t;

/// What a long conversation shows at most; the rest is in the terminal's
/// history and in Claude Code's own transcript.
const SHOWN: usize = 400;
/// Lines of a tool's output under its row once opened.
const OUTPUT_LINES: usize = 24;

/// Words `/model` takes. They are Claude Code's aliases, shown as they are:
/// names of things, not labels.
const MODELS: &[&str] = &["opus", "sonnet", "haiku"];
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Model,
    Effort,
}

pub struct ChatView {
    session: SessionId,
    /// The number of `items[0]` in the run's conversation.
    first: u64,
    items: Vec<ChatItem>,
    live: ChatLive,
    /// The message field; made on the first frame, which has the window it
    /// needs.
    input: Option<(Entity<TextareaState>, Subscription)>,
    scroll: ScrollHandle,
    /// Tool rows opened to show their output.
    opened: std::collections::HashSet<String>,
    picker: Option<Picker>,
    focus: FocusHandle,
}

impl ChatView {
    pub fn new(session: SessionId, cx: &mut Context<Self>) -> Self {
        Self {
            session,
            first: 0,
            items: Vec::new(),
            live: ChatLive::default(),
            input: None,
            scroll: ScrollHandle::new(),
            opened: Default::default(),
            picker: None,
            focus: cx.focus_handle(),
        }
    }

    /// One `Update::Chat`: items from number `first` on, the live part whole.
    /// Returns false for a gap — items this view never had — which only a
    /// fresh attach can fill.
    pub fn apply(
        &mut self,
        reset: bool,
        first: u64,
        items: Vec<ChatItem>,
        live: ChatLive,
        cx: &mut Context<Self>,
    ) -> bool {
        let end = self.first + self.items.len() as u64;
        if reset {
            self.first = first;
            self.items = items;
        } else if first >= self.first && first <= end {
            self.items.truncate((first - self.first) as usize);
            self.items.extend(items);
        } else {
            return false;
        }
        let grew = self.items.len() as u64 + self.first != end || live.streaming != self.live.streaming;
        self.live = live;
        if grew || reset {
            self.follow();
        }
        cx.notify();
        true
    }

    /// Down to the newest row, unless the person scrolled up to read.
    fn follow(&self) {
        let (offset, max) = (self.scroll.offset().y, self.scroll.max_offset().y);
        // Offsets grow negative downwards; within a few lines of the end
        // counts as at the end.
        if max - (-offset) < px(80.) || offset == px(0.) {
            self.scroll.scroll_to_bottom();
        }
    }

    fn input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some((input, _)) = &self.input {
            return input.clone();
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(1, 8).submit_on_enter(true).placeholder(t!("chat-placeholder"))
        });
        let subscription = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                let text = input.read(cx).value().trim().to_string();
                if !text.is_empty() {
                    input.update(cx, |state, cx| state.set_value("", window, cx));
                    this.send(text, cx);
                }
            }
        });
        self.input = Some((input.clone(), subscription));
        input
    }

    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let session = self.session;
        shell::later(cx, move |shell, cx| shell.chat_call(Call::ChatSend { session, text }, cx));
        self.scroll.scroll_to_bottom();
    }

    fn answer(&mut self, ask: String, allow: bool, cx: &mut Context<Self>) {
        let session = self.session;
        shell::later(cx, move |shell, cx| shell.chat_call(Call::ChatAnswer { session, ask, allow }, cx));
    }

    fn command(&mut self, command: ChatCommand, cx: &mut Context<Self>) {
        let session = self.session;
        self.picker = None;
        shell::later(cx, move |shell, cx| shell.chat_call(Call::ChatCommand { session, command }, cx));
        cx.notify();
    }

    fn rows(&self, theme: &Theme, font: &SharedString, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // A tool's outcome is drawn on its own row: the output arrives as an
        // item of its own, after it.
        let outcomes: HashMap<&str, (&str, bool)> = self
            .items
            .iter()
            .filter_map(|item| match item {
                ChatItem::Result { id, text, error } => Some((id.as_str(), (text.as_str(), *error))),
                _ => None,
            })
            .collect();
        let skip = self.items.len().saturating_sub(SHOWN);
        self.items
            .iter()
            .enumerate()
            .skip(skip)
            .filter_map(|(i, item)| {
                let number = self.first + i as u64;
                Some(match item {
                    ChatItem::User { text } => div()
                        .debug_selector(move || format!("chat-user-{number}"))
                        .self_end()
                        .max_w(rems_from_px(520.))
                        .px_3()
                        .py_2()
                        .rounded(rems_from_px(8.))
                        .bg(theme.secondary)
                        .text_color(theme.foreground)
                        .child(text.clone())
                        .into_any_element(),
                    ChatItem::Assistant { text } => div()
                        .debug_selector(move || format!("chat-assistant-{number}"))
                        .w_full()
                        .child(TextView::markdown(("chat-text", number as usize), text.clone()).selectable(true))
                        .into_any_element(),
                    ChatItem::Tool { id, name, summary } => {
                        let outcome = outcomes.get(id.as_str()).copied();
                        self.tool(number, id, name, summary, outcome, theme, font, cx)
                    }
                    ChatItem::Result { .. } => return None,
                })
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn tool(
        &self,
        number: u64,
        id: &str,
        name: &str,
        summary: &str,
        outcome: Option<(&str, bool)>,
        theme: &Theme,
        font: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let opened = self.opened.contains(id);
        let state: AnyElement = match outcome {
            None => Spinner::new().xsmall().color(theme.muted_foreground).into_any_element(),
            Some((_, true)) => div().text_color(theme.danger).child(t!("chat-tool-failed")).into_any_element(),
            Some(_) => div().into_any_element(),
        };
        let toggle = id.to_string();
        let row = control_with_id(("chat-tool", number as usize), Role::Button, SharedString::from(name.to_string()))
            .debug_selector(move || format!("chat-tool-{number}"))
            .h(rems_from_px(26.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(rems_from_px(6.))
            .bg(theme.sidebar)
            .text_sm()
            .hover(|s| s.bg(cx.theme().secondary_hover))
            .child(
                gpui_component::Icon::new(if opened { IconName::ChevronDown } else { IconName::ChevronRight })
                    .xsmall()
                    .text_color(theme.muted_foreground),
            )
            .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).child(name.to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_family(font.clone())
                    .text_color(theme.muted_foreground)
                    .child(summary.to_string()),
            )
            .child(div().flex_none().text_xs().child(state))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.opened.remove(&toggle) {
                    this.opened.insert(toggle.clone());
                }
                cx.notify();
            }));
        let output = opened.then(|| {
            let text = outcome.map(|(text, _)| text).unwrap_or_default();
            let shown: String = text.lines().take(OUTPUT_LINES).collect::<Vec<_>>().join("\n");
            div()
                .px_3()
                .py_2()
                .rounded(rems_from_px(6.))
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .font_family(font.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .whitespace_normal()
                .child(shown)
        });
        div().flex().flex_col().gap_1().child(row).children(output).into_any_element()
    }

    fn ask(&self, ask: &ChatAsk, theme: &Theme, font: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let colour = |mark: LineMark| -> (Hsla, Hsla) {
            match mark {
                LineMark::Added => (theme.success, theme.success.opacity(0.12)),
                LineMark::Removed => (theme.danger, theme.danger.opacity(0.12)),
                LineMark::Context => (theme.foreground, gpui::transparent_black()),
            }
        };
        let (allow, deny) = (ask.id.clone(), ask.id.clone());
        div()
            .debug_selector(|| "chat-ask".to_string())
            .flex()
            .flex_col()
            .rounded(rems_from_px(8.))
            .border_1()
            .border_color(theme.warning.opacity(0.5))
            .bg(theme.sidebar)
            .overflow_hidden()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(rems_from_px(8.)).rounded_full().border_2().border_color(theme.warning))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(ask.tool.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_family(font.clone())
                            .text_color(theme.primary)
                            .child(ask.summary.clone()),
                    ),
            )
            .when(!ask.detail.is_empty(), |card| {
                card.child(div().py_1().bg(theme.background).font_family(font.clone()).text_xs().children(
                    ask.detail.iter().map(|line| {
                        let (fg, bg) = colour(line.mark);
                        let sign = match line.mark {
                            LineMark::Added => "+ ",
                            LineMark::Removed => "- ",
                            LineMark::Context => "  ",
                        };
                        div().px_3().text_color(fg).bg(bg).whitespace_nowrap().child(format!("{sign}{}", line.text))
                    }),
                ))
            })
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("chat-allow")
                            .label(t!("chat-allow"))
                            .primary()
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| this.answer(allow.clone(), true, cx))),
                    )
                    .child(
                        Button::new("chat-deny")
                            .label(t!("chat-deny"))
                            .danger()
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| this.answer(deny.clone(), false, cx))),
                    ),
            )
            .into_any_element()
    }

    fn composer(&mut self, working: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let input = self.input(window, cx);
        let theme = cx.theme().clone();
        let model = self.live.model.clone().unwrap_or_default();
        let mode = self.live.mode.as_deref().map(mode_label);
        let pill = |id: &'static str, label: SharedString, picker: Picker, cx: &mut Context<Self>| {
            Button::new(id).label(label).ghost().xsmall().dropdown_caret(true).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.picker = if this.picker == Some(picker) { None } else { Some(picker) };
                    cx.notify();
                },
            ))
        };
        let send = if working {
            Button::new("chat-interrupt")
                .icon(IconName::CircleX)
                .xsmall()
                .tooltip(t!("chat-interrupt"))
                .on_click(cx.listener(|this, _, _, cx| this.command(ChatCommand::Interrupt, cx)))
        } else {
            let input = input.clone();
            Button::new("chat-send").icon(IconName::ArrowUp).primary().xsmall().tooltip(t!("chat-send")).on_click(
                cx.listener(move |this, _, window, cx| {
                    let text = input.read(cx).value().trim().to_string();
                    if !text.is_empty() {
                        input.update(cx, |state, cx| state.set_value("", window, cx));
                        this.send(text, cx);
                    }
                }),
            )
        };
        let picker = self.picker.map(|picker| {
            let (words, make): (&[&str], fn(&str) -> ChatCommand) = match picker {
                Picker::Model => (MODELS, |word| ChatCommand::Model { name: word.to_string() }),
                Picker::Effort => (EFFORTS, |word| ChatCommand::Effort { level: word.to_string() }),
            };
            div()
                .absolute()
                .bottom(rems_from_px(36.))
                .left(rems_from_px(8.))
                .p_1()
                .flex()
                .flex_col()
                .rounded(rems_from_px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_md()
                .children(words.iter().map(|word| {
                    let command = make(word);
                    let label = match picker {
                        Picker::Model => SharedString::from(word.to_string()),
                        Picker::Effort => effort_label(word),
                    };
                    Button::new(SharedString::from(format!("chat-pick-{word}")))
                        .label(label)
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| this.command(command.clone(), cx)))
                }))
        });
        div()
            .debug_selector(|| "chat-composer".to_string())
            .relative()
            .flex_none()
            .mx_4()
            .mb_3()
            .mt_1()
            .rounded(rems_from_px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(div().px_1().pt_1().child(Textarea::new(&input).appearance(false)))
            .child(
                div()
                    .h(rems_from_px(32.))
                    .px_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(pill("chat-model", SharedString::from(model), Picker::Model, cx))
                    .child(pill("chat-effort", t!("chat-effort").into(), Picker::Effort, cx))
                    .children(mode.map(|mode| div().px_2().text_xs().text_color(theme.muted_foreground).child(mode)))
                    .child(div().flex_1())
                    .child(send),
            )
            .children(picker)
            .into_any_element()
    }
}

fn mode_label(mode: &str) -> SharedString {
    match mode {
        "default" => t!("chat-mode-default"),
        "acceptEdits" => t!("chat-mode-accept-edits"),
        "plan" => t!("chat-mode-plan"),
        "auto" => t!("chat-mode-auto"),
        "bypassPermissions" => t!("chat-mode-bypass"),
        "dontAsk" => t!("chat-mode-dont-ask"),
        // A mode newer than this build: Claude Code's own word for it.
        other => other.to_string(),
    }
    .into()
}

fn effort_label(effort: &str) -> SharedString {
    match effort {
        "low" => t!("chat-effort-low"),
        "medium" => t!("chat-effort-medium"),
        "high" => t!("chat-effort-high"),
        "xhigh" => t!("chat-effort-xhigh"),
        "max" => t!("chat-effort-max"),
        other => other.to_string(),
    }
    .into()
}

/// The view's own handle is what the window focuses; the field inside it,
/// which only exists from the first frame, takes the keyboard on from there.
impl Focusable for ChatView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = shell::shell(cx);
        let working = shell
            .read(cx)
            .session(self.session)
            .and_then(|s| s.agent.as_ref())
            .is_some_and(|agent| agent.state == AgentState::Working);
        let font = shell.read(cx).look(cx).font_family;
        let composer = self.composer(working, window, cx);
        if self.focus.is_focused(window)
            && let Some((input, _)) = &self.input
        {
            let field = input.read(cx).focus_handle(cx);
            window.focus(&field, cx);
        }
        let theme = cx.theme().clone();
        let rows = self.rows(&theme, &font, cx);
        let streaming = (!self.live.streaming.is_empty()).then(|| {
            div()
                .debug_selector(|| "chat-streaming".to_string())
                .child(TextView::markdown("chat-streaming", self.live.streaming.clone()))
        });
        let ask = self.live.ask.clone().map(|ask| self.ask(&ask, &theme, &font, cx));
        let status = working.then(|| {
            div()
                .flex_none()
                .px_6()
                .h(rems_from_px(26.))
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(Spinner::new().xsmall().color(theme.primary))
                .child(t!("chat-working"))
        });
        div()
            .id(("chat", self.session.0 as usize))
            .debug_selector(|| "chat".to_string())
            .track_focus(&self.focus)
            .key_context("Chat")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_sm()
            .child(
                div()
                    .id(("chat-scroll", self.session.0 as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div().px_6().py_4().flex().flex_col().gap_3().children(rows).children(streaming).children(ask),
                    ),
            )
            .children(status)
            .child(composer)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.picker.take().is_some() {
                        cx.notify();
                    }
                }),
            )
    }
}
