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
//!
//! Its text is selected with the mouse and copied with ⌘C (D443): the
//! window's own selection (GPUI Kit's `TextSelection`); a drag stays inside
//! the message it began in.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::base::{ElementExt as _, SelectableText, TextSelection, TextSelectionScopeId};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    input::Copy,
    menu::{ContextMenuExt as _, PopupMenu},
    message_scroller::{MessageScroller, MessageScrollerState},
    spinner::Spinner,
    text::TextView,
};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, ElementId, Entity, ExternalPaths, FocusHandle, Focusable, Hsla, Image,
    MouseButton, ObjectFit, Role, SharedString, Subscription, WeakEntity, Window, div, img, prelude::*,
};
use molf_core::chat::{
    Again, Applied, ChatStore, Sending,
    activity::{ActivityGroup, Entry, ToolKind},
};
use molf_proto::{
    AgentState, Attachment, Call, CallResult, ChatAsk, ChatItem, ChatLine, ChatLive, InputEvent, LineMark, NoteKind,
    PasteKind, SessionId,
};

use super::{
    composer::{ChatComposer, ComposerEvent, Outgoing},
    pictures::{Picture, PictureEvent, Stage},
};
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
/// The space between two messages, in pixels at 100%: calmer than the
/// list's own.
const GAP: f32 = 14.;

/// What the chat asks of the tab it is in.
pub enum ChatEvent {
    /// Back to the terminal: a question that is answered there.
    ShowTerminal,
}

/// The small copies of a message's pictures, as sent from this window
/// (D361): `None` for one not made yet. Equal when they are the same
/// copies — a row is rebuilt often, and the pictures are not compared.
#[derive(Clone, Default)]
struct Thumbs(Rc<[Option<Arc<Image>>]>);

impl PartialEq for Thumbs {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().zip(other.0.iter()).all(|pair| match pair {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            })
    }
}

/// A message of this window's on its way (D291, D361): what is typed into
/// the agent, and the pictures pasted into it, which it waits for.
struct Sent {
    text: String,
    pictures: Vec<(u32, Entity<Picture>)>,
    /// Gone to the daemon — or refused for a picture that did not get
    /// there.
    out: bool,
    queued: bool,
    _subscriptions: Vec<Subscription>,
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
        /// Their small copies, when this window sent them.
        thumbs: Option<Thumbs>,
    },
    Assistant {
        number: u64,
        text: SharedString,
    },
    Activity {
        number: u64,
        label: SharedString,
        failed: Option<SharedString>,
        running: bool,
        open: bool,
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
        number: u64,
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
        thumbs: Thumbs,
    },
    Ask(ChatAsk),
}

/// The message a row shows, as far as selecting its text goes (D443): a
/// drag stays inside the message it began in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Item(u64),
    Pending(u64),
    Ask,
}

/// Where a tool's input stands in the window's selection; its output is
/// next (D443). The selection orders every piece of text by a number and
/// takes in, between the two ends of a drag, the pieces numbered between
/// theirs. Markdown answers number themselves 1, 2, 3… as they are painted;
/// every other message is one piece, at 0. A press beside a tool's text —
/// on its header — is anchored in the nearest text above it, a piece of an
/// earlier message: the window resolves the press against the frame before
/// the other messages are parked. That piece's number is below these, so a
/// drag from there into the output takes in the input on its way.
fn tool_order(number: u64) -> u64 {
    (1 << 32) + 2 * number
}

impl Row {
    fn owner(&self) -> Option<Owner> {
        match self {
            Row::Loading | Row::Empty => None,
            Row::User { number, .. }
            | Row::Assistant { number, .. }
            | Row::Activity { number, .. }
            | Row::Thinking { number, .. }
            | Row::Tool { number, .. }
            | Row::Note { number, .. }
            | Row::Notice { number, .. }
            | Row::Command { number, .. }
            | Row::Output { number, .. } => Some(Owner::Item(*number)),
            Row::Pending { id, .. } => Some(Owner::Pending(*id)),
            Row::Ask(_) => Some(Owner::Ask),
        }
    }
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
    opened_groups: HashSet<u64>,
    rows: Rc<Vec<Row>>,
    /// While the left button is down, the message it went down in — `None`
    /// when it went down anywhere else in the window (D443): meanwhile the
    /// text of every other row is parked in `parked`.
    pressed: Option<Option<Owner>>,
    /// Where the last press left a selection, until the next press or until
    /// the selection is gone: the other rows stay parked meanwhile (D443).
    held: Option<Option<Owner>>,
    /// A selection scope never made the window's: text in it cannot be
    /// reached by a drag.
    parked: TextSelectionScopeId,
    scroller: Entity<MessageScrollerState>,
    composer: Entity<ChatComposer>,
    attached: bool,
    /// The agent's state, as its session says: in a turn, a tool without a
    /// result is running, not abandoned.
    state: Option<AgentState>,
    /// This window's messages the conversation does not show yet, by their
    /// pending id: what is sent again, and the pictures waited for. In the
    /// order they were sent, which is the order they go out in.
    sent: BTreeMap<u64, Sent>,
    /// The pictures of messages sent from here that the conversation shows
    /// now, by item number, with the item's text to make sure it is still
    /// that message: the conversation keeps only a count of them.
    sent_thumbs: HashMap<u64, (String, Thumbs)>,
    /// Wakes the chat when a delivered message is due to be said not taken
    /// (D448); a new one replaces it.
    expiry: Option<gpui_kit::Task<()>>,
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
        let composer = cx.new(|cx| ChatComposer::new(host, session, window, cx));
        let subscription = cx.subscribe_in(&composer, window, |this, _, event: &ComposerEvent, _, cx| match event {
            ComposerEvent::Send(outgoing) => this.send(outgoing.clone(), cx),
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
            opened_groups: HashSet::new(),
            rows,
            pressed: None,
            held: None,
            parked: TextSelectionScopeId::new(),
            scroller,
            composer,
            attached: false,
            state: None,
            sent: BTreeMap::new(),
            sent_thumbs: HashMap::new(),
            expiry: None,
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
        self.follow_agent(cx);
        self.rebuild(cx);
        let (host, session) = (self.host, self.session);
        let view = cx.entity().downgrade();
        shell::later(cx, move |shell, _| {
            shell.request(host, Call::ChatAttach { session }, move |shell, result, cx| {
                let CallResult::Error(error) = result else { return };
                shell.fail(host, &error, cx);
                if let Some(view) = view.upgrade() {
                    view.update(cx, |view, cx| {
                        view.attached = false;
                        view.follow_agent(cx);
                    });
                }
            });
        });
    }

    pub fn detach(&mut self, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, _| composer.hidden());
        if !self.attached {
            return;
        }
        self.attached = false;
        self.follow_agent(cx);
        let (host, session) = (self.host, self.session);
        shell::later(cx, move |shell, cx| shell.call(host, Call::ChatDetach { session }, cx));
    }

