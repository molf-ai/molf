//! An agent's session as a chat (D292): the same run as its terminal, shown
//! as messages — the person's on the right, the agent's answers as
//! Markdown, its tools as rows that open — with its permission questions as
//! buttons (D293) and a field to write in (D291).
//!
//! Everything comes from the daemon (`Update::Chat`) and goes back as calls;
//! the agent stays in its pty, so the terminal is one switch away and
//! nothing here can leave it in a state it would not be in anyway. What
//! this view holds is the client's copy (`molf_core::chat`) and what is open.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    message_scroller::{MessageScroller, MessageScrollerState},
    spinner::Spinner,
    text::TextView,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, Hsla, Role, SharedString, Subscription, WeakEntity,
    Window, div, prelude::*,
};
use molf_core::chat::{Applied, ChatStore, Sending};
use molf_proto::{
    AgentState, Call, CallResult, ChatAsk, ChatItem, ChatLine, ChatLive, InputEvent, LineMark, NoteKind, PasteKind,
    SessionId,
};

use super::compose::{Compose, ComposeEvent};
use crate::{
    gui::{
        control::control_with_id,
        host::driver::ClientSlot,
        scale::rems_from_px,
        shell,
        table::{HostId, key},
    },
    t,
};

/// What a long conversation shows at most; the rest is in the terminal's
/// history and in the agent's own transcript.
const SHOWN: usize = 400;
/// Lines of a tool's output under its row once opened.
const OUTPUT_LINES: usize = 30;
/// The widest the conversation's column gets, in pixels at 100%.
const COLUMN: f32 = 760.;

/// What the chat asks of the tab it is in.
pub enum ChatEvent {
    /// Back to the terminal: a question that is answered there.
    ShowTerminal,
}

/// One row of the list, as drawn: built from the copy whenever it changes,
/// so the list's renderer, which outlives this frame, owns what it draws.
#[derive(Clone, PartialEq)]
enum Row {
    Loading,
    Empty,
    User {
        number: u64,
        text: SharedString,
    },
    Assistant {
        number: u64,
        text: SharedString,
    },
    Thinking {
        number: u64,
        text: SharedString,
        open: bool,
    },
    Tool {
        number: u64,
        id: SharedString,
        name: SharedString,
        summary: SharedString,
        detail: Rc<[ChatLine]>,
        /// The output and whether it failed, once it came.
        result: Option<(SharedString, bool)>,
        /// No result yet and the agent is at work: it is running.
        running: bool,
        open: bool,
    },
    Note {
        note: NoteKind,
        text: SharedString,
    },
    Pending {
        id: u64,
        text: SharedString,
        state: Sending,
        why: Option<SharedString>,
    },
    Ask(ChatAsk),
}

pub struct ChatView {
    host: HostId,
    session: SessionId,
    client: ClientSlot,
    store: ChatStore,
    /// Why a message of ours was refused, by its id.
    refusals: Vec<(u64, SharedString)>,
    /// Rows opened by the person, by tool id or thinking's number.
    opened: HashSet<SharedString>,
    rows: Rc<Vec<Row>>,
    scroller: Entity<MessageScrollerState>,
    compose: Entity<Compose>,
    attached: bool,
    /// The agent is in a turn, as its session says: a tool without a
    /// result is running, not abandoned.
    working: bool,
    _subscription: Subscription,
}

impl gpui_kit::EventEmitter<ChatEvent> for ChatView {}

impl ChatView {
    pub fn new(
        host: HostId,
        session: SessionId,
        client: ClientSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let compose = cx.new(|cx| Compose::new(t!("chat-placeholder").into(), window, cx));
        let subscription = cx.subscribe_in(&compose, window, |this, _, event: &ComposeEvent, _, cx| match event {
            ComposeEvent::Submit(text) => this.send(text.clone(), cx),
            ComposeEvent::Escape => this.interrupt(cx),
            ComposeEvent::Close => {}
        });
        let rows = Rc::new(vec![Row::Loading]);
        let scroller = cx.new(|cx| MessageScrollerState::new(rows.len(), cx));
        Self {
            host,
            session,
            client,
            store: ChatStore::default(),
            refusals: Vec::new(),
            opened: HashSet::new(),
            rows,
            scroller,
            compose,
            attached: false,
            working: false,
            _subscription: subscription,
        }
    }

