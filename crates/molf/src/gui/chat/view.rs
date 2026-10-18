//! An agent's session as a chat (D292): the same run as its terminal, shown
//! as messages — the person's on the right, the agent's answers as
//! Markdown, its tools as rows that open — with its permission questions as
//! buttons (D293) and a composer to write in (D291, D363). What the agent's
//! program says in the person's name — a background task back, a command
//! run, a notice — is a quiet line of its own, never the person's bubble
//! (D360).
//!
//! Everything comes from the daemon (`Update::Chat`) and goes back as calls;
//! the agent stays in its pty, so the terminal is one switch away and
//! nothing here can leave it in a state it would not be in anyway. What
//! this view holds is the client's copy (`molf_core::chat`) and what is open.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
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
    AgentState, Call, CallResult, ChatAsk, ChatItem, ChatLine, ChatLive, InputEvent, LineMark, NoteKind, SessionId,
};

use super::composer::{ChatComposer, ComposerEvent};
use crate::{
    gui::{
        control::control_with_id,
        host::driver::ClientSlot,
        look,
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
        /// Pictures that came with it: the text names them `[Image #N]`.
        images: u32,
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
    /// A background task back, or the CLI's own notice: one quiet line,
    /// opened for what it left (D360).
    Notice {
        number: u64,
        note: NoteKind,
        text: SharedString,
        detail: SharedString,
        open: bool,
    },
    /// A command the person ran: a small pill on their side.
    Command {
        number: u64,
        text: SharedString,
    },
    /// A command's output: its first line, opened for the rest.
    Output {
        number: u64,
        text: SharedString,
        open: bool,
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
    composer: Entity<ChatComposer>,
    attached: bool,
    /// The agent's state, as its session says: in a turn, a tool without a
    /// result is running, not abandoned.
    state: Option<AgentState>,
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
        let composer = cx.new(|cx| ChatComposer::new(window, cx));
        let subscription = cx.subscribe_in(&composer, window, |this, _, event: &ComposerEvent, _, cx| match event {
            ComposerEvent::Send(text) => this.send(text.clone(), cx),
            ComposerEvent::Command(command) => this.command(command.clone(), cx),
            ComposerEvent::Interrupt => this.interrupt(cx),
            ComposerEvent::ShowTerminal => cx.emit(ChatEvent::ShowTerminal),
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
            composer,
            attached: false,
            state: None,
            _subscription: subscription,
        }
    }

    /// The composer's field: where the keyboard goes while the chat shows.
    pub fn field_focus(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).field_focus(cx)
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

    /// What the agent does now, from the session's list entry: `None` when
    /// none is there.
    pub fn set_state(&mut self, state: Option<AgentState>, cx: &mut Context<Self>) {
        if self.state == state {
            return;
        }
        let was_working = self.working();
        self.state = state;
        self.composer.update(cx, |composer, cx| composer.set_state(state, cx));
        if self.working() != was_working {
            self.rebuild(cx);
        }
    }

    fn working(&self) -> bool {
        self.state == Some(AgentState::Working)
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
        let news = live != *self.store.live();
        if news {
            self.composer.update(cx, |composer, cx| composer.set_live(&live, cx));
        }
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

    /// A command of the composer's toolbar (D362), typed for the person as a
    /// message would be (D291) but with no bubble: the conversation shows it
    /// as a command once the agent took it. A refusal is said as any failed
    /// call is.
    fn command(&mut self, text: String, cx: &mut Context<Self>) {
        let (host, session) = (self.host, self.session);
        shell::later(cx, move |shell, _| {
            let Some(incarnation) = shell.session(key(host, session)).map(|info| info.incarnation) else { return };
            shell.request(host, Call::Submit { session, incarnation, text }, move |shell, result, cx| {
                if let CallResult::Error(error) = result {
                    shell.fail(host, &error, cx);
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
                let opened = |kind: &str| self.opened.contains(&SharedString::from(format!("{kind}-{number}")));
                Some(match item {
                    ChatItem::User { text, images } => Row::User { number, text: text.clone().into(), images: *images },
                    ChatItem::Assistant { text } => Row::Assistant { number, text: text.clone().into() },
                    ChatItem::Thinking { text } => {
                        Row::Thinking { number, text: text.clone().into(), open: opened("thinking") }
                    }
                    ChatItem::Tool { id, name, summary, detail } => {
                        let id: SharedString = id.clone().into();
                        let result = results.get(id.as_ref()).map(|(text, error)| ((*text).to_string().into(), *error));
                        Row::Tool {
                            number,
                            open: self.opened.contains(&id),
                            running: result.is_none() && self.working(),
                            result,
                            id,
                            name: name.clone().into(),
                            summary: summary.clone().into(),
                            detail: detail.clone().into(),
                        }
                    }
                    // Drawn on its tool's row.
                    ChatItem::Result { .. } => return None,
                    ChatItem::Note { note, text, detail } => match note {
                        NoteKind::Command => Row::Command { number, text: text.clone().into() },
                        NoteKind::Output => Row::Output { number, text: text.clone().into(), open: opened("output") },
                        NoteKind::TaskDone
                        | NoteKind::TaskFailed
                        | NoteKind::TaskStopped
                        | NoteKind::Task
                        | NoteKind::Notice => Row::Notice {
                            number,
                            note: *note,
                            text: text.clone().into(),
                            detail: detail.clone().into(),
                            open: opened("notice"),
                        },
                        NoteKind::Error | NoteKind::Interrupted | NoteKind::Compacted => {
                            Row::Note { note: *note, text: text.clone().into() }
                        }
                    },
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
        Row::User { number, text, images } => {
            let number = *number;
            // A picture of the conversation's is not sent to the window:
            // a tile says one was there, the text says where (`[Image #N]`).
            let tiles = (*images > 0).then(|| {
                div().flex().flex_wrap().justify_end().gap(rems_from_px(4.)).children((1..=*images).map(|n| {
                    div()
                        .debug_selector(move || format!("chat-image-tile-{number}-{n}"))
                        .size(rems_from_px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(rems_from_px(8.))
                        .bg(theme.muted)
                        .child(Icon::default().path("icons/image.svg").small().text_color(theme.muted_foreground))
                }))
            });
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_end()
                .gap(rems_from_px(4.))
                .children(tiles)
                .when(!text.is_empty(), |el| {
                    el.child(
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
                })
                .into_any_element()
        }
        Row::Notice { number, note, text, detail, open } => {
            notice_row(NoticeRow { number: *number, note: *note, text, detail, open: *open }, view, theme)
        }
        Row::Command { number, text } => {
            let number = *number;
            div()
                .w_full()
                .flex()
                .justify_end()
                .child(
                    div()
                        .debug_selector(move || format!("chat-command-{number}"))
                        .max_w(gpui_kit::relative(0.8))
                        .flex()
                        .items_center()
                        .gap(rems_from_px(6.))
                        .px(rems_from_px(8.))
                        .py(rems_from_px(3.))
                        .rounded(rems_from_px(look::COMMAND_RADIUS))
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(look::notice_fg(theme))
                        .child(Icon::new(IconName::SquareTerminal).xsmall())
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_family(mono.clone())
                                .child(text.clone()),
                        ),
                )
                .into_any_element()
        }
        Row::Output { number, text, open } => output_row(*number, text, *open, view, theme),
        Row::Assistant { number, text } => {
            let number = *number;
            div()
                .debug_selector(move || format!("chat-assistant-{number}"))
                .w_full()
                .child(TextView::markdown(("chat-text", number as usize), text.clone()).selectable(true))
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
            // Drawn as rows of their own (`rows`).
            _ => div().into_any_element(),
        },
        Row::Pending { id, text, state, why } => pending_row(*id, text, *state, why, view, theme),
        Row::Ask(ask) => ask_card(ask, view, theme, cx),
    }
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

/// What a notice row is drawn from.
struct NoticeRow<'a> {
    number: u64,
    note: NoteKind,
    text: &'a SharedString,
    detail: &'a SharedString,
    open: bool,
}

/// A background task back or the CLI's notice (D360): one muted line — how
/// it ended, its summary — that opens for what it left, when it left
/// anything. Never a bubble: the person did not write it.
fn notice_row(notice: NoticeRow, view: &WeakEntity<ChatView>, theme: &Theme) -> AnyElement {
    let NoticeRow { number, note, text, detail, open } = notice;
    let muted = look::notice_fg(theme);
    let (icon, colour, title) = match note {
        NoteKind::TaskDone => (Icon::new(IconName::CircleCheck), theme.success, Some(t!("chat-task-done"))),
        NoteKind::TaskFailed => (Icon::new(IconName::CircleX), theme.danger, Some(t!("chat-task-failed"))),
        NoteKind::TaskStopped => (Icon::default().path("icons/circle-stop.svg"), muted, Some(t!("chat-task-stopped"))),
        NoteKind::Task => (Icon::new(IconName::Info), muted, Some(t!("chat-task"))),
        _ => (Icon::new(IconName::Info), muted, None),
    };
    let openable = !detail.is_empty();
    let label: SharedString = title.clone().map(SharedString::from).unwrap_or_else(|| text.clone());
    let hover = theme.secondary_hover.opacity(look::HOVER_ALPHA);
    let line = control_with_id(("chat-notice", number as usize), Role::Button, label)
        .debug_selector(move || format!("chat-notice-{number}"))
        .w_full()
        .min_h(rems_from_px(22.))
        .px(rems_from_px(6.))
        .flex()
        .items_center()
        .gap(rems_from_px(8.))
        .rounded(rems_from_px(look::HOVER_RADIUS))
        .text_xs()
        .text_color(muted)
        .child(icon.xsmall().text_color(colour).flex_none())
        .children(
            title
                .map(|title| div().flex_none().text_color(theme.secondary_foreground).child(SharedString::from(title))),
        )
        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(text.clone()))
        .when(openable, |line| {
            line.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(
                    Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                        .xsmall()
                        .text_color(muted)
                        .flex_none(),
                )
                .on_click(toggle(view, format!("notice-{number}").into()))
        });
    let body = (open && openable).then(|| {
        div()
            .ml(rems_from_px(26.))
            .px(rems_from_px(10.))
            .py(rems_from_px(6.))
            .rounded(rems_from_px(6.))
            .bg(theme.muted)
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .text_color(muted)
            .child(detail.clone())
    });
    div().flex().flex_col().gap(rems_from_px(4.)).child(line).children(body).into_any_element()
}

/// A command's output: its first line, muted and monospaced; longer, a
/// chevron opens the rest.
fn output_row(number: u64, text: &SharedString, open: bool, view: &WeakEntity<ChatView>, theme: &Theme) -> AnyElement {
    let muted = look::notice_fg(theme);
    let first = text.lines().next().unwrap_or_default().to_string();
    let longer = text.lines().nth(1).is_some();
    let hover = theme.secondary_hover;
    let shown: SharedString = if open || !longer { text.clone() } else { first.into() };
    control_with_id(("chat-output", number as usize), Role::Button, shown.clone())
        .debug_selector(move || format!("chat-output-{number}"))
        .w_full()
        .flex()
        .items_start()
        .gap(rems_from_px(6.))
        .px(rems_from_px(10.))
        .py(rems_from_px(6.))
        .rounded(rems_from_px(6.))
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .text_color(muted)
        .child(div().flex_1().min_w_0().when(!open, |el| el.overflow_hidden().text_ellipsis()).child(shown))
        .when(longer, |row| {
            row.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(
                    Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall().flex_none(),
                )
                .on_click(toggle(view, format!("output-{number}").into()))
        })
        .into_any_element()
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
                    .pb(rems_from_px(10.))
                    .pt(rems_from_px(4.))
                    .child(div().w_full().max_w(rems_from_px(COLUMN)).child(self.composer.clone())),
            )
    }
}