    /// What the agent does now, from the session's list entry: `None` when
    /// none is there; `queued` when the daemon's queue has a message that
    /// goes in at its next turn by itself (D440).
    pub fn set_state(&mut self, state: Option<AgentState>, queued: bool, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| composer.set_state(state, queued, cx));
        if self.state == state {
            return;
        }
        let was_working = self.working();
        self.state = state;
        self.follow_agent(cx);
        if self.working() != was_working {
            self.rebuild(cx);
        }
    }

    /// The agent as the not-taken clock hears of it (D448): only while the
    /// chat is attached can the conversation show a message, so a chat let
    /// go — the terminal shown instead, the link down — counts nothing, and
    /// its count starts over once it is attached again.
    fn follow_agent(&mut self, cx: &mut Context<Self>) {
        let state = if self.attached { self.state } else { None };
        // The executor's clock: the tests' moves when they say.
        self.store.agent(state, cx.background_executor().now());
        self.watch_taking(cx);
    }

    /// Wakes at the next delivered message's deadline, the agent staying
    /// as it is (D448); none due, none waited for.
    fn watch_taking(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.store.deadline() else {
            self.expiry = None;
            return;
        };
        let wait = deadline.saturating_duration_since(cx.background_executor().now());
        self.expiry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |view, cx| {
                if view.store.expire(cx.background_executor().now()) {
                    view.rebuild(cx);
                }
                view.watch_taking(cx);
            });
        }));
    }

    fn working(&self) -> bool {
        self.state == Some(AgentState::Working)
    }

    /// The link went and came back: whatever was attached is attached anew.
    pub fn connection_changed(&mut self, connected: bool, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.attached, false);
        self.follow_agent(cx);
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
        let applied = self.store.apply(reset, first, items, live);
        self.settled(cx);
        match applied {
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

    /// Messages of this window the conversation has brought back: their
    /// pictures' small copies stay, by the item each became.
    fn settled(&mut self, cx: &App) {
        for (id, number) in self.store.take_settled() {
            let Some(sent) = self.sent.remove(&id) else { continue };
            if sent.pictures.is_empty() {
                continue;
            }
            let Some(ChatItem::User { text, .. }) =
                number.checked_sub(self.store.first()).and_then(|i| self.store.items().get(i as usize))
            else {
                continue;
            };
            let thumbs = sent.pictures.iter().map(|(_, picture)| picture.read(cx).thumb()).collect();
            self.sent_thumbs.insert(number, (text.clone(), Thumbs(thumbs)));
        }
    }

    // ------------------------------------------------------------ the person

    /// A message, shown at once and sent whole (D291) — once its pictures
    /// are on the agent's host (D361).
    fn send(&mut self, outgoing: Outgoing, cx: &mut Context<Self>) {
        let Outgoing { shown, text, pictures } = outgoing;
        let id = self.store.send(shown);
        let subscriptions = pictures
            .iter()
            .map(|(_, picture)| cx.subscribe(picture, |this, _, _: &PictureEvent, cx| this.pictures_moved(cx)))
            .collect();
        let queued = matches!(self.state, Some(AgentState::Working | AgentState::Waiting))
            || shell::shell(cx)
                .read(cx)
                .session(key(self.host, self.session))
                .is_some_and(|info| !info.queued.is_empty());
        self.sent.insert(id, Sent { text, pictures, out: false, queued, _subscriptions: subscriptions });
        self.rebuild(cx);
        self.scroller.update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        self.submit(id, cx);
    }

    /// A picture moved on: a message whose pictures are all there now goes
    /// out, with those after it that waited for it, and the tiles show what
    /// they are.
    fn pictures_moved(&mut self, cx: &mut Context<Self>) {
        let waiting: Vec<u64> = self.sent.iter().filter(|(_, sent)| !sent.out).map(|(id, _)| *id).collect();
        for id in waiting {
            self.submit(id, cx);
        }
        self.rebuild(cx);
    }

    /// The message `id` to the agent, if its pictures are all on the host
    /// and every message sent before it has gone; refused with the reason of
    /// one that will not get there.
    fn submit(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(sent) = self.sent.get(&id).filter(|sent| !sent.out) else { return };
        // First in, first out (D429): a message typed after one whose
        // picture is still on its way would overtake it — into the daemon's
        // queue, or into a turn of its own — and the agent would read them
        // the other way round.
        if self.sent.range(..id).any(|(_, earlier)| !earlier.out) {
            return;
        }
        let mut attachments = Vec::new();
        let mut failed = None;
        for (at, picture) in &sent.pictures {
            match picture.read(cx).stage() {
                Stage::Ready(path) => attachments.push(Attachment { at: *at, path: path.clone() }),
                Stage::Failed(why) => {
                    failed = Some(why.clone());
                    break;
                }
                // On its way: the message goes when it is there.
                Stage::Preparing | Stage::Sending { .. } => return,
            }
        }
        let text = sent.text.clone();
        let queued = sent.queued;
        if let Some(sent) = self.sent.get_mut(&id) {
            sent.out = true;
        }
        if let Some(why) = failed {
            self.store.refused(id);
            self.refusals.push((id, why));
            self.rebuild(cx);
            return;
        }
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
            let queued = queued
                || shell.session(key(host, session)).is_some_and(|info| {
                    !info.queued.is_empty()
                        || info
                            .agent
                            .as_ref()
                            .is_some_and(|agent| matches!(agent.state, AgentState::Working | AgentState::Waiting))
                });
            let call = if queued {
                Call::Enqueue { session, incarnation, text, attachments }
            } else {
                Call::Submit { session, incarnation, text, attachments }
            };
            shell.request(host, call, move |_, result, cx| answered(&view, id, result, cx));
        });
    }

    /// A command of the composer's toolbar (D362), typed for the person as a
    /// message would be (D291) but with no bubble: the conversation shows it
    /// as a command once the agent took it. A refusal is said as any failed
    /// call is. The dialog Claude Code may answer `/model` and `/effort` with
    /// — the conversation in its prompt cache — is confirmed by the daemon
    /// before the next message goes in (D441): the person chose here, and
    /// the chat does not show it.
    fn command(&mut self, text: String, cx: &mut Context<Self>) {
        let (host, session) = (self.host, self.session);
        shell::later(cx, move |shell, _| {
            let Some(incarnation) = shell.session(key(host, session)).map(|info| info.incarnation) else { return };
            let call = Call::Submit { session, incarnation, text, attachments: Vec::new() };
            shell.request(host, call, move |shell, result, cx| {
                if let CallResult::Error(error) = result {
                    shell.fail(host, &error, cx);
                }
            });
        });
    }

    /// Send again: a message the agent did not take has Enter pressed on
    /// what its input holds first (D448); a refused one, or one that Enter
    /// did not take, goes as a new one, its pictures that failed on their
    /// way sent again.
    fn resend(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(again) = self.store.again(id) else { return };
        let Again::Anew(shown) = again else { return self.press_again(id, cx) };
        let sent = self.sent.remove(&id);
        self.forget(id, cx);
        let outgoing = match sent {
            Some(Sent { text, pictures, .. }) => {
                for (_, picture) in &pictures {
                    picture.update(cx, |picture, cx| picture.retry(cx));
                }
                Outgoing { shown, text, pictures }
            }
            None => Outgoing { text: shown.clone(), shown, pictures: Vec::new() },
        };
        self.send(outgoing, cx);
    }

    /// Enter on the agent's input for a message it did not take (D448): a
    /// `Submit` with no text, never queued — it is no message of its own —
    /// and answered as the message's own, its bubble on its way meanwhile.
    fn press_again(&mut self, id: u64, cx: &mut Context<Self>) {
        self.refusals.retain(|(refused, _)| *refused != id);
        self.rebuild(cx);
        let (host, session) = (self.host, self.session);
        let view = cx.entity().downgrade();
        shell::later(cx, move |shell, cx| {
            let Some(incarnation) = shell.session(key(host, session)).map(|info| info.incarnation) else {
                return;
            };
            if !shell.connected_to(host) {
                refuse(&view, id, &molf_proto::CallError::failed("not connected"), cx);
                return;
            }
            let call = Call::Submit { session, incarnation, text: String::new(), attachments: Vec::new() };
            shell.request(host, call, move |_, result, cx| answered(&view, id, result, cx));
        });
    }

    fn forget(&mut self, id: u64, cx: &mut Context<Self>) {
        self.sent.remove(&id);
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

    /// ⌘C (ctrl-c elsewhere) anywhere in the chat (D443): the text selected
    /// in the conversation. The composer's field has the keyboard most of
    /// the time, and its own copy would answer first and say nothing — so
    /// this is heard on the way down, before it. A selection in the field
    /// itself, while it has the keyboard, is the field's to copy; with
    /// nothing selected the key goes on to whatever it meant before.
    fn on_copy(&mut self, _: &Copy, window: &mut Window, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        if composer.field_focus(cx).is_focused(window) && composer.has_selection(cx) {
            return;
        }
        // Trimmed as the library's own copy trims it, so the same selection
        // copies the same wherever the keyboard is.
        let text = TextSelection::selected_text(window, cx).trim().to_string();
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.stop_propagation();
    }

    /// A press of the left button, in a message's row or (`None`) anywhere
    /// else in the window: until it is let go, the drag it may start reaches
    /// that message's text and nothing else — none at all from outside every
    /// row (D443). The press lets go whatever was selected before.
    fn press(&mut self, row: Option<Owner>, cx: &mut Context<Self>) {
        if self.pressed != Some(row) || self.held.is_some() {
            self.pressed = Some(row);
            self.held = None;
            cx.notify();
        }
    }

    /// The button let go, wherever. A selection it left keeps the other
    /// rows parked until the next press (D443): the window anchors a press
    /// beside the text — a header, a padding, a gap — in the text above,
    /// another message's, before the parking shows, and the selection is
    /// what lies between the press and the pointer; with the other rows
    /// back, their text the pointer went past outside the message would
    /// light up. Without a selection every row's text can be reached again.
    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.pressed.take() {
            self.held = TextSelection::has_selection(window, cx).then_some(row);
            cx.notify();
        }
    }

    /// The pointer moves over the chat: a selection held that is gone —
    /// its message scrolled away, a press elsewhere let it go — parks
    /// nothing any more, before a press here would find no text to anchor
    /// in (D443).
    fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.held.is_some() && !TextSelection::has_selection(window, cx) {
            self.held = None;
            cx.notify();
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
        let rows = self.rows(cx);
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

    fn rows(&self, cx: &App) -> Vec<Row> {
        let items = self.store.items();
        let activity = self.store.activity();
        let skip = items.len().saturating_sub(SHOWN);
        let mut rows = Vec::new();
        for entry in &activity.entries {
            let indices = match entry {
                Entry::Item(i) if *i >= skip => *i..*i + 1,
                Entry::Group(group) if group.items.end > skip => {
                    let open = self.opened_groups.contains(&group.number);
                    let current = group.current.filter(|_| self.working());
                    let label = match current.map(|i| &items[i]) {
                        Some(ChatItem::Tool { name, summary, .. }) => activity_step(name, summary),
                        _ => activity_summary(group),
                    };
                    rows.push(Row::Activity {
                        number: group.number,
                        label: label.into(),
                        failed: (group.failed > 0).then(|| t!("chat-activity-failed", count = group.failed).into()),
                        running: current.is_some(),
                        open,
                    });
                    if !open {
                        continue;
                    }
                    group.items.clone()
                }
                _ => continue,
            };
            for i in indices {
                let item = &items[i];
                let number = self.store.first() + i as u64;
                let opened = |kind: &str| self.opened.contains(&SharedString::from(format!("{kind}-{number}")));
                rows.push(match item {
                    ChatItem::User { text, images } => Row::User {
                        number,
                        text: text.clone().into(),
                        images: *images,
                        thumbs: self
                            .sent_thumbs
                            .get(&number)
                            .filter(|(said, thumbs)| said == text && thumbs.0.len() == *images as usize)
                            .map(|(_, thumbs)| thumbs.clone()),
                    },
                    ChatItem::Assistant { text } => Row::Assistant { number, text: text.clone().into() },
                    ChatItem::Thinking { text } => {
                        Row::Thinking { number, text: text.clone().into(), open: opened("thinking") }
                    }
                    ChatItem::Tool { id, name, summary, detail } => {
                        let id: SharedString = id.clone().into();
                        let result =
                            activity.result(items, id.as_ref()).map(|(text, error)| (text.to_string().into(), error));
                        Row::Tool {
                            number,
                            open: self.opened.contains(&id),
                            running: self.working() && matches!(entry, Entry::Group(group) if group.current == Some(i)),
                            result,
                            id,
                            name: name.clone().into(),
                            summary: summary.split_whitespace().collect::<Vec<_>>().join(" ").into(),
                            detail: detail.clone().into(),
                        }
                    }
                    // Drawn on its tool's row.
                    ChatItem::Result { .. } => continue,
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
                            Row::Note { number, note: *note, text: text.clone().into() }
                        }
                    },
                });
            }
        }
        rows.extend(self.store.pending().iter().map(|pending| Row::Pending {
            id: pending.id,
            text: pending.text.clone().into(),
            state: pending.state,
            why: self.refusals.iter().find(|(id, _)| *id == pending.id).map(|(_, why)| why.clone()),
            thumbs: self.sent.get(&pending.id).map_or_else(Thumbs::default, |sent| {
                Thumbs(sent.pictures.iter().map(|(_, picture)| picture.read(cx).thumb()).collect())
            }),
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

/// What the daemon answered to the message `id`: refused, queued behind
/// the agent's turn (D421) — the queue shows it from then — or in the
/// agent's input, where its wait to be taken begins (D448).
fn answered(view: &WeakEntity<ChatView>, id: u64, result: CallResult, cx: &mut App) {
    match result {
        CallResult::Error(error) => refuse(view, id, &error, cx),
        CallResult::Enqueued { .. } => {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.forget(id, cx));
            }
        }
        _ => {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    view.store.delivered(id, cx.background_executor().now());
                    view.watch_taking(cx);
                    view.rebuild(cx);
                });
            }
        }
    }
}