    /// The composer's field: where the keyboard goes while the chat shows.
    pub fn field_focus(&self, cx: &App) -> FocusHandle {
        self.compose.focus_handle(cx)
    }

    // ------------------------------------------------------------ the daemon

    /// Shows the chat: the daemon sends the conversation and every change.
    pub fn attach(&mut self, cx: &mut Context<Self>) {
        if self.attached {
            return;
        }
        self.attached = true;
        self.store.reattached();
        self.rebuild(cx);
        let (host, session) = (self.host, self.session);
        let view = cx.entity().downgrade();
        shell::later(cx, move |shell, _| {
            shell.request(host, Call::ChatAttach { session }, move |shell, result, cx| {
                let CallResult::Error(error) = result else { return };
                shell.fail(host, &error, cx);
                if let Some(view) = view.upgrade() {
                    view.update(cx, |view, _| view.attached = false);
                }
            });
        });
    }

    pub fn detach(&mut self, cx: &mut Context<Self>) {
        if !self.attached {
            return;
        }
        self.attached = false;
        let (host, session) = (self.host, self.session);
        shell::later(cx, move |shell, cx| shell.call(host, Call::ChatDetach { session }, cx));
    }

    /// What the agent does now, from the session's list entry.
    pub fn set_working(&mut self, working: bool, cx: &mut Context<Self>) {
        if self.working != working {
            self.working = working;
            self.rebuild(cx);
        }
    }

