//! The chat's composer (D363): one rounded box with the text and, inside
//! its bottom edge, what the message goes out with — the model, the effort,
//! the rest of the agent's commands under "…" — and the send button. The
//! terminal's field (`compose`) stays as plain as it was: under a terminal
//! the agent's own input box is one look away.
//!
//! Text goes out as it did (D291): Enter sends it whole, Shift+Enter starts a
//! new line, Esc in an empty box stops the agent. The model and the effort go
//! out the same way, as the commands Claude Code takes for them — `/model
//! sonnet`, `/effort high` — typed for the person (D362). A turn is not
//! changed part-way through: a choice made while the agent works or waits is
//! held, shown as "now → next", and sent when the turn ends.
//!
//! Above the text there is room for what goes with a message — pictures,
//! later (the chat's second part) — and the toolbar keeps a place for their
//! button left of the send button.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonRounded, ButtonVariants as _},
    input::{Escape, InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use gpui_kit::{
    Anchor, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window,
    div, prelude::*,
};
use molf_core::chat::models::{self, AUTO_EFFORT, DEFAULT_MODEL, EFFORTS, MODELS};
use molf_proto::{AgentState, ChatLive, WirePath};

use crate::{
    gui::{look, scale::rems_from_px},
    t,
};

/// What the composer asks of the chat it is in.
pub enum ComposerEvent {
    /// The person sent this text; the box is empty again.
    Send(String),
    /// A command of the toolbar's (`/model sonnet`, `/compact`): sent as
    /// typing would be, without a bubble of its own — the conversation shows
    /// it as a command when the agent has taken it.
    Command(String),
    /// Stop the agent's turn: Esc into it.
    Interrupt,
    /// The terminal, in place of the chat.
    ShowTerminal,
}

/// A choice of the toolbar's on its way to the agent.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Choice {
    /// Picked while a turn ran: sent when it ends.
    pub held: Option<String>,
    /// Sent, and shown until the agent says what it runs at: the value the
    /// agent said changes, or a turn has run since.
    pub sent: Option<Sent>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Sent {
    pub value: String,
    /// What the agent said before it was sent.
    pub base: Option<String>,
    /// A turn has begun since: its end is the agent's answer.
    pub turn: bool,
}

impl Choice {
    /// The value to show, if this choice has one of its own.
    fn shown(&self) -> Option<&str> {
        self.held.as_deref().or(self.sent.as_ref().map(|sent| sent.value.as_str()))
    }

    /// The agent said `now`: a sent choice it has answered is let go.
    fn heard(&mut self, now: Option<&str>) {
        if self.sent.as_ref().is_some_and(|sent| sent.base.as_deref() != now) {
            self.sent = None;
        }
    }

    /// The agent's state moved: a turn begun, or ended.
    fn turned(&mut self, busy: bool) {
        match &mut self.sent {
            Some(sent) if busy => sent.turn = true,
            Some(sent) if sent.turn => self.sent = None,
            _ => {}
        }
    }
}

/// Where the agent stands, for the toolbar.
fn busy(state: Option<AgentState>) -> bool {
    matches!(state, Some(AgentState::Working | AgentState::Waiting))
}

/// At its prompt: a command typed now is taken now.
fn ready(state: Option<AgentState>) -> bool {
    matches!(state, Some(AgentState::Present | AgentState::Done))
}

pub struct ChatComposer {
    input: Entity<TextareaState>,
    /// What the agent says it runs at.
    model: Option<String>,
    model_name: Option<String>,
    effort: Option<String>,
    transcript: Option<WirePath>,
    state: Option<AgentState>,
    pub(crate) model_choice: Choice,
    pub(crate) effort_choice: Choice,
    _subscription: Subscription,
}

impl EventEmitter<ComposerEvent> for ChatComposer {}

impl ChatComposer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, look::COMPOSER_LINES)
                .submit_on_enter(true)
                .placeholder(t!("chat-placeholder"))
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, secondary: false } => this.send(window, cx),
            // The send button follows the text.
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        Self {
            input,
            model: None,
            model_name: None,
            effort: None,
            transcript: None,
            state: None,
            model_choice: Choice::default(),
            effort_choice: Choice::default(),
            _subscription: subscription,
        }
    }

    /// The text as it stands, sent if there is any.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        // Trailing line breaks are the Enter the person meant, not text.
        let text = value.trim_end_matches(['\n', '\r']).to_string();
        if text.trim().is_empty() {
            return;
        }
        self.input.update(cx, |state, cx| state.set_value("", window, cx));
        cx.emit(ComposerEvent::Send(text));
    }

    pub fn field_focus(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim().is_empty()
    }

    /// What the agent says now, from the chat's live part.
    pub fn set_live(&mut self, live: &ChatLive, cx: &mut Context<Self>) {
        self.model_choice.heard(live.model.as_deref());
        self.effort_choice.heard(live.effort.as_deref());
        self.model = live.model.clone();
        self.model_name = live.model_name.clone();
        self.effort = live.effort.clone();
        self.transcript = live.transcript.clone();
        cx.notify();
    }

    /// Where the agent stands, from its session: a turn begun or ended, and
    /// the choices held for its end sent now.
    pub fn set_state(&mut self, state: Option<AgentState>, cx: &mut Context<Self>) {
        if self.state == state {
            return;
        }
        self.state = state;
        self.model_choice.turned(busy(state));
        self.effort_choice.turned(busy(state));
        if ready(state) {
            if let Some(alias) = self.model_choice.held.take() {
                self.send_model(alias, cx);
            }
            if let Some(level) = self.effort_choice.held.take() {
                self.send_effort(level, cx);
            }
        }
        cx.notify();
    }

    /// A model from the menu: now, or when the turn ends.
    pub fn pick_model(&mut self, alias: String, cx: &mut Context<Self>) {
        if ready(self.state) {
            self.model_choice.held = None;
            self.send_model(alias, cx);
        } else {
            self.model_choice.held = Some(alias);
        }
        cx.notify();
    }

    /// An effort from the menu: now, or when the turn ends.
    pub fn pick_effort(&mut self, level: String, cx: &mut Context<Self>) {
        if ready(self.state) {
            self.effort_choice.held = None;
            self.send_effort(level, cx);
        } else {
            self.effort_choice.held = Some(level);
        }
        cx.notify();
    }

    fn send_model(&mut self, alias: String, cx: &mut Context<Self>) {
        let Some(command) = models::model_command(&alias) else { return };
        self.model_choice.sent = Some(Sent { value: alias, base: self.model.clone(), turn: false });
        cx.emit(ComposerEvent::Command(command));
    }

    fn send_effort(&mut self, level: String, cx: &mut Context<Self>) {
        let Some(command) = models::effort_command(&level) else { return };
        self.effort_choice.sent = Some(Sent { value: level, base: self.effort.clone(), turn: false });
        cx.emit(ComposerEvent::Command(command));
    }

    fn on_escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_empty(cx) {
            cx.emit(ComposerEvent::Interrupt);
        } else {
            cx.propagate();
        }
    }

    // ------------------------------------------------------------ the toolbar

    /// What the model pill says: the model the agent runs on, and the one
    /// picked for after its turn.
    fn model_now(&self) -> Option<SharedString> {
        models::current_label(self.model.as_deref(), self.model_name.as_deref()).map(Into::into)
    }

    fn model_pill(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let now = self.model_now();
        let held = self.model_choice.held.clone().map(|alias| model_word(&alias));
        let sent = self.model_choice.sent.as_ref().map(|sent| model_word(&sent.value));
        // Sent and not yet answered: the choice. Held: now → next.
        let (first, next) = match (held, sent) {
            (Some(next), _) => (now.unwrap_or_else(|| t!("chat-model").into()), Some(next)),
            (None, Some(sent)) => (sent, None),
            (None, None) => (now.unwrap_or_else(|| t!("chat-model").into()), None),
        };
        let current = self
            .model_choice
            .shown()
            .map(str::to_string)
            .or_else(|| self.model.as_deref().and_then(models::family).map(str::to_string));
        let view = cx.entity().downgrade();
        let enabled = self.state.is_some();
        pill("chat-model-pill", "icons/sparkles.svg", first, next, theme).disabled(!enabled).dropdown_menu_with_anchor(
            Anchor::BottomLeft,
            move |menu: PopupMenu, _, _| {
                let mut menu = menu.label(t!("chat-model-title"));
                for alias in std::iter::once(DEFAULT_MODEL).chain(MODELS.iter().copied()) {
                    let view = view.clone();
                    let checked = current.as_deref() == Some(alias);
                    menu = menu.item(choice(format!("chat-model-{alias}"), model_word(alias), checked).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| this.pick_model(alias.to_string(), cx));
                        },
                    ));
                }
                menu
            },
        )
    }

    fn effort_pill(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let now: SharedString = self.effort.as_deref().map(effort_word).unwrap_or_else(|| t!("chat-effort").into());
        let held = self.effort_choice.held.as_deref().map(effort_word);
        let sent = self.effort_choice.sent.as_ref().map(|sent| effort_word(&sent.value));
        let (first, next) = match (held, sent) {
            (Some(next), _) => (now, Some(next)),
            (None, Some(sent)) => (sent, None),
            (None, None) => (now, None),
        };
        let current = self.effort_choice.shown().map(str::to_string).or_else(|| self.effort.clone());
        let view = cx.entity().downgrade();
        let enabled = self.state.is_some();
        pill("chat-effort-pill", "icons/gauge.svg", first, next, theme).disabled(!enabled).dropdown_menu_with_anchor(
            Anchor::BottomLeft,
            move |menu: PopupMenu, _, _| {
                let mut menu = menu.label(t!("chat-effort-title"));
                for level in std::iter::once(AUTO_EFFORT).chain(EFFORTS.iter().copied()) {
                    let view = view.clone();
                    let checked = current.as_deref() == Some(level);
                    menu = menu.item(choice(format!("chat-effort-{level}"), effort_word(level), checked).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| this.pick_effort(level.to_string(), cx));
                        },
                    ));
                }
                menu
            },
        )
    }

    fn more_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let at_prompt = ready(self.state);
        let working = self.state == Some(AgentState::Working);
        let transcript = self.transcript.clone();
        Button::new("chat-more")
            .debug_selector(|| "chat-more".to_string())
            .icon(IconName::Ellipsis)
            .ghost()
            .xsmall()
            .tooltip(t!("chat-more"))
            // It sits by the right edge: its menu opens to the left.
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu: PopupMenu, _, _| {
                let command = |text: &'static str| {
                    let view = view.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |_, cx| cx.emit(ComposerEvent::Command(text.to_string())));
                    }
                };
                let event = |make: fn() -> ComposerEvent| {
                    let view = view.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |_, cx| cx.emit(make()));
                    }
                };
                let copy = transcript.clone();
                menu.item(
                    PopupMenuItem::new(t!("chat-compact"))
                        .icon(Icon::default().path("icons/fold-vertical.svg"))
                        .disabled(!at_prompt)
                        .on_click(command("/compact")),
                )
                .item(
                    PopupMenuItem::new(t!("chat-clear"))
                        .icon(Icon::default().path("icons/eraser.svg"))
                        .disabled(!at_prompt)
                        .on_click(command("/clear")),
                )
                .item(
                    PopupMenuItem::new(t!("chat-interrupt"))
                        .icon(Icon::default().path("icons/circle-stop.svg"))
                        .disabled(!working)
                        .on_click(event(|| ComposerEvent::Interrupt)),
                )
                .separator()
                .item(
                    PopupMenuItem::new(t!("chat-open-terminal"))
                        .icon(IconName::SquareTerminal)
                        .on_click(event(|| ComposerEvent::ShowTerminal)),
                )
                .item(
                    PopupMenuItem::new(t!("chat-copy-path")).icon(IconName::Copy).disabled(copy.is_none()).on_click(
                        move |_, _, cx| {
                            if let Some(path) = &copy {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path.display()));
                            }
                        },
                    ),
                )
            })
    }
}