/// A message the daemon refused: said under its bubble, in place of what
/// was said of it before.
fn refuse(view: &WeakEntity<ChatView>, id: u64, error: &molf_proto::CallError, cx: &mut App) {
    let why: SharedString = crate::errors::describe(error).into();
    if let Some(view) = view.upgrade() {
        view.update(cx, |view, cx| {
            view.store.refused(id);
            view.refusals.retain(|(refused, _)| *refused != id);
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
        Row::Activity { number, label, failed, running, open } => {
            let number = *number;
            let target = view.clone();
            let accessible = match failed {
                Some(failed) => format!("{label} · {failed}"),
                None => label.to_string(),
            };
            let header = quiet_fold(("chat-activity", number as usize), accessible, *open, theme)
                .aria_expanded(*open)
                .when(*running, |el| {
                    el.child(
                        div()
                            .debug_selector(move || format!("chat-activity-spinner-{number}"))
                            .flex_none()
                            .child(Spinner::new().xsmall().color(theme.muted_foreground)),
                    )
                })
                .child(
                    div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label.clone()),
                )
                .when_some(failed.clone(), |el, failed| {
                    el.child(
                        div()
                            .flex_none()
                            .flex()
                            .gap(rems_from_px(4.))
                            .child("·")
                            .child(div().text_color(theme.danger).child(failed)),
                    )
                })
                .on_click(move |_, _, cx| {
                    if let Some(view) = target.upgrade() {
                        view.update(cx, |view, cx| {
                            if !view.opened_groups.remove(&number) {
                                view.opened_groups.insert(number);
                            }
                            view.rebuild(cx);
                        });
                    }
                });
            div().debug_selector(move || format!("chat-activity-{number}")).child(header).into_any_element()
        }
        Row::Loading => quiet(t!("chat-loading"), theme),
        Row::Empty => quiet(t!("chat-empty"), theme),
        Row::User { number, text, images, thumbs } => {
            user_row(*number, text, *images, thumbs.as_ref(), view, theme, cx)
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
        Row::Assistant { number, text } => answer_row(*number, text, view, cx),
        Row::Thinking { number, text, open } => {
            let key: SharedString = format!("thinking-{number}").into();
            let header = quiet_fold(("chat-thinking", *number as usize), t!("chat-thinking"), *open, theme)
                .child(div().text_color(theme.muted_foreground).italic().child(SharedString::from(t!("chat-thinking"))))
                .on_click(toggle(view, key));
            div()
                .flex()
                .flex_col()
                .gap(rems_from_px(4.))
                .child(header)
                .when(*open, |el| {
                    let number = *number;
                    el.child(
                        div()
                            .debug_selector(move || format!("chat-thought-{number}"))
                            .pl(rems_from_px(20.))
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(
                                TextView::markdown(("chat-thought", number as usize), text.clone()).selectable(true),
                            ),
                    )
                })
                .into_any_element()
        }
        Row::Tool { number, id, name, summary, detail, result, running, open } => {
            let tool = ToolRow { number: *number, id, name, summary, detail, result, running: *running, open: *open };
            tool_row(tool, view, theme)
        }
        Row::Note { number, note, text } => match note {
            NoteKind::Error => div()
                .flex()
                .gap(rems_from_px(6.))
                .items_start()
                .text_sm()
                .text_color(theme.danger)
                .child(gpui_kit::component::Icon::new(IconName::TriangleAlert).xsmall())
                .child(div().flex_1().min_w_0().child(selectable(
                    ("chat-error", *number as usize),
                    text.clone(),
                    theme,
                )))
                .into_any_element(),
            NoteKind::Interrupted => quiet(t!("chat-interrupted"), theme),
            NoteKind::Compacted => quiet(t!("chat-compacted"), theme),
            // Drawn as rows of their own (`rows`).
            _ => div().into_any_element(),
        },
        Row::Pending { id, text, state, why, thumbs } => {
            pending_row(PendingRow { id: *id, text, state: *state, why, thumbs }, view, theme)
        }
        Row::Ask(ask) => ask_card(ask, view, theme, cx),
    }
}

/// The person's message: its pictures over it, then its bubble on the right
/// with the "…" beside it; the bubble's text selects (D443) and a right
/// click on it opens the same menu.
fn user_row(
    number: u64,
    text: &SharedString,
    images: u32,
    thumbs: Option<&Thumbs>,
    view: &WeakEntity<ChatView>,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    // A picture of the conversation's is not sent to the window: a tile
    // says one was there, the text says where (`[Image #N]`) — unless this
    // window sent it, and still has it (D361).
    let tiles = match thumbs {
        Some(thumbs) => Some(sent_pictures(&format!("chat-sent-picture-{number}"), thumbs, theme)),
        None => (images > 0).then(|| {
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(rems_from_px(4.))
                .children((1..=images).map(|n| {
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
                .into_any_element()
        }),
    };
    let menu = MessageMenu::new(view, text.clone(), None, cx);
    let bubble_menu = menu.clone();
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
                    .w_full()
                    .flex()
                    .justify_end()
                    .items_start()
                    .gap(rems_from_px(4.))
                    .child(menu.button(number))
                    .child(
                        div()
                            .id(("chat-user", number as usize))
                            .debug_selector(move || format!("chat-user-{number}"))
                            .max_w(gpui_kit::relative(0.8))
                            .px(rems_from_px(12.))
                            .py(rems_from_px(8.))
                            .rounded(rems_from_px(12.))
                            .bg(theme.secondary)
                            .text_color(theme.secondary_foreground)
                            .child(selectable(("chat-user-text", number as usize), text.clone(), theme))
                            .context_menu(move |menu, _, _| bubble_menu.items(menu)),
                    ),
            )
        })
        .into_any_element()
}

/// The agent's answer: Markdown that selects across its blocks (D443), a
/// copy button in the corner of each code block, the "…" beside it and the
/// same menu on a right click. A link in it goes where one in the session's
/// terminal would (D449): an address to the browser, a Markdown file of the
/// session's host into the window's preview, any other scheme nowhere.
fn answer_row(number: u64, text: &SharedString, view: &WeakEntity<ChatView>, cx: &App) -> AnyElement {
    let menu = MessageMenu::new(view, text.clone(), Some(PasteKind::Markdown), cx);
    let answer_menu = menu.clone();
    let session = view.upgrade().map(|view| {
        let view = view.read(cx);
        key(view.host, view.session)
    });
    let answer = TextView::markdown(("chat-text", number as usize), text.clone())
        .selectable(true)
        .code_block_actions(move |block, _, _| code_copy(number, block.code()))
        .on_link_click(move |url, event, _, cx| {
            if let Some(session) = session
                && crate::gui::preview::follows(event)
            {
                crate::gui::preview::follow_link(session, None, url, cx);
            }
        });
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(rems_from_px(4.))
        .child(
            div()
                .id(("chat-assistant", number as usize))
                .debug_selector(move || format!("chat-assistant-{number}"))
                .flex_1()
                .min_w_0()
                .child(answer)
                .context_menu(move |menu, _, _| answer_menu.items(menu)),
        )
        .child(menu.button(number))
        .into_any_element()
}

/// What a message's menus offer — the "…" beside it (D405) and a right
/// click on it (D443): its text copied whole, or published through the
/// session's host, offered only while that host has a paste service
/// connected. An answer goes as Markdown, which it is.
#[derive(Clone)]
struct MessageMenu {
    text: SharedString,
    kind: Option<PasteKind>,
    /// The host it is published through, while that host can.
    publish: Option<HostId>,
}

impl MessageMenu {
    fn new(view: &WeakEntity<ChatView>, text: SharedString, kind: Option<PasteKind>, cx: &App) -> Self {
        let host = view.upgrade().map(|view| view.read(cx).host);
        let publish = host.filter(|host| shell::shell(cx).read(cx).paste_ready(*host));
        Self { text, kind, publish }
    }

    fn items(&self, menu: PopupMenu) -> PopupMenu {
        use gpui_kit::component::menu::PopupMenuItem;
        let copied = self.text.clone();
        let menu = menu.item(
            PopupMenuItem::new(t!("chat-menu-copy"))
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string()))),
        );
        let Some(host) = self.publish else { return menu };
        let (text, kind) = (self.text.clone(), self.kind);
        menu.item(PopupMenuItem::new(t!("chat-menu-publish")).on_click(move |_, _, cx| {
            let content = text.to_string();
            shell::later(cx, move |shell, _| {
                shell.publish(host, molf_proto::PasteSource::Text { content }, None, kind)
            });
        }))
    }

    /// The "…" beside the message.
    fn button(self, number: u64) -> AnyElement {
        use gpui_kit::component::menu::DropdownMenu as _;
        Button::new(ElementId::NamedInteger("chat-menu".into(), number))
            .debug_selector(move || format!("chat-menu-{number}"))
            .icon(IconName::Ellipsis)
            .ghost()
            .xsmall()
            .tooltip(t!("chat-menu"))
            .accessibility_label(t!("chat-menu"))
            .dropdown_menu(move |menu, _, _| self.items(menu))
            .into_any_element()
    }
}