    /// The link went and came back: whatever was attached is attached anew.
    pub fn connection_changed(&mut self, connected: bool, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.attached, false);
        if connected && was {
            self.attach(cx);
        }
    }

    /// One `Update::Chat`. A gap is filled by attaching again.
    pub fn apply(&mut self, reset: bool, first: u64, items: Vec<ChatItem>, live: ChatLive, cx: &mut Context<Self>) {
        match self.store.apply(reset, first, items, live) {
            Applied::Taken { changed: true } => self.rebuild(cx),
            Applied::Taken { changed: false } => {}
            Applied::Gap => {
                self.attached = false;
                self.detach_quietly(cx);
                self.attach(cx);
            }
        }
    }

    fn detach_quietly(&mut self, cx: &mut Context<Self>) {
        let (host, session) = (self.host, self.session);
        shell::later(cx, move |shell, cx| shell.call(host, Call::ChatDetach { session }, cx));
    }

    // ------------------------------------------------------------ the person

    /// A message, shown at once and sent whole (D291).
    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let id = self.store.send(text.clone());
        self.rebuild(cx);
        self.scroller.update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        let (host, session) = (self.host, self.session);
        let view = cx.entity().downgrade();
        shell::later(cx, move |shell, cx| {
            let Some(incarnation) = shell.session(key(host, session)).map(|info| info.incarnation) else {
                return;
            };
            if !shell.connected_to(host) {
                let error = molf_proto::CallError::failed("not connected");
                refuse(&view, id, &error, cx);
                return;
            }
            shell.request(host, Call::Submit { session, incarnation, text }, move |_, result, cx| match result {
                CallResult::Error(error) => refuse(&view, id, &error, cx),
                _ => {
                    if let Some(view) = view.upgrade() {
                        view.update(cx, |view, cx| {
                            view.store.delivered(id);
                            view.rebuild(cx);
                        });
                    }
                }
            });
        });
    }

    fn resend(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(text) = self.store.pending().iter().find(|p| p.id == id).map(|p| p.text.clone()) else { return };
        self.forget(id, cx);
        self.send(text, cx);
    }

    fn forget(&mut self, id: u64, cx: &mut Context<Self>) {
        self.store.forget(id);
        self.refusals.retain(|(refused, _)| *refused != id);
        self.rebuild(cx);
    }

    /// Esc into the agent: its turn stops, as Esc in its terminal would.
    fn interrupt(&mut self, cx: &mut Context<Self>) {
        let incarnation = shell::shell(cx).read(cx).session(key(self.host, self.session)).map(|info| info.incarnation);
        if let (Some(client), Some(incarnation), Some(escape)) =
            (self.client.get(), incarnation, crate::gui::terminal::keys::parse("escape"))
        {
            client.input(self.session, incarnation, InputEvent::Key(escape));
        }
    }

    /// The answer to the question shown (D293).
    fn answer(&mut self, ask: String, allow: bool, cx: &mut Context<Self>) {
        let (host, session) = (self.host, self.session);
        shell::later(cx, move |shell, cx| shell.call(host, Call::ChatAnswer { session, ask, allow }, cx));
    }

    fn toggle(&mut self, key: SharedString, cx: &mut Context<Self>) {
        if !self.opened.remove(&key) {
            self.opened.insert(key);
        }
        self.rebuild(cx);
    }

    // ------------------------------------------------------------ the rows

    /// The rows anew from the copy; the list told which of them changed, so
    /// it measures those again and keeps its place.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let rows = self.rows();
        let old = self.rows.clone();
        let same = old.iter().zip(rows.iter()).take_while(|(a, b)| a == b).count();
        self.rows = Rc::new(rows);
        let count = self.rows.len();
        if same < old.len() || count != old.len() {
            self.scroller.update(cx, |scroller, cx| {
                if !scroller.splice(same..old.len(), count - same, cx) {
                    scroller.reset(count, cx);
                }
            });
        }
        cx.notify();
    }

    fn rows(&self) -> Vec<Row> {
        let items = self.store.items();
        let results: std::collections::HashMap<&str, (&str, bool)> = items
            .iter()
            .filter_map(|item| match item {
                ChatItem::Result { id, text, error } => Some((id.as_str(), (text.as_str(), *error))),
                _ => None,
            })
            .collect();
        let skip = items.len().saturating_sub(SHOWN);
        let mut rows: Vec<Row> = items
            .iter()
            .enumerate()
            .skip(skip)
            .filter_map(|(i, item)| {
                let number = self.store.first() + i as u64;
                Some(match item {
                    ChatItem::User { text } => Row::User { number, text: text.clone().into() },
                    ChatItem::Assistant { text } => Row::Assistant { number, text: text.clone().into() },
                    ChatItem::Thinking { text } => Row::Thinking {
                        number,
                        text: text.clone().into(),
                        open: self.opened.contains(&SharedString::from(format!("thinking-{number}"))),
                    },
                    ChatItem::Tool { id, name, summary, detail } => {
                        let id: SharedString = id.clone().into();
                        let result = results.get(id.as_ref()).map(|(text, error)| ((*text).to_string().into(), *error));
                        Row::Tool {
                            number,
                            open: self.opened.contains(&id),
                            running: result.is_none() && self.working,
                            result,
                            id,
                            name: name.clone().into(),
                            summary: summary.clone().into(),
                            detail: detail.clone().into(),
                        }
                    }
                    // Drawn on its tool's row.
                    ChatItem::Result { .. } => return None,
                    ChatItem::Note { note, text } => Row::Note { note: *note, text: text.clone().into() },
                })
            })
            .collect();
        rows.extend(self.store.pending().iter().map(|pending| Row::Pending {
            id: pending.id,
            text: pending.text.clone().into(),
            state: pending.state,
            why: self.refusals.iter().find(|(id, _)| *id == pending.id).map(|(_, why)| why.clone()),
        }));
        if let Some(ask) = &self.store.live().ask {
            rows.push(Row::Ask(ask.clone()));
        }
        if rows.is_empty() {
            rows.push(if self.store.received() { Row::Empty } else { Row::Loading });
        }
        rows
    }
}

/// A message the daemon refused: said under its bubble.
fn refuse(view: &WeakEntity<ChatView>, id: u64, error: &molf_proto::CallError, cx: &mut App) {
    let why: SharedString = crate::errors::describe(error).into();
    if let Some(view) = view.upgrade() {
        view.update(cx, |view, cx| {
            view.store.refused(id);
            view.refusals.push((id, why));
            view.rebuild(cx);
        });
    }
}