/// An entry of the model or the effort menu, marked when it is the current
/// one; `selector` names it for the window's tests.
fn choice(selector: String, word: SharedString, checked: bool) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        let selector = selector.clone();
        div().debug_selector(move || selector.clone()).child(word.clone())
    })
    .checked(checked)
}

/// What a model's short name is called in the menu: declared here, where
/// the list is (rule 2); a name the list does not know is shown as written.
fn model_word(alias: &str) -> SharedString {
    match alias {
        "default" => t!("chat-model-default"),
        "opus" => t!("chat-model-opus"),
        "sonnet" => t!("chat-model-sonnet"),
        "haiku" => t!("chat-model-haiku"),
        "fable" => t!("chat-model-fable"),
        other => other.to_string(),
    }
    .into()
}

/// What an effort level is called; a level the list does not know (a
/// later version's) is shown as the agent wrote it.
fn effort_word(level: &str) -> SharedString {
    match level {
        "auto" => t!("chat-effort-auto"),
        "low" => t!("chat-effort-low"),
        "medium" => t!("chat-effort-medium"),
        "high" => t!("chat-effort-high"),
        "xhigh" => t!("chat-effort-xhigh"),
        "max" => t!("chat-effort-max"),
        other => other.to_string(),
    }
    .into()
}