/// Text the mouse selects and ⌘C copies (D443), in the look of what it is
/// inside of: the same layout a plain string child gets, so nothing moves.
fn selectable(id: impl Into<ElementId>, text: impl Into<SharedString>, theme: &Theme) -> SelectableText {
    SelectableText::new(id, text).selection_color(theme.selection)
}

/// The button in a code block's corner (D443): the code alone, without the
/// fences or the rest of the answer.
fn code_copy(number: u64, code: SharedString) -> impl IntoElement + use<> {
    let label = t!("chat-code-copy");
    div()
        .debug_selector(move || format!("chat-code-copy-{number}"))
        .child(Clipboard::new("chat-code-copy").value(code).tooltip(label.clone()).accessibility_label(label))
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
        Some(_) => div().into_any_element(),
    };
    let header = quiet_fold(("chat-tool", number as usize), name.clone(), open, theme)
        .debug_selector(move || format!("chat-tool-{number}"))
        .child(div().flex_none().child(name.clone()))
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
    let order = tool_order(number);
    let body = open.then(|| {
        let output = result.as_ref().map(|(text, error)| {
            let shown: String = text.lines().take(OUTPUT_LINES).collect::<Vec<_>>().join("\n");
            let cut = text.lines().count() > OUTPUT_LINES;
            div()
                .debug_selector(move || format!("chat-tool-output-{number}"))
                .px(rems_from_px(10.))
                .py(rems_from_px(6.))
                .rounded(rems_from_px(6.))
                .bg(theme.muted)
                .font_family(mono.clone())
                .text_xs()
                .text_color(if *error { theme.danger } else { theme.muted_foreground })
                // After the input, as it is drawn.
                .child(selectable(("chat-tool-output", number as usize), shown, theme).document_order(order + 1))
                .when(cut, |el| el.child("…"))
        });
        div()
            .pl(rems_from_px(20.))
            .flex()
            .flex_col()
            .gap(rems_from_px(4.))
            .when(!detail.is_empty(), |el| {
                el.child(lines(("chat-tool-input", number as usize).into(), order, detail, theme))
            })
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
            .child(selectable(("chat-notice-detail", number as usize), detail.clone(), theme))
    });
    div().flex().flex_col().gap(rems_from_px(4.)).child(line).children(body).into_any_element()
}