/// What a row looks like. A free function over the row and the theme: the
/// list calls it long after the frame that built the rows.
fn row(row: &Row, view: &WeakEntity<ChatView>, theme: &Theme, cx: &mut App) -> AnyElement {
    let mono = theme.mono_font_family.clone();
    match row {
        Row::Loading => quiet(t!("chat-loading"), theme),
        Row::Empty => quiet(t!("chat-empty"), theme),
        Row::User { number, text } => {
            let number = *number;
            div()
                .w_full()
                .flex()
                .justify_end()
                .items_start()
                .gap(rems_from_px(4.))
                .child(message_menu(view, number, text.clone(), None, cx))
                .child(
                    div()
                        .debug_selector(move || format!("chat-user-{number}"))
                        .max_w(gpui_kit::relative(0.8))
                        .px(rems_from_px(12.))
                        .py(rems_from_px(8.))
                        .rounded(rems_from_px(12.))
                        .bg(theme.secondary)
                        .text_color(theme.secondary_foreground)
                        .child(text.clone()),
                )
                .into_any_element()
        }
        Row::Assistant { number, text } => {
            let number = *number;
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(rems_from_px(4.))
                .child(
                    div()
                        .debug_selector(move || format!("chat-assistant-{number}"))
                        .flex_1()
                        .min_w_0()
                        .child(TextView::markdown(("chat-text", number as usize), text.clone()).selectable(true)),
                )
                .child(message_menu(view, number, text.clone(), Some(PasteKind::Markdown), cx))
                .into_any_element()
        }
        Row::Thinking { number, text, open } => {
            let key: SharedString = format!("thinking-{number}").into();
            let header = fold(("chat-thinking", *number as usize), t!("chat-thinking"), *open, theme)
                .child(div().text_color(theme.muted_foreground).italic().child(SharedString::from(t!("chat-thinking"))))
                .on_click(toggle(view, key));
            div()
                .flex()
                .flex_col()
                .gap(rems_from_px(4.))
                .child(header)
                .when(*open, |el| {
                    el.child(
                        div()
                            .pl(rems_from_px(20.))
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(TextView::markdown(("chat-thought", *number as usize), text.clone())),
                    )
                })
                .into_any_element()
        }
        Row::Tool { number, id, name, summary, detail, result, running, open } => {
            let tool = ToolRow { number: *number, id, name, summary, detail, result, running: *running, open: *open };
            tool_row(tool, view, theme)
        }
        Row::Note { note, text } => match note {
            NoteKind::Output => div()
                .px(rems_from_px(10.))
                .py(rems_from_px(6.))
                .rounded(rems_from_px(6.))
                .bg(theme.muted)
                .font_family(mono)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text.clone())
                .into_any_element(),
            NoteKind::Error => div()
                .flex()
                .gap(rems_from_px(6.))
                .items_start()
                .text_sm()
                .text_color(theme.danger)
                .child(gpui_kit::component::Icon::new(IconName::TriangleAlert).xsmall())
                .child(div().flex_1().min_w_0().child(text.clone()))
                .into_any_element(),
            NoteKind::Interrupted => quiet(t!("chat-interrupted"), theme),
            NoteKind::Compacted => quiet(t!("chat-compacted"), theme),
        },
        Row::Pending { id, text, state, why } => pending_row(*id, text, *state, why, view, theme),
        Row::Ask(ask) => ask_card(ask, view, theme, cx),
    }
}

/// The "…" beside a message (D405): its text copied, or published through
/// the session's host — offered only while that host has a paste service
/// connected. An answer goes as Markdown, which it is.
fn message_menu(
    view: &WeakEntity<ChatView>,
    number: u64,
    text: SharedString,
    kind: Option<PasteKind>,
    cx: &App,
) -> AnyElement {
    use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
    let host = view.upgrade().map(|view| view.read(cx).host);
    let ready = host.is_some_and(|host| shell::shell(cx).read(cx).paste_ready(host));
    Button::new(gpui_kit::ElementId::NamedInteger("chat-menu".into(), number))
        .debug_selector(move || format!("chat-menu-{number}"))
        .icon(IconName::Ellipsis)
        .ghost()
        .xsmall()
        .tooltip(t!("chat-menu"))
        .accessibility_label(t!("chat-menu"))
        .dropdown_menu(move |menu, _, _| {
            let copied = text.clone();
            let menu = menu.item(PopupMenuItem::new(t!("chat-menu-copy")).on_click(move |_, _, cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copied.to_string()))
            }));
            match host.filter(|_| ready) {
                Some(host) => {
                    let text = text.clone();
                    menu.item(PopupMenuItem::new(t!("chat-menu-publish")).on_click(move |_, _, cx| {
                        let content = text.to_string();
                        shell::later(cx, move |shell, _| {
                            shell.publish(host, molf_proto::PasteSource::Text { content }, None, kind)
                        });
                    }))
                }
                None => menu,
            }
        })
        .into_any_element()
}

