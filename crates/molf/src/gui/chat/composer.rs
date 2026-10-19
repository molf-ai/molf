//! The chat's composer (D363): one rounded box with the text and, inside
//! its bottom edge, what the message goes out with — the model, the effort,
//! the rest of the agent's commands under "…" — and the send button. The
//! terminal's field (`compose`) stays as plain as it was: under a terminal
//! the agent's own input box is one look away.
//!
//! Text goes out as it did (D291): Enter sends it whole, Shift+Enter starts a
//! new line, Esc in an empty box stops the agent. While dictating, Enter
//! stops the recording and Esc cancels it; neither sends the draft (D429). The model and the effort go
//! out the same way, as the commands Claude Code takes for them — `/model
//! sonnet`, `/effort high` — typed for the person (D362). A turn is not
//! changed part-way through: a choice made while the agent works or waits is
//! held, shown as "now → next", and sent when the turn ends — and after the
//! messages of the daemon's queue (D421), which go in at that very moment:
//! a command typed into the agent in the same instant as one of them could
//! join it (D440).
//!
//! Pictures go with a message as Claude Code's own input box takes them
//! (D361): pasted (⌘V), dropped on the chat or picked with the paperclip,
//! each is a tile above the text — its picture, `Image #N`, a ✕ — and an
//! `[Image #N]` in the text where the cursor was, one atomic token that
//! goes as a whole. A picture is on its way to the agent's host from the
//! moment it is attached (`pictures`); what is sent is the text with each
//! token's picture pasted where it stands (D365).

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonRounded, ButtonVariants as _},
    input::{Enter, Escape, InlineToken, InputEvent, InputToken, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    spinner::Spinner,
};
use gpui_kit::{
    Anchor, App, ClickEvent, ClipboardEntry, ClipboardItem, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, ObjectFit, SharedString, Subscription, Window, div, img, prelude::*,
};
use molf_core::chat::models::{self, AUTO_EFFORT, DEFAULT_MODEL, EFFORTS, MODELS};
use molf_proto::{AgentState, Call, ChatLive, SessionId, UPLOAD_MAX, WirePath};

use super::pictures::{self, Picture, PictureEvent, Stage};
use crate::{
    gui::{look, scale::rems_from_px, shell, table::HostId},
    t,
};

/// A message as the composer hands it over (D361).
#[derive(Clone)]
pub struct Outgoing {
    /// What its bubble says: the text, each picture its `[Image #N]`.
    pub shown: String,
    /// What is typed into the agent: the text without the tokens.
    pub text: String,
    /// Each picture, and the byte of `text` it is pasted before.
    pub pictures: Vec<(u32, Entity<Picture>)>,
}

/// What the composer asks of the chat it is in.
pub enum ComposerEvent {
    /// The person sent this; the box is empty again.
    Send(Outgoing),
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

/// At its prompt, and no queued message about to go in (D440): a command
/// typed now goes in alone.
fn free(state: Option<AgentState>, queued: bool) -> bool {
    ready(state) && !queued
}

pub struct ChatComposer {
    host: HostId,
    session: SessionId,
    input: Entity<TextareaState>,
    /// The pictures of this draft, in the order attached — those whose
    /// token the person deleted too, which an undo brings back. A tile is
    /// drawn for each whose token is in the text (`shown`).
    pictures: Vec<Entity<Picture>>,
    picture_subscriptions: Vec<Subscription>,
    /// What the agent says it runs at.
    model: Option<String>,
    model_name: Option<String>,
    effort: Option<String>,
    transcript: Option<WirePath>,
    state: Option<AgentState>,
    /// The daemon's queue has a message for the agent's next turn that will
    /// go in by itself — not one that failed and waits for the person.
    queued: bool,
    focus_prepared: bool,
    focus_events: Option<(gpui_kit::AnyWindowHandle, [Subscription; 2])>,
    pub(crate) model_choice: Choice,
    pub(crate) effort_choice: Choice,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ComposerEvent> for ChatComposer {}

impl ChatComposer {
    pub fn new(host: HostId, session: SessionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, look::COMPOSER_LINES)
                .submit_on_enter(true)
                .placeholder(t!("chat-placeholder"))
        });
        let subscription = cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| match event {
            // The send button follows the text.
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        let observe = cx.observe(&shell::shell(cx), |_, _, cx| cx.notify());
        Self {
            host,
            session,
            input,
            pictures: Vec::new(),
            picture_subscriptions: Vec::new(),
            model: None,
            model_name: None,
            effort: None,
            transcript: None,
            state: None,
            queued: false,
            focus_prepared: false,
            focus_events: None,
            model_choice: Choice::default(),
            effort_choice: Choice::default(),
            _subscriptions: vec![subscription, observe],
        }
    }