/// A command's output: its first line, muted and monospaced; longer, a
/// chevron opens the rest. Folded, the line is the button that opens it;
/// open, the text is there to be read and selected (D443), and only the
/// chevron folds it — a click to place a selection must not close it.
fn output_row(number: u64, text: &SharedString, open: bool, view: &WeakEntity<ChatView>, theme: &Theme) -> AnyElement {
    let muted = look::notice_fg(theme);
    let first = text.lines().next().unwrap_or_default().to_string();
    let longer = text.lines().nth(1).is_some();
    let hover = theme.secondary_hover;
    let shown: SharedString = if open || !longer { text.clone() } else { first.into() };
    let key: SharedString = format!("output-{number}").into();
    let chevron = Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall().flex_none();
    let row = div()
        .id(("chat-output", number as usize))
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
        .child(div().flex_1().min_w_0().when(!open, |el| el.overflow_hidden().text_ellipsis()).child(selectable(
            ("chat-output-text", number as usize),
            shown.clone(),
            theme,
        )));
    match (longer, open) {
        (false, _) => row.into_any_element(),
        (true, false) => row
            .role(Role::Button)
            .aria_label(shown)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(chevron)
            .on_click(toggle(view, key))
            .into_any_element(),
        (true, true) => row
            .child(
                control_with_id(("chat-output-fold", number as usize), Role::Button, shown)
                    .flex_none()
                    .cursor_pointer()
                    .rounded(rems_from_px(look::HOVER_RADIUS))
                    .hover(move |s| s.bg(hover))
                    .child(chevron)
                    .on_click(toggle(view, key)),
            )
            .into_any_element(),
    }
}