/// What a tool row is drawn from.
struct ToolRow<'a> {
    number: u64,
    id: &'a SharedString,
    name: &'a SharedString,
    summary: &'a SharedString,
    detail: &'a Rc<[ChatLine]>,
    result: &'a Option<(SharedString, bool)>,
    running: bool,
    open: bool,
}

/// A tool the agent called: its name, its one line and how it went; opened,
/// its input and its output.
fn tool_row(tool: ToolRow, view: &WeakEntity<ChatView>, theme: &Theme) -> AnyElement {
    let ToolRow { number, id, name, summary, detail, result, running, open } = tool;
    let mono = theme.mono_font_family.clone();
    let state: AnyElement = match result {
        None if running => Spinner::new().xsmall().color(theme.muted_foreground).into_any_element(),
        // Stopped before it answered: nothing to say beside it.
        None => div().into_any_element(),
        Some((_, true)) => {
            div().text_color(theme.danger).child(SharedString::from(t!("chat-tool-failed"))).into_any_element()
        }
        Some(_) => {
            gpui_kit::component::Icon::new(IconName::Check).xsmall().text_color(theme.success).into_any_element()
        }
    };
    let header = fold(("chat-tool", number as usize), name.clone(), open, theme)
        .debug_selector(move || format!("chat-tool-{number}"))
        .child(div().flex_none().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(name.clone()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .font_family(mono.clone())
                .text_color(theme.muted_foreground)
                .child(summary.clone()),
        )
        .child(div().flex_none().text_xs().child(state))
        .on_click(toggle(view, id.clone()));
    let body = open.then(|| {
        let output = result.as_ref().map(|(text, error)| {
            let shown: String = text.lines().take(OUTPUT_LINES).collect::<Vec<_>>().join("\n");
            let cut = text.lines().count() > OUTPUT_LINES;
            div()
                .px(rems_from_px(10.))
                .py(rems_from_px(6.))
                .rounded(rems_from_px(6.))
                .bg(theme.muted)
                .font_family(mono.clone())
                .text_xs()
                .text_color(if *error { theme.danger } else { theme.muted_foreground })
                .child(shown)
                .when(cut, |el| el.child("…"))
        });
        div()
            .pl(rems_from_px(20.))
            .flex()
            .flex_col()
            .gap(rems_from_px(4.))
            .when(!detail.is_empty(), |el| el.child(lines(detail, theme)))
            .children(output)
    });
    div().flex().flex_col().gap(rems_from_px(4.)).child(header).children(body).into_any_element()
}

/// A message of ours the conversation does not show yet: dimmed while on
/// its way, with the reason and the way out when refused.
fn pending_row(
    id: u64,
    text: &SharedString,
    state: Sending,
    why: &Option<SharedString>,
    view: &WeakEntity<ChatView>,
    theme: &Theme,
) -> AnyElement {
    let status = match state {
        Sending::Out => t!("chat-sending"),
        Sending::Delivered => t!("chat-delivered"),
        Sending::Refused => t!("chat-not-sent"),
    };
    let refused = state == Sending::Refused;
    let (retry, dismiss) = (view.clone(), view.clone());
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_end()
        .gap(rems_from_px(4.))
        .child(
            div()
                .debug_selector(move || format!("chat-pending-{id}"))
                .max_w(gpui_kit::relative(0.8))
                .px(rems_from_px(12.))
                .py(rems_from_px(8.))
                .rounded(rems_from_px(12.))
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
                .opacity(if refused { 1.0 } else { 0.6 })
                .when(refused, |el| el.border_1().border_color(theme.danger))
                .child(text.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(rems_from_px(6.))
                .text_xs()
                .text_color(if refused { theme.danger } else { theme.muted_foreground })
                .when(!refused, |el| el.child(Spinner::new().xsmall().color(theme.muted_foreground)))
                .child(SharedString::from(status))
                .children(why.clone())
                .when(refused, |el| {
                    el.child(
                        Button::new(("chat-retry", id as usize)).label(t!("chat-retry")).ghost().xsmall().on_click(
                            move |_, _, cx| {
                                if let Some(view) = retry.upgrade() {
                                    view.update(cx, |view, cx| view.resend(id, cx));
                                }
                            },
                        ),
                    )
                    .child(
                        Button::new(("chat-dismiss", id as usize)).label(t!("chat-dismiss")).ghost().xsmall().on_click(
                            move |_, _, cx| {
                                if let Some(view) = dismiss.upgrade() {
                                    view.update(cx, |view, cx| view.forget(id, cx));
                                }
                            },
                        ),
                    )
                }),
        )
        .into_any_element()
}

/// A permission question as a card (D293): what the agent wants to do, and
/// the two answers — or, for a question with choices of its own, the way to
/// the terminal where it is answered.
fn ask_card(ask: &ChatAsk, view: &WeakEntity<ChatView>, theme: &Theme, _: &mut App) -> AnyElement {
    let (allow, deny, terminal) = (view.clone(), view.clone(), view.clone());
    let (allow_id, deny_id) = (ask.id.clone(), ask.id.clone());
    let answers: AnyElement = if ask.answerable {
        div()
            .flex()
            .gap(rems_from_px(8.))
            .child(
                Button::new("chat-allow")
                    .debug_selector(|| "chat-allow".to_string())
                    .label(t!("chat-allow"))
                    .primary()
                    .small()
                    .on_click(move |_, _, cx| {
                        if let Some(view) = allow.upgrade() {
                            view.update(cx, |view, cx| view.answer(allow_id.clone(), true, cx));
                        }
                    }),
            )
            .child(
                Button::new("chat-deny")
                    .debug_selector(|| "chat-deny".to_string())
                    .label(t!("chat-deny"))
                    .danger()
                    .small()
                    .on_click(move |_, _, cx| {
                        if let Some(view) = deny.upgrade() {
                            view.update(cx, |view, cx| view.answer(deny_id.clone(), false, cx));
                        }
                    }),
            )
            .into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .gap(rems_from_px(8.))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(SharedString::from(t!("chat-ask-in-terminal"))),
            )
            .child(
                Button::new("chat-open-terminal")
                    .debug_selector(|| "chat-open-terminal".to_string())
                    .label(t!("chat-open-terminal"))
                    .small()
                    .on_click(move |_, _, cx| {
                        if let Some(view) = terminal.upgrade() {
                            view.update(cx, |_, cx| cx.emit(ChatEvent::ShowTerminal));
                        }
                    }),
            )
            .into_any_element()
    };
    div()
        .debug_selector(|| "chat-ask".to_string())
        .w_full()
        .flex()
        .flex_col()
        .gap(rems_from_px(8.))
        .p(rems_from_px(12.))
        .rounded(rems_from_px(10.))
        .border_1()
        .border_color(theme.warning)
        .bg(theme.warning.opacity(0.08))
        .child(
            div()
                .flex()
                .items_center()
                .gap(rems_from_px(8.))
                .child(gpui_kit::component::Icon::new(IconName::TriangleAlert).small().text_color(theme.warning))
                .child(
                    div().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(SharedString::from(t!("chat-ask-title"))),
                )
                .child(div().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(ask.tool.clone())),
        )
        .when(!ask.summary.is_empty(), |card| {
            card.child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_sm()
                    .text_color(theme.foreground)
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(ask.summary.clone()),
            )
        })
        .when(!ask.detail.is_empty(), |card| card.child(lines(&ask.detail, theme)))
        .child(answers)
        .into_any_element()
}