    /// The text and its pictures as they stand, sent if there is anything.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Enter stops this field's own dictation (D429), and waits while its
        // text is on the way. Another editor's is none of this draft's
        // business: a terminal's Enter goes to its program all the same.
        if self.dictation_here(cx) {
            shell::later(cx, |shell, cx| shell.stop_dictation(cx));
            return;
        }
        let Some(outgoing) = self.outgoing(cx) else { return };
        self.input.update(cx, |state, cx| state.set_value("", window, cx));
        self.pictures.clear();
        self.picture_subscriptions.clear();
        cx.emit(ComposerEvent::Send(outgoing));
        cx.notify();
    }

    pub fn hidden(&mut self) {
        // Removing the field from the focus tree need not deliver a blur.
        self.focus_prepared = false;
    }

    fn prepare_dictation(&mut self, cx: &mut Context<Self>) {
        if self.focus_prepared {
            return;
        }
        self.focus_prepared = true;
        let host = self.host;
        shell::later(cx, move |shell, _| {
            if shell.voice_on(host) {
                shell.request(host, Call::PrepareTranscribe, |_, _, _| {});
            }
        });
    }

    pub fn insert_dictated(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.replace(text.to_owned(), window, cx));
        cx.notify();
    }

    fn dictate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = crate::gui::table::key(self.host, self.session);
        let Some(incarnation) = shell::shell(cx).read(cx).session(session).map(|info| info.incarnation) else {
            return;
        };
        let target = crate::gui::voice::Target {
            session,
            incarnation,
            destination: crate::gui::voice::Destination::Composer(cx.weak_entity()),
        };
        self.field_focus(cx).focus(window, cx);
        shell::later(cx, move |shell, cx| shell.toggle_dictation(target, cx));
    }

    /// Whether the dictation going on, if any, is for this field.
    fn dictation_here(&self, cx: &Context<Self>) -> bool {
        let me = cx.entity_id();
        shell::shell(cx).read(cx).dictation().is_some_and(|d| d.is_for(me))
    }

    fn microphone(&self, cx: &Context<Self>) -> Button {
        let shell = shell::shell(cx).read(cx);
        let dictation = shell.dictation();
        let phase = dictation.map(|d| d.phase);
        let recording = phase == Some(crate::gui::voice::Phase::Recording);
        let transcribing = phase == Some(crate::gui::voice::Phase::Transcribing);
        // In colour only where the text will go (V5). Elsewhere the button
        // still stops the one recording there is (V2), and says where that
        // recording's text goes.
        let here = self.dictation_here(cx);
        let to_terminal =
            dictation.is_some_and(|d| matches!(d.target.destination, crate::gui::voice::Destination::Terminal(_)));
        let enabled = shell.voice_on(self.host);
        let label = if recording && to_terminal {
            t!("voice-stop")
        } else if recording {
            t!("chat-dictation-stop")
        } else if transcribing {
            t!("voice-transcribing")
        } else if !shell.connected_to(self.host) {
            shell.daemon_away(self.host)
        } else if !enabled {
            t!("chat-dictation-off")
        } else {
            t!("chat-dictate")
        };
        Button::new("chat-mic")
            .debug_selector(|| "chat-mic".into())
            .icon(crate::gui::assets::Glyph::Mic)
            .ghost()
            .xsmall()
            .w(rems_from_px(look::SEND_SIZE))
            .h(rems_from_px(look::SEND_SIZE))
            .when(recording && here, |button| button.bg(cx.theme().danger.opacity(0.18)).text_color(cx.theme().danger))
            .when(transcribing && here, |button| button.text_color(cx.theme().primary))
            .disabled(transcribing || (!enabled && !recording))
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(|this, _, window, cx| this.dictate(window, cx)))
    }

    fn queue(&self, cx: &Context<Self>) -> Option<gpui_kit::Div> {
        let session = crate::gui::table::key(self.host, self.session);
        let shell = shell::shell(cx).read(cx);
        let queued = &shell.session(session)?.queued;
        if queued.is_empty() {
            return None;
        }
        let theme = cx.theme();
        Some(div().debug_selector(|| "chat-queue".into()).flex().flex_wrap().gap(rems_from_px(4.)).children(
            queued.iter().map(|message| {
                let (host, session, id) = (self.host, self.session, message.id);
                let label = if message.delivery_failed { t!("chat-queue-failed") } else { t!("chat-queued") };
                div()
                    .id(("chat-queued", id))
                    .debug_selector(move || format!("chat-queued-{id}"))
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(theme.muted)
                    .pl(rems_from_px(8.))
                    .text_xs()
                    .text_color(if message.delivery_failed { theme.danger } else { theme.muted_foreground })
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    })
                    .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(
                        if message.preview.is_empty() { t!("chat-queued-attachment") } else { message.preview.clone() },
                    ))
                    .child(
                        Button::new(("chat-dequeue", id))
                            .debug_selector(move || format!("chat-dequeue-{id}"))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .accessibility_label(t!("chat-dequeue"))
                            .tooltip(t!("chat-dequeue"))
                            .on_click(move |_, _, cx| {
                                shell::later(cx, move |shell, cx| {
                                    shell.call(host, Call::Dequeue { session, id }, cx);
                                })
                            }),
                    )
            }),
        ))
    }

    /// The message as it would go now: each token whose picture this draft
    /// has taken out of the text and noted where it stood; a token whose
    /// picture is gone is left as its words.
    fn outgoing(&self, cx: &App) -> Option<Outgoing> {
        let content = self.input.read(cx).content();
        let whole = content.text().as_ref();
        // Trailing line breaks are the Enter the person meant, not text.
        let shown = whole.trim_end_matches(['\n', '\r']);
        if shown.trim().is_empty() {
            return None;
        }
        let mut text = String::new();
        let mut pictures = Vec::new();
        let mut from = 0;
        for span in content.tokens() {
            let range = span.range();
            let Some(picture) = self.picture_of(span.token().id(), cx) else { continue };
            if range.start < from || range.end > shown.len() {
                continue;
            }
            text.push_str(&shown[from..range.start]);
            pictures.push((text.len() as u32, picture));
            from = range.end;
        }
        text.push_str(&shown[from..]);
        // A space typed after the last picture is no part of the message.
        let end = text.trim_end().len();
        text.truncate(end);
        for (at, _) in &mut pictures {
            *at = (*at).min(end as u32);
        }
        Some(Outgoing { shown: shown.to_string(), text, pictures })
    }

    fn picture_of(&self, token: &str, cx: &App) -> Option<Entity<Picture>> {
        self.pictures.iter().find(|picture| picture.read(cx).token() == token).cloned()
    }

    /// The pictures whose tokens are in the text, in the text's order.
    fn shown(&self, cx: &App) -> Vec<Entity<Picture>> {
        let mut shown: Vec<Entity<Picture>> = Vec::new();
        for span in self.input.read(cx).tokens() {
            if let Some(picture) = self.picture_of(span.token().id(), cx)
                && !shown.contains(&picture)
            {
                shown.push(picture);
            }
        }
        shown
    }

    // ------------------------------------------------------------ pictures

    /// A picture of `bytes` into the draft: a tile above the text, its
    /// token at the cursor, and on its way to the agent's host at once.
    pub fn attach(&mut self, name: String, bytes: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        if !pictures::is_picture(&bytes) {
            return say(t!("chat-picture-unreadable"), cx);
        }
        if bytes.len() as u64 > UPLOAD_MAX {
            return say(t!("chat-picture-too-large", megabytes = (UPLOAD_MAX >> 20).to_string()), cx);
        }
        if self.shown(cx).len() >= pictures::MOST {
            return say(t!("chat-picture-too-many", most = pictures::MOST), cx);
        }
        // Numbered from one in each draft; one deleted keeps its number for
        // an undo to bring back.
        let number = self.pictures.iter().map(|picture| picture.read(cx).number).max().unwrap_or(0) + 1;
        let (host, session) = (self.host, self.session);
        let picture = cx.new(|cx| Picture::new(host, session, number, name, bytes, cx));
        self.picture_subscriptions.push(cx.subscribe(&picture, |_, _, _: &PictureEvent, cx| cx.notify()));
        // Claude Code's own notation for a picture in a message: the
        // agent's syntax, as in its input box, not a label of ours.
        let token = InlineToken::new(picture.read(cx).token(), format!("[Image #{number}]"))
            .with_label(t!("chat-picture", number = number.to_string()));
        self.pictures.push(picture);
        self.input.update(cx, |state, cx| {
            if let Err(error) = state.replace_with_token(token, window, cx) {
                tracing::warn!("a picture's token not put in: {error}");
            }
            state.insert(" ", window, cx);
        });
        // A picture dropped or picked: the words to go with it are next.
        let field = self.field_focus(cx);
        window.focus(&field, cx);
        cx.notify();
    }

    /// What a paste holds: pictures, or files that are pictures, are
    /// attached and the paste is taken; anything else is text for the box.
    fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut taken = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let name = format!("clipboard.{}", image.format.extension());
                    self.attach(name, image.bytes.clone(), window, cx);
                    taken = true;
                }
                // Files copied in the Finder: taken when one of them is
                // named as a picture; a copied source file still pastes its
                // name, as it did.
                ClipboardEntry::ExternalPaths(paths)
                    if paths.paths().iter().any(|path| pictures::named_as_picture(path)) =>
                {
                    self.attach_files(paths.paths().to_vec(), window, cx);
                    taken = true;
                }
                _ => {}
            }
        }
        taken
    }

    /// Files dropped or picked: each read off the main thread and, if it is
    /// a picture, attached.
    pub fn attach_files(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let read = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .map(|path| {
                    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    // Its size first: a film dropped by mistake is not read.
                    let bytes = match std::fs::metadata(&path) {
                        Ok(meta) if meta.len() > UPLOAD_MAX => Err(Refusal::TooLarge),
                        Ok(_) => std::fs::read(&path).map_err(|_| Refusal::Unreadable),
                        Err(_) => Err(Refusal::Unreadable),
                    };
                    (name, bytes)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let files = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                for (name, bytes) in files {
                    match bytes {
                        Ok(bytes) => this.attach(name, bytes, window, cx),
                        Err(Refusal::TooLarge) => {
                            say(t!("chat-picture-too-large", megabytes = (UPLOAD_MAX >> 20).to_string()), cx);
                        }
                        Err(Refusal::Unreadable) => say(t!("chat-picture-unreadable"), cx),
                    }
                }
            });
        })
        .detach();
    }

    /// The system's file panel, for pictures to attach.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("chat-attach").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.attach_files(paths, window, cx));
        })
        .detach();
    }

    /// A tile's ✕: its token out of the text, and the picture out of the
    /// draft.
    fn remove(&mut self, picture: &Entity<Picture>, window: &mut Window, cx: &mut Context<Self>) {
        let token = picture.read(cx).token();
        self.input.update(cx, |state, cx| {
            let found = state.tokens().iter().find(|span| *span.token().id() == token).map(|span| span.range());
            if let Some(mut range) = found {
                // The space put in after it goes with it.
                if state.value()[range.end..].starts_with(' ') {
                    range.end += 1;
                }
                state.set_selected_range(range, cx);
                state.replace("", window, cx);
            }
        });
        if let Some(index) = self.pictures.iter().position(|kept| kept == picture) {
            self.pictures.remove(index);
            drop(self.picture_subscriptions.remove(index));
        }
        // Back to writing, wherever the click left the keyboard.
        let field = self.field_focus(cx);
        window.focus(&field, cx);
        cx.notify();
    }

    pub fn field_focus(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }

    /// Text selected in the field itself: what ⌘C copies while the field
    /// has the keyboard, before anything selected in the conversation
    /// (D443).
    pub fn has_selection(&self, cx: &App) -> bool {
        self.input.read(cx).is_copyable()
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

    /// Where the agent stands, from its session: a turn begun or ended,
    /// whether a queued message goes in next, and the choices held for
    /// their end sent once neither stands in the way.
    pub fn set_state(&mut self, state: Option<AgentState>, queued: bool, cx: &mut Context<Self>) {
        if self.state == state && self.queued == queued {
            return;
        }
        if self.state != state {
            self.model_choice.turned(busy(state));
            self.effort_choice.turned(busy(state));
        }
        self.state = state;
        self.queued = queued;
        if free(state, queued) {
            if let Some(alias) = self.model_choice.held.take() {
                self.send_model(alias, cx);
            }
            if let Some(level) = self.effort_choice.held.take() {
                self.send_effort(level, cx);
            }
        }
        cx.notify();
    }

    /// A model from the menu: now, or when the turn and the queue are done.
    pub fn pick_model(&mut self, alias: String, cx: &mut Context<Self>) {
        if free(self.state, self.queued) {
            self.model_choice.held = None;
            self.send_model(alias, cx);
        } else {
            self.model_choice.held = Some(alias);
        }
        cx.notify();
    }

    /// An effort from the menu: now, or when the turn and the queue are done.
    pub fn pick_effort(&mut self, level: String, cx: &mut Context<Self>) {
        if free(self.state, self.queued) {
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
        // Its own dictation is thrown away, recording or on its way (D429);
        // another editor's only while the microphone is open, as from every
        // terminal (V5). Text already on its way to a terminal is not this
        // field's to drop, and Esc is the agent's interrupt then.
        let discard =
            shell::shell(cx).read(cx).dictation().is_some_and(|d| d.is_recording()) || self.dictation_here(cx);
        if discard {
            shell::later(cx, |shell, cx| shell.cancel_dictation(cx));
        } else if self.is_empty(cx) {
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
        let at_prompt = free(self.state, self.queued);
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

/// Why a file was not attached.
enum Refusal {
    TooLarge,
    Unreadable,
}

/// Something to tell the person about a picture not attached: said as the
/// window says news, and gone by itself.
fn say(text: String, cx: &mut App) {
    shell::later(cx, move |shell, cx| shell.inform(text, cx));
}

/// A picture's tile above the text: its small copy, `Image #N` over its
/// foot, a ✕ in its corner; dimmed with a spinner while it is on its way,
/// edged in the danger colour with the reason on hover when it failed.
fn tile(
    picture: &Entity<Picture>,
    view: gpui_kit::WeakEntity<ChatComposer>,
    theme: &Theme,
    cx: &App,
) -> gpui_kit::AnyElement {
    let read = picture.read(cx);
    let number = read.number;
    let busy = matches!(read.stage(), Stage::Preparing | Stage::Sending { .. });
    let failed = match read.stage() {
        Stage::Failed(why) => Some(why.clone()),
        _ => None,
    };
    let scrim = look::picture_scrim(theme);
    let image: gpui_kit::AnyElement = match read.thumb() {
        Some(thumb) => img(thumb).size_full().object_fit(ObjectFit::Cover).into_any_element(),
        None => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::default().path("icons/image.svg").small().text_color(theme.muted_foreground))
            .into_any_element(),
    };
    let picture = picture.clone();
    div()
        .id(("chat-picture", number as usize))
        .debug_selector(move || format!("chat-picture-{number}"))
        .relative()
        .flex_none()
        .size(rems_from_px(look::PICTURE_SIZE))
        .rounded(rems_from_px(look::PICTURE_RADIUS))
        .overflow_hidden()
        .border_1()
        .border_color(if failed.is_some() { theme.danger } else { theme.border })
        .bg(theme.muted)
        .child(image)
        .when(busy, |tile| {
            tile.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(scrim)
                    .child(Spinner::new().small().color(theme.foreground)),
            )
        })
        .when_some(failed, |tile, why| {
            tile.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(scrim)
                    .child(Icon::new(IconName::TriangleAlert).small().text_color(theme.danger)),
            )
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(why.clone()).build(window, cx))
        })
        .child(
            div()
                .absolute()
                .left(rems_from_px(4.))
                .bottom(rems_from_px(4.))
                .px(rems_from_px(5.))
                .rounded(rems_from_px(4.))
                .bg(scrim)
                .text_color(theme.foreground)
                .text_size(rems_from_px(10.))
                .whitespace_nowrap()
                .child(t!("chat-picture", number = number.to_string())),
        )
        .child(
            div().absolute().top(rems_from_px(3.)).right(rems_from_px(3.)).child(
                Button::new(("chat-picture-remove", number as usize))
                    .debug_selector(move || format!("chat-picture-remove-{number}"))
                    .icon(IconName::Close)
                    .xsmall()
                    .rounded(ButtonRounded::Size(gpui_kit::px(look::ROUND)))
                    .bg(scrim)
                    .tooltip(t!("chat-picture-remove"))
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.remove(&picture, window, cx));
                    }),
            ),
        )
        .into_any_element()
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
        let focus = self.focus_handle(cx);
        let handle = window.window_handle();
        if self.focus_events.as_ref().is_none_or(|(owner, _)| *owner != handle) {
            self.focus_prepared = false;
            let entered = cx.on_focus(&focus, window, |this, _, cx| this.prepare_dictation(cx));
            let left = cx.on_blur(&focus, window, |this, _, _| this.focus_prepared = false);
            self.focus_events = Some((handle, [entered, left]));
        }
        let focused = focus.is_focused(window);
        // A newly shown tab can focus the field before its first render.
        if focused {
            self.prepare_dictation(cx);
        } else {
            self.focus_prepared = false;
        }
        let model = self.model_pill(cx);
        let effort = self.effort_pill(cx);
        let more = self.more_menu(cx);
        let shown = self.shown(cx);
        let view = cx.entity().downgrade();
        let tiles = (!shown.is_empty()).then(|| {
            let theme = cx.theme();
            div()
                .debug_selector(|| "chat-pictures".to_string())
                .w_full()
                .flex()
                .flex_wrap()
                .gap(rems_from_px(8.))
                .children(shown.iter().map(|picture| tile(picture, view.clone(), theme, cx)))
        });
        let pasting = cx.entity().downgrade();
        let field = Textarea::new(&self.input)
            .appearance(false)
            .token(|token, _, _| InputToken::new(token).icon(Icon::default().path("icons/image.svg")))
            .on_paste(move |item, window, cx| {
                pasting.update(cx, |this, cx| this.paste(item, window, cx)).unwrap_or(false)
            });
        let attach = Button::new("chat-attach")
            .debug_selector(|| "chat-attach".to_string())
            .icon(Icon::default().path("icons/paperclip.svg"))
            .ghost()
            .xsmall()
            .tooltip(t!("chat-attach"))
            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx)));
        let microphone = self.microphone(cx);
        let queue = self.queue(cx);
        let send_label = if busy(self.state) || queue.is_some() { t!("chat-queue-send") } else { t!("compose-send") };
        let theme = cx.theme();
        let dropping = look::composer_edge(theme, true);
        let send = Button::new("chat-send")
            .debug_selector(|| "chat-send".to_string())
            .icon(IconName::ArrowUp)
            .primary()
            .xsmall()
            .rounded(ButtonRounded::Size(gpui_kit::px(look::ROUND)))
            .w(rems_from_px(look::SEND_SIZE))
            .h(rems_from_px(look::SEND_SIZE))
            .disabled(empty)
            .accessibility_label(send_label.clone())
            .tooltip(send_label)
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        div()
            .debug_selector(|| "chat-composer".to_string())
            .key_context("ChatComposer")
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if !action.shift && !action.secondary {
                    // Submit must leave a cursor in the middle of a draft untouched.
                    cx.stop_propagation();
                    this.send(window, cx);
                }
            }))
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
            // Files dragged over the chat land here (the chat takes the
            // drop, D361): the edge says so.
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(dropping))
            .children(queue)
            .children(tiles)
            .child(div().w_full().px(rems_from_px(2.)).child(field))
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
                    .child(div().flex_none().child(attach))
                    .child(div().flex_none().child(microphone))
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

    /// D440: a queued message about to go in holds a command back as a
    /// turn does — the two typed in the same instant could become one.
    #[test]
    fn a_queued_message_goes_in_before_a_command() {
        assert!(free(Some(AgentState::Done), false));
        assert!(!free(Some(AgentState::Done), true));
        assert!(!free(Some(AgentState::Working), false));
    }
}