/// A pill of the toolbar: its icon, what it says now and — for a choice held
/// for the turn's end — an arrow and the next one, then the menu's chevron.
fn pill(
    id: &'static str,
    icon: &'static str,
    first: SharedString,
    next: Option<SharedString>,
    theme: &Theme,
) -> Button {
    let muted = theme.muted_foreground;
    let content = div()
        .flex()
        .items_center()
        .gap(rems_from_px(5.))
        .child(Icon::default().path(icon).xsmall().text_color(muted))
        .child(div().whitespace_nowrap().child(first))
        .when_some(next, |row, next| {
            row.child(Icon::new(IconName::ArrowRight).xsmall().text_color(theme.primary))
                .child(div().whitespace_nowrap().text_color(theme.primary).child(next))
        })
        .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted));
    Button::new(id)
        .debug_selector(move || id.to_string())
        .ghost()
        .xsmall()
        .rounded(ButtonRounded::Size(gpui_kit::px(look::ROUND)))
        .text_color(theme.secondary_foreground)
        .child(content)
}

impl Focusable for ChatComposer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for ChatComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.is_empty(cx);
        let focused = self.focus_handle(cx).contains_focused(window, cx);
        let model = self.model_pill(cx);
        let effort = self.effort_pill(cx);
        let more = self.more_menu(cx);
        let theme = cx.theme();
        let send = Button::new("chat-send")
            .debug_selector(|| "chat-send".to_string())
            .icon(IconName::ArrowUp)
            .primary()
            .xsmall()
            .rounded(ButtonRounded::Size(gpui_kit::px(look::ROUND)))
            .w(rems_from_px(look::SEND_SIZE))
            .h(rems_from_px(look::SEND_SIZE))
            .disabled(empty)
            .tooltip(t!("compose-send"))
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        div()
            .debug_selector(|| "chat-composer".to_string())
            .key_context("ChatComposer")
            .on_action(cx.listener(Self::on_escape))
            .w_full()
            .flex()
            .flex_col()
            .gap(rems_from_px(6.))
            .px(rems_from_px(12.))
            .pt(rems_from_px(10.))
            .pb(rems_from_px(8.))
            .rounded(rems_from_px(look::COMPOSER_RADIUS))
            .border_1()
            .border_color(look::composer_edge(theme, focused))
            .bg(look::composer_fill(theme))
            .child(div().w_full().px(rems_from_px(2.)).child(Textarea::new(&self.input).appearance(false)))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(rems_from_px(2.))
                    // In a narrow pane the pills give way, cut at the right;
                    // "…" and the send button stay whole.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(rems_from_px(2.))
                            .child(model)
                            .child(effort),
                    )
                    .child(div().flex_none().child(more))
                    .child(div().flex_none().child(send)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sent_choice_holds_until_the_agent_answers_or_a_turn_runs() {
        let mut choice = Choice {
            held: None,
            sent: Some(Sent { value: "sonnet".into(), base: Some("claude-opus-5-5".into()), turn: false }),
        };
        choice.heard(Some("claude-opus-5-5"));
        assert_eq!(choice.shown(), Some("sonnet"), "nothing new said yet");
        choice.turned(true);
        choice.heard(Some("claude-opus-5-5"));
        assert_eq!(choice.shown(), Some("sonnet"), "a turn under way");
        choice.turned(false);
        assert_eq!(choice.shown(), None, "the turn ended: what the agent says is the truth");

        let mut choice =
            Choice { held: None, sent: Some(Sent { value: "high".into(), base: Some("medium".into()), turn: false }) };
        choice.heard(Some("high"));
        assert_eq!(choice.shown(), None, "the agent said it");
    }

    #[test]
    fn the_agent_at_its_prompt_takes_commands_and_busy_holds_them() {
        assert!(ready(Some(AgentState::Present)) && ready(Some(AgentState::Done)));
        for state in [None, Some(AgentState::Working), Some(AgentState::Waiting), Some(AgentState::Unknown)] {
            assert!(!ready(state), "{state:?}");
        }
        assert!(busy(Some(AgentState::Working)) && busy(Some(AgentState::Waiting)));
    }
}