/// A tool's input line by line: removed and added lines tinted.
fn lines(lines: &[ChatLine], theme: &Theme) -> impl IntoElement + use<> {
    let colour = |mark: LineMark| -> (Hsla, Hsla) {
        match mark {
            LineMark::Added => (theme.success, theme.success.opacity(0.10)),
            LineMark::Removed => (theme.danger, theme.danger.opacity(0.10)),
            LineMark::Context => (theme.muted_foreground, gpui_kit::transparent_black()),
        }
    };
    div()
        .py(rems_from_px(4.))
        .rounded(rems_from_px(6.))
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .overflow_hidden()
        .children(lines.iter().map(|line| {
            let (fg, bg) = colour(line.mark);
            // A mark, not words: the same glyphs a diff has in any language.
            let sign = match line.mark {
                LineMark::Added => "+ ",
                LineMark::Removed => "- ",
                LineMark::Context => "  ",
            };
            div().px(rems_from_px(10.)).text_color(fg).bg(bg).whitespace_nowrap().child(format!("{sign}{}", line.text))
        }))
}

/// A row that opens and closes on a click: its chevron, then what it holds.
fn fold(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    open: bool,
    theme: &Theme,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let hover = theme.secondary_hover;
    control_with_id(id, Role::Button, label)
        .w_full()
        .min_h(rems_from_px(26.))
        .px(rems_from_px(8.))
        .flex()
        .items_center()
        .gap(rems_from_px(8.))
        .rounded(rems_from_px(6.))
        .bg(theme.muted.opacity(0.5))
        .text_sm()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(
            gpui_kit::component::Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                .xsmall()
                .text_color(theme.muted_foreground),
        )
}