/// The pictures of a message sent from this window, over its bubble: each
/// its small copy, as the composer's tile showed it (D361).
fn sent_pictures(id: &str, thumbs: &Thumbs, theme: &Theme) -> AnyElement {
    let id: SharedString = id.to_string().into();
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(rems_from_px(6.))
        .children(thumbs.0.iter().enumerate().map(|(n, thumb)| {
            let selector = format!("{id}-{}", n + 1);
            let picture: AnyElement = match thumb {
                Some(thumb) => img(thumb.clone()).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::default().path("icons/image.svg").small().text_color(theme.muted_foreground))
                    .into_any_element(),
            };
            div()
                .debug_selector(move || selector.clone())
                .size(rems_from_px(look::SENT_PICTURE))
                .rounded(rems_from_px(look::PICTURE_RADIUS))
                .overflow_hidden()
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .child(picture)
        }))
        .into_any_element()
}

/// What a pending row is drawn from.
struct PendingRow<'a> {
    id: u64,
    text: &'a SharedString,
    state: Sending,
    why: &'a Option<SharedString>,
    thumbs: &'a Thumbs,
}

/// A message of ours the conversation does not show yet: dimmed while on
/// its way, with the reason and the way out when refused or not taken by
/// the agent (D448); its pictures over it.
fn pending_row(pending: PendingRow, view: &WeakEntity<ChatView>, theme: &Theme) -> AnyElement {
    let PendingRow { id, text, state, why, thumbs } = pending;
    // Stopped on its way: nothing more happens to it unless the person
    // sends it again — or, not taken, the agent writes it down after all.
    let stuck = matches!(state, Sending::Refused | Sending::NotTaken);
    let tint = if state == Sending::Refused { theme.danger } else { theme.warning };
    let pictures = (!thumbs.0.is_empty()).then(|| {
        div().opacity(if stuck { 1.0 } else { 0.6 }).child(sent_pictures(
            &format!("chat-pending-picture-{id}"),
            thumbs,
            theme,
        ))
    });
    let status = match state {
        Sending::Out => t!("chat-sending"),
        Sending::Delivered => t!("chat-delivered"),
        Sending::NotTaken => t!("chat-not-taken"),
        Sending::Refused => t!("chat-not-sent"),
    };
    let (retry, dismiss) = (view.clone(), view.clone());
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_end()
        .gap(rems_from_px(4.))
        .children(pictures)
        .child(
            div()
                .debug_selector(move || format!("chat-pending-{id}"))
                .max_w(gpui_kit::relative(0.8))
                .px(rems_from_px(12.))
                .py(rems_from_px(8.))
                .rounded(rems_from_px(12.))
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
                .opacity(if stuck { 1.0 } else { 0.6 })
                .when(stuck, |el| el.border_1().border_color(tint))
                .child(selectable(("chat-pending-text", id as usize), text.clone(), theme)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(rems_from_px(6.))
                .text_xs()
                .text_color(if stuck { tint } else { theme.muted_foreground })
                .when(!stuck, |el| el.child(Spinner::new().xsmall().color(theme.muted_foreground)))
                .child(SharedString::from(status))
                .children(why.clone())
                .when(stuck, |el| {
                    el.child(
                        Button::new(("chat-retry", id as usize))
                            .debug_selector(move || format!("chat-retry-{id}"))
                            .label(t!("chat-retry"))
                            .ghost()
                            .xsmall()
                            .on_click(move |_, _, cx| {
                                if let Some(view) = retry.upgrade() {
                                    view.update(cx, |view, cx| view.resend(id, cx));
                                }
                            }),
                    )
                    .child(
                        Button::new(("chat-dismiss", id as usize))
                            .debug_selector(move || format!("chat-dismiss-{id}"))
                            .label(t!("chat-dismiss"))
                            .ghost()
                            .xsmall()
                            .on_click(move |_, _, cx| {
                                if let Some(view) = dismiss.upgrade() {
                                    view.update(cx, |view, cx| view.forget(id, cx));
                                }
                            }),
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
        .when(!ask.detail.is_empty(), |card| card.child(lines("chat-ask-input".into(), 0, &ask.detail, theme)))
        .child(answers)
        .into_any_element()
}

/// A tool's input line by line: removed and added lines tinted. For the
/// window's selection it is one piece of text, `order` its place (D443): a
/// piece a line made every line a participant the selection walks again as
/// each of them is painted, and an Edit has up to a hundred and twenty — a
/// frame of a long chat cost near three times what it did before. The
/// piece has one colour, a diff has three: its glyphs are transparent, and
/// the lines the eye reads are drawn over it, in the same font and line
/// height, so its highlight shows under them.
fn lines(id: ElementId, order: u64, lines: &[ChatLine], theme: &Theme) -> impl IntoElement + use<> {
    let colour = |mark: LineMark| -> (Hsla, Hsla) {
        match mark {
            LineMark::Added => (theme.success, theme.success.opacity(0.10)),
            LineMark::Removed => (theme.danger, theme.danger.opacity(0.10)),
            LineMark::Context => (theme.muted_foreground, gpui_kit::transparent_black()),
        }
    };
    let shown = |line: &ChatLine| {
        // A mark, not words: the same glyphs a diff has in any language.
        let sign = match line.mark {
            LineMark::Added => "+ ",
            LineMark::Removed => "- ",
            LineMark::Context => "  ",
        };
        format!("{sign}{}", line.text)
    };
    let text = lines.iter().map(shown).collect::<Vec<_>>().join("\n");
    let unseen = gpui_kit::TextStyleRefinement { color: Some(gpui_kit::transparent_black()), ..Default::default() };
    let pad = rems_from_px(4.);
    div()
        .relative()
        .py(pad)
        .rounded(rems_from_px(6.))
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .overflow_hidden()
        .child(
            div()
                .px(rems_from_px(10.))
                .whitespace_nowrap()
                .child(selectable(id, text, theme).document_order(order).text_style(unseen)),
        )
        .child(div().absolute().top(pad).left_0().right_0().children(lines.iter().map(|line| {
            let (fg, bg) = colour(line.mark);
            div().px(rems_from_px(10.)).text_color(fg).bg(bg).whitespace_nowrap().child(shown(line))
        })))
}

/// Complete localized clauses, joined as a list; tool data never supplies grammar.
fn activity_summary(group: &ActivityGroup) -> String {
    let clauses: Vec<String> = ToolKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let count = group.count(kind);
            if count == 0 {
                return None;
            }
            Some(match kind {
                ToolKind::Commands => t!("chat-activity-commands", count = count),
                ToolKind::Reads => t!("chat-activity-reads", count = count),
                ToolKind::Edits => t!("chat-activity-edits", count = count),
                ToolKind::Searches => t!("chat-activity-searches", count = count),
                ToolKind::Agents => t!("chat-activity-agents", count = count),
                ToolKind::Web => t!("chat-activity-web", count = count),
                ToolKind::Other => t!("chat-activity-tools", count = count),
            })
        })
        .collect();
    if clauses.is_empty() { t!("chat-thinking") } else { clauses.join(", ") }
}

fn activity_step(name: &str, summary: &str) -> String {
    let step = summary.split_whitespace().collect::<Vec<_>>().join(" ");
    let step = if step.is_empty() { name } else { &step };
    match ToolKind::of(name) {
        ToolKind::Commands => t!("chat-activity-running", step = step),
        ToolKind::Reads => t!("chat-activity-reading", step = step),
        ToolKind::Edits => t!("chat-activity-editing", step = step),
        ToolKind::Searches => t!("chat-activity-searching", step = step),
        ToolKind::Agents => t!("chat-activity-delegating", step = step),
        ToolKind::Web => t!("chat-activity-browsing", step = step),
        ToolKind::Other => t!("chat-activity-using", name = name, step = step),
    }
}

fn quiet_fold(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    open: bool,
    theme: &Theme,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    fold(id, label, open, theme)
        .aria_expanded(open)
        .bg(gpui_kit::transparent_black())
        .min_h(rems_from_px(22.))
        .text_xs()
        .text_color(theme.muted_foreground)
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
    move |event, window, cx| {
        // A press clears every selection before it, so one there now was
        // made by this press: a drag across the text, not a click (D443).
        // But the window's selection begins at any move of the pointer, and
        // a click drifts a pixel or two between press and release: only a
        // press that went further is a drag.
        if dragged(event) && TextSelection::has_selection(window, cx) {
            return;
        }
        if let Some(view) = view.upgrade() {
            view.update(cx, |view, cx| view.toggle(key.clone(), cx));
        }
    }
}

/// Whether the pointer went further than a click drifts between press and
/// release: the distance GPUI starts a drag at.
fn dragged(event: &gpui_kit::ClickEvent) -> bool {
    match event {
        gpui_kit::ClickEvent::Mouse(click) => (click.up.position - click.down.position).magnitude() > 2.,
        _ => false,
    }
}

/// The row of the message `owner`, whose text a drag reaches only from
/// inside it (D443). The window has one selection, ordered by a number each
/// piece of text reports (`tool_order`): Markdown answers take theirs from
/// the order they are painted in, which plain text cannot reach, so a drag
/// from one message into another would take in pieces that are not between
/// them, and leave out some that are. One message at a time is never wrong.
/// A press in a row says so to the view; until the button is let go, every
/// other row's text is `parked` — in a selection scope the window never
/// makes its own (GPUI Kit's root makes the plain one, or an open dialog's,
/// the window's on every frame) — so the pointer cannot reach it. The row
/// is as wide as the list and holds half the gap to each neighbour, so a
/// press anywhere between two messages is in one of them; a press outside
/// every row parks them all.
///
/// The parking shows from the next frame, and the window anchors the press
/// in the one before: beside the text — a header, a padding, a gap — the
/// anchor is the nearest text above, maybe another message's. Plain text
/// and Markdown alike select what lies between the press and the pointer,
/// and only this message's text can be reached: during the drag by the
/// parking, after it because the parking stays while its selection does
/// (`ChatView::release`).
fn one_message(
    row: gpui_kit::Div,
    owner: Owner,
    parked: Option<TextSelectionScopeId>,
    view: &WeakEntity<ChatView>,
) -> AnyElement {
    let view = view.clone();
    row.capture_any_mouse_down(move |event, _, cx| {
        if event.button == MouseButton::Left
            && let Some(view) = view.upgrade()
        {
            view.update(cx, |view, cx| view.press(Some(owner), cx));
        }
    })
    .text_selection_scope(parked.unwrap_or_default())
    .into_any_element()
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
        let (reach, parked) = (self.pressed.or(self.held), self.parked);
        let view = cx.entity().downgrade();
        let list_theme = theme.clone();
        let count = rows.len();
        let list =
            MessageScroller::new(("chat-list", self.session.0 as usize), self.scroller.clone(), move |ix, _, cx| {
                let found = rows.get(ix);
                let content = match found {
                    Some(found) => row(found, &view, &list_theme, cx),
                    None => div().into_any_element(),
                };
                // A reading column, as wide as text reads well and no wider,
                // in a row as wide as the list: the margins beside it and
                // half the gap to each neighbour are the message's own
                // (`one_message`).
                let compact = matches!(found, Some(Row::Tool { .. } | Row::Thinking { .. }));
                let after = matches!(rows.get(ix + 1), Some(Row::Tool { .. } | Row::Thinking { .. }));
                let row = div()
                    .w_full()
                    .px(rems_from_px(12.))
                    .pt(rems_from_px(if compact {
                        1.
                    } else if ix > 0 {
                        GAP / 2.
                    } else {
                        0.
                    }))
                    .pb(rems_from_px(if after {
                        1.
                    } else if ix + 1 < count {
                        GAP / 2.
                    } else {
                        GAP
                    }))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(rems_from_px(COLUMN))
                            .min_w_0()
                            .when(compact, |el| el.pl(rems_from_px(20.)))
                            .child(content),
                    );
                match found.and_then(Row::owner) {
                    Some(owner) => {
                        let scope = reach.filter(|reach| *reach != Some(owner)).map(|_| parked);
                        one_message(row, owner, scope, &view)
                    }
                    None => row.into_any_element(),
                }
            })
            // The row draws the list's inset and the gap itself.
            .with_row_style(gpui_kit::StyleRefinement::default().px(gpui_kit::px(0.)).pb(gpui_kit::px(0.)))
            .with_jump_button_label(t!("chat-jump-to-latest"))
            .with_bottom_fade(theme.background);
        let status = match state {
            Some(AgentState::Working) => Some((t!("chat-working"), true)),
            Some(AgentState::Waiting) => Some((t!("chat-waiting"), false)),
            _ => None,
        };
        // In the reading column, as the composer under it is: on a wide
        // window the line stood at the window's edges, its Stop far from
        // the field it stops (flof).
        let status = status.map(|(text, working)| {
            div().flex_none().w_full().flex().justify_center().px(rems_from_px(12.)).child(
                div()
                    .debug_selector(|| "chat-status".to_string())
                    .w_full()
                    .max_w(rems_from_px(COLUMN))
                    .px(rems_from_px(8.))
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
                    }),
            )
        });
        div()
            .id(("chat", self.session.0 as usize))
            .debug_selector(|| "chat".to_string())
            .key_context("Chat")
            .capture_action(cx.listener(Self::on_copy))
            // A press anywhere but in a message's row — the list's own edge,
            // the composer, another pane — parks every message until it is
            // let go: a drag from there selects nothing (D443). A row's own
            // listener, inside this one, names its message after it.
            .capture_any_mouse_down(cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left {
                    this.press(None, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left {
                    this.press(None, cx);
                }
            }))
            // On the way down, inside or out: a button inside the chat that
            // takes the click must not leave its press in force.
            .capture_any_mouse_up(cx.listener(|this, event: &gpui_kit::MouseUpEvent, window, cx| {
                if event.button == MouseButton::Left {
                    this.release(window, cx);
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, window, cx| this.release(window, cx)))
            .on_mouse_move(cx.listener(|this, _: &gpui_kit::MouseMoveEvent, window, cx| this.moved(window, cx)))
            // Files dropped anywhere on the chat go to its composer (D361).
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let paths = paths.paths().to_vec();
                this.composer.update(cx, |composer, cx| composer.attach_files(paths, window, cx));
            }))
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
                    .child(
                        div()
                            .debug_selector(|| "chat-composer-column".to_string())
                            .w_full()
                            .max_w(rems_from_px(COLUMN))
                            .child(self.composer.clone()),
                    ),
            )
    }
}