fn toggle(
    view: &WeakEntity<ChatView>,
    key: SharedString,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, _, cx| {
        if let Some(view) = view.upgrade() {
            view.update(cx, |view, cx| view.toggle(key.clone(), cx));
        }
    }
}

/// A line of the chat's own, centred and quiet.
fn quiet(text: String, theme: &Theme) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(SharedString::from(text))
        .into_any_element()
}

impl Focusable for ChatView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field_focus(cx)
    }
}

impl Render for ChatView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = shell::shell(cx)
            .read(cx)
            .session(key(self.host, self.session))
            .and_then(|info| info.agent.as_ref())
            .map(|agent| agent.state);
        let theme = cx.theme().clone();
        let rows = self.rows.clone();
        let view = cx.entity().downgrade();
        let list_theme = theme.clone();
        let list =
            MessageScroller::new(("chat-list", self.session.0 as usize), self.scroller.clone(), move |ix, _, cx| {
                let content = match rows.get(ix) {
                    Some(found) => row(found, &view, &list_theme, cx),
                    None => div().into_any_element(),
                };
                // A reading column, as wide as text reads well and no wider.
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(div().w_full().max_w(rems_from_px(COLUMN)).min_w_0().child(content))
            })
            // Calmer than the list's own gap between rows.
            .with_row_style(gpui_kit::StyleRefinement::default().pb(rems_from_px(14.)))
            .with_jump_button_label(t!("chat-jump-to-latest"))
            .with_bottom_fade(theme.background);
        let status = match state {
            Some(AgentState::Working) => Some((t!("chat-working"), true)),
            Some(AgentState::Waiting) => Some((t!("chat-waiting"), false)),
            _ => None,
        };
        let status = status.map(|(text, working)| {
            div()
                .flex_none()
                .px(rems_from_px(16.))
                .h(rems_from_px(26.))
                .flex()
                .items_center()
                .gap(rems_from_px(8.))
                .text_xs()
                .text_color(theme.muted_foreground)
                .when(working, |el| el.child(Spinner::new().xsmall().color(theme.primary)))
                .child(SharedString::from(text))
                .child(div().flex_1())
                .when(working, |el| {
                    el.child(
                        Button::new("chat-stop")
                            .debug_selector(|| "chat-stop".to_string())
                            .label(t!("chat-stop"))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.interrupt(cx))),
                    )
                })
        });
        div()
            .id(("chat", self.session.0 as usize))
            .debug_selector(|| "chat".to_string())
            .key_context("Chat")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(div().flex_1().min_h_0().child(list.size_full()))
            .children(status)
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .justify_center()
                    .px(rems_from_px(12.))
                    .pb(rems_from_px(8.))
                    .pt(rems_from_px(4.))
                    .child(div().w_full().max_w(rems_from_px(COLUMN)).child(self.compose.clone())),
            )
    }
}
