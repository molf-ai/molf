//! Dictation in the window (V1–V5): one recording at a time, for the
//! terminal it was started in, stopped or cancelled from anywhere.
//!
//! The shell owns it because the recording outlives the focus: the person
//! may switch tabs while speaking, and the second press of the key — in
//! whichever terminal — stops the one recording there is. The text goes to
//! the terminal the first press was in, by the address taken then (V2),
//! the way a paste that waits for an answer keeps its address (T5).
//!
//! The window records; the daemon recognises (D101). What leaves here is a
//! WAV in a `Transcribe` call, and what comes back is text or a typed
//! refusal — the provider, its key and the request are the daemon's.

use std::{
    cell::Cell,
    f32::consts::TAU,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui_kit::component::{
    ActiveTheme as _, Colorize as _, IconName, Sizable as _, spinner::Spinner, tooltip::Tooltip,
};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, ClipboardItem, Context, Div, Hsla, MouseButton, Role, SharedString,
    Stateful, Task, WeakEntity, div, prelude::*, px,
};
use molf_core::provider::Choice;
use molf_keymap::actions::voice as actions;
use molf_proto::{Call, CallResult};

use super::table::{Computer, Key};
use molf_voice::{Error, Recorder, record::Level, wav};

use super::{
    control::control,
    shell::{self, Shell},
    terminal::TerminalView,
};
use crate::gui::scale::rems_from_px;
use crate::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Recording,
    Transcribing,
}

/// Where the text goes, taken when the recording starts.
#[derive(Clone)]
pub struct Target {
    pub session: Key,
    pub incarnation: u32,
    pub view: WeakEntity<TerminalView>,
}

pub struct Dictation {
    pub phase: Phase,
    /// The terminal the text goes to (V2).
    pub target: Target,
    /// Whose daemon recognises it (D203), chosen when it started.
    computer: Computer,
    /// Held while recording; taken by the thread that stops it. `None`
    /// while the microphone is still opening, and after the stop.
    recorder: Option<Recorder>,
    /// "Stop" came while the microphone was opening: it is honoured the
    /// moment the microphone is there.
    stop_when_open: bool,
    /// When the key was pressed: the pill counts from here.
    started: Instant,
    /// The microphone's loudness as the audio callback last saw it, and
    /// what the meter shows of it, eased from frame to frame.
    level: Level,
    shown_level: Rc<Cell<f32>>,
    /// Which dictation a result is for: one cancelled and one started after
    /// it must not receive the first one's text.
    generation: u64,
    /// Waits for the microphone to go away on its own (V3). Dropped before
    /// this side stops the recorder, which then tells nobody.
    watch: Option<Task<()>>,
}

/// The shell's part: what is going on, if anything, and a counter that
/// tells a late result from a current one.
pub struct Voice {
    active: Option<Dictation>,
    generations: u64,
    /// Where recordings come from: the default microphone, or in the tests,
    /// which have none, a recorder nobody feeds.
    open: Open,
}

/// Opens a recording from the named microphone, the default for `None`; the
/// callback is told if the microphone goes away.
pub type Open = fn(Option<String>, Box<dyn FnOnce() + Send>) -> Result<Recorder, Error>;

fn open_named(name: Option<String>, ended: Box<dyn FnOnce() + Send>) -> Result<Recorder, Error> {
    Recorder::open_named(name.as_deref(), ended)
}

impl Default for Voice {
    fn default() -> Self {
        Voice { active: None, generations: 0, open: open_named }
    }
}

impl Voice {
    #[cfg(test)]
    pub fn open_with(&mut self, open: Open) {
        self.open = open;
    }
}

/// Why no daemon would recognise a dictation now (`Shell::voice_unavailable`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoHearer {
    /// Chosen automatically, and dictation is off in every daemon.json.
    Nowhere,
    /// The computer chosen in "Runs on" cannot be reached.
    Away(String),
    /// The computer chosen is on the line, with dictation off there.
    OffThere(String),
}

impl NoHearer {
    /// As a sentence; `nowhere` is what the place saying it says when
    /// dictation is off everywhere.
    pub fn sentence(&self, nowhere: impl FnOnce() -> String) -> String {
        match self {
            NoHearer::Nowhere => nowhere(),
            NoHearer::Away(name) => t!("runs-on-away", computer = name.as_str()),
            NoHearer::OffThere(name) => t!("runs-on-off", computer = name.as_str()),
        }
    }
}

impl Shell {
    pub fn dictation(&self) -> Option<&Dictation> {
        self.voice.active.as_ref()
    }

    /// Whether some daemon would recognise (V8, D203): the key and the
    /// palette entry do nothing without one.
    pub fn voice_enabled(&self) -> bool {
        self.voice_computer(None).is_some()
    }

    /// Why nobody would recognise now: the computer chosen in "Runs on"
    /// (D214) out of reach or with dictation off there, or — chosen
    /// automatically — dictation off everywhere. `None` while some daemon
    /// would. One answer for every place that says it: the palette,
    /// Microphone's Dictation row and the line under "Runs on"; which one
    /// is the core's (`molf_core::provider::choice`).
    pub fn voice_unavailable(&self) -> Option<NoHearer> {
        if self.voice_enabled() {
            return None;
        }
        Some(match self.voice_choice() {
            Some(Choice::Away(key)) => NoHearer::Away(self.computer_by_key(&key).1),
            Some(Choice::Off(key)) => NoHearer::OffThere(self.computer_by_key(&key).1),
            Some(Choice::There(_) | Choice::Automatic) | None => NoHearer::Nowhere,
        })
    }

    /// `voice::Dictate`: start, or stop what is recording. A press while the
    /// text is on its way does nothing — it is most likely impatience, and
    /// the text arrives in a few seconds either way.
    pub fn toggle_dictation(&mut self, target: Target, cx: &mut Context<Self>) {
        match self.voice.active.as_ref().map(|dictation| dictation.phase) {
            None => self.start_dictation(target, cx),
            Some(Phase::Recording) => self.stop_dictation(cx),
            Some(Phase::Transcribing) => {}
        }
    }

    fn start_dictation(&mut self, target: Target, cx: &mut Context<Self>) {
        // Off in every daemon.json, or none on the line (V8): the key does
        // nothing, and the palette has already said why. Chosen now, at the
        // start: a minute spoken into a recording nobody can send is a
        // minute lost.
        let Some(computer) = self.voice_computer(Some(target.session.computer)) else {
            return;
        };
        let generation = self.voice.generations + 1;
        self.voice.generations = generation;
        // The microphone may go away before anyone says "stop" (V3): its
        // end comes back from the audio thread through a channel (A5).
        let (ended, recorder_gone) = oneshot::channel();
        let watch = cx.spawn(async move |this, cx| {
            if recorder_gone.await.is_ok() {
                let _ = this.update(cx, |shell, cx| shell.recorder_ended(generation, cx));
            }
        });
        // Opened off this thread: CoreAudio takes 0.3–1.7 s to open a
        // stream (measured on the owner's Mac, 2026-09-26), PipeWire a few
        // milliseconds. The pill is up at once either way.
        let open = self.voice.open;
        let device = self.settings().microphone.device.clone();
        let (sender, receiver) = oneshot::channel();
        let spawned = thread::Builder::new().name("molf-voice-open".into()).spawn(move || {
            let _ = sender.send(open(
                device,
                Box::new(move || {
                    let _ = ended.send(());
                }),
            ));
        });
        if let Err(error) = spawned {
            return self.notice(describe(&Error::MicrophoneOpen(error.to_string())), cx);
        }
        cx.spawn(async move |this, cx| {
            let opened =
                receiver.await.unwrap_or_else(|_| Err(Error::MicrophoneOpen("the opening thread ended".into())));
            let _ = this.update(cx, |shell, cx| shell.microphone_opened(generation, opened, cx));
        })
        .detach();
        self.voice.active = Some(Dictation {
            phase: Phase::Recording,
            target,
            computer,
            recorder: None,
            stop_when_open: false,
            started: Instant::now(),
            level: Level::default(),
            shown_level: Rc::default(),
            generation,
            watch: Some(watch),
        });
        cx.notify();
    }

    /// The microphone is open, or could not be. A dictation cancelled
    /// meanwhile closes it again; one stopped meanwhile stops now.
    fn microphone_opened(&mut self, generation: u64, opened: Result<Recorder, Error>, cx: &mut Context<Self>) {
        let dictation = self.voice.active.as_mut().filter(|dictation| dictation.generation == generation);
        match (dictation, opened) {
            (None, Ok(recorder)) => {
                let _ = thread::Builder::new().name("molf-voice-abort".into()).spawn(move || recorder.abort());
            }
            (None, Err(_)) => {}
            (Some(_), Err(error)) => {
                self.voice.active = None;
                self.notice(describe(&error), cx);
            }
            (Some(dictation), Ok(recorder)) => {
                dictation.level = recorder.level();
                dictation.recorder = Some(recorder);
                if dictation.stop_when_open {
                    self.stop_dictation(cx);
                }
            }
        }
    }

    /// Stop the recorder and send what it heard to the daemon. The stop
    /// closes the stream and resamples the recording, so it happens on a
    /// thread of its own; the WAV comes back through the foreground executor and
    /// goes out as a `Transcribe` call, whose answer is the text.
    pub fn stop_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(dictation) = self.voice.active.as_mut().filter(|dictation| dictation.phase == Phase::Recording) else {
            return;
        };
        let Some(recorder) = dictation.recorder.take() else {
            // Still opening: the stop waits for it rather than being lost.
            dictation.stop_when_open = true;
            return;
        };
        dictation.watch = None;
        dictation.phase = Phase::Transcribing;
        let (generation, computer) = (dictation.generation, dictation.computer);
        cx.notify();

        let (sender, receiver) = oneshot::channel();
        let spawned = thread::Builder::new().name("molf-voice".into()).spawn(move || {
            let _ = sender.send(recorder.stop().map(|pcm| {
                tracing::debug!(seconds = wav::seconds(&pcm), "recording stopped");
                wav::wrap(&pcm)
            }));
        });
        if let Err(error) = spawned {
            return self.dictated(generation, Err(describe(&Error::Transport(error.to_string()))), cx);
        }
        cx.spawn(async move |this, cx| {
            let recorded =
                receiver.await.unwrap_or_else(|_| Err(Error::Transport("the recording thread ended".into())));
            let _ = this.update(cx, |shell, cx| match recorded {
                Err(error) => shell.dictated(generation, Err(describe(&error)), cx),
                Ok(_) if !shell.connected_to(computer) => {
                    let said = shell.disconnected(computer);
                    shell.dictated(generation, Err(said), cx)
                }
                Ok(audio) => shell.request(computer, Call::Transcribe { audio }, move |shell, result, cx| {
                    let outcome = match result {
                        CallResult::Text { text } => Ok(text),
                        CallResult::Error(error) => {
                            Err(crate::errors::describe_on(&error, shell.daemon_named(computer).as_deref()))
                        }
                        _ => Err(t!("error-unknown")),
                    };
                    shell.dictated(generation, outcome, cx);
                }),
            });
        })
        .detach();
    }

    /// The microphone went away on its own. The recording ends as a stop
    /// would end it — with the text of what was heard, or the audio stack's
    /// words if nothing was. One stopped or cancelled meanwhile is already
    /// on its way or gone.
    fn recorder_ended(&mut self, generation: u64, cx: &mut Context<Self>) {
        let recording = self
            .voice
            .active
            .as_ref()
            .is_some_and(|dictation| dictation.generation == generation && dictation.phase == Phase::Recording);
        if recording {
            self.stop_dictation(cx);
        }
    }

    /// `voice::Cancel`: the recording is thrown away; text already on its
    /// way is dropped when it arrives.
    pub fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(mut dictation) = self.voice.active.take() else { return };
        dictation.watch = None;
        if let Some(recorder) = dictation.recorder.take() {
            // Closing a stream may wait on the audio thread: not on this one.
            let _ = thread::Builder::new().name("molf-voice-abort".into()).spawn(move || recorder.abort());
        }
        cx.notify();
    }

    /// The text, or the words for why there is none.
    fn dictated(&mut self, generation: u64, outcome: Result<String, String>, cx: &mut Context<Self>) {
        // Cancelled, or cancelled and started again: this text is nobody's.
        if self.voice.active.as_ref().map(|dictation| dictation.generation) != Some(generation) {
            return;
        }
        let Some(dictation) = self.voice.active.take() else { return };
        cx.notify();
        match outcome {
            Err(words) => self.notice(words, cx),
            Ok(text) if text.is_empty() => self.inform(t!("voice-nothing-heard"), cx),
            Ok(text) => self.insert_dictated(dictation.target, text, cx),
        }
    }

    /// Into the terminal it was for, as a paste: with the question about
    /// line breaks that a paste asks (T5). The terminal replaced meanwhile —
    /// another process behind the same tab — is not it; the text is then
    /// kept in the clipboard rather than lost.
    fn insert_dictated(&mut self, target: Target, text: String, cx: &mut Context<Self>) {
        let view = target.view.upgrade().filter(|view| view.read(cx).address() == (target.session, target.incarnation));
        // The paste asks its question in a window: the terminal's, or the
        // active one when its tab is hidden.
        let window = self.window_of_session(target.session).unwrap_or_else(|| self.active_window());
        let (Some(view), Some(handle)) = (view, self.handle(window)) else {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return self.notice(t!("voice-terminal-gone"), cx);
        };
        // Outside the shell's update: the paste may open a dialog, which
        // updates the window.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| view.update(cx, |view, cx| view.paste_text(text, window, cx)));
        });
    }
}

// ---------------------------------------------------------------- on screen
//
// Where the text will go is shown where it will go (V5): a pill in the
// bottom right corner of the target terminal, a dot on its tab and its row
// in the list, and the cursor in the recording colour. Bottom right because
// the input line of a shell and of every agent we run is at the bottom, and
// the pill must not sit on the text being dictated to; not at the cursor,
// because Claude Code hides the real one and draws its own. A window that
// does not show the target has a small copy of the pill in its top bar —
// the microphone is open, and every window has to say so.

impl Dictation {
    pub fn is_recording(&self) -> bool {
        self.phase == Phase::Recording
    }

    /// Whether `view` is where the text goes.
    pub fn is_for(&self, view: gpui_kit::EntityId) -> bool {
        self.target.view.entity_id() == view
    }
}

/// How often the pill's animations redraw the terminal under them: smooth
/// enough for a pulse, and a terminal frame is not free.
const FPS: f32 = 30.0;

/// The colour of a recording: the theme's `danger`, and for text on it the
/// same pulled towards the foreground, so it reads on light themes too.
fn recording_colors(cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    (theme.danger, theme.danger.mix_oklab(theme.foreground, 0.72))
}

/// The cursor of the target terminal while the microphone is open.
pub fn cursor_color(dictation: &Dictation, cx: &App) -> Option<Hsla> {
    dictation.is_recording().then(|| recording_colors(cx).0)
}

/// `m:ss` since the microphone opened. The seconds go in as text: Fluent's
/// NUMBER does not pad an integer, and a clock that jumps from 0:9 to 0:10
/// is not a clock. The order and the separator stay the catalogue's.
fn elapsed(started: Instant) -> SharedString {
    let total = started.elapsed().as_secs();
    let (minutes, seconds) = (total / 60, format!("{:02}", total % 60));
    t!("voice-elapsed", minutes = minutes, seconds = seconds).into()
}

/// The dot that says "recording": a pulse, and a ring that leaves it.
fn beacon(id: &'static str, color: Hsla) -> Div {
    let ring = div().absolute().rounded_full().border_1().border_color(color).with_animation(
        (id, 0u32),
        Animation::new(Duration::from_millis(1600)).repeat().with_max_fps(FPS),
        move |ring, delta| {
            let grown = 7.0 + 10.0 * gpui_kit::ease_out_quint()(delta);
            let offset = (7.0 - grown) / 2.0;
            ring.size(rems_from_px(grown))
                .left(rems_from_px(offset))
                .top(rems_from_px(offset))
                .opacity(0.7 * (1.0 - delta))
        },
    );
    let dot = div().size_full().rounded_full().bg(color).with_animation(
        (id, 1u32),
        Animation::new(Duration::from_millis(1600))
            .repeat()
            .with_easing(gpui_kit::pulsating_between(0.45, 1.0))
            .with_max_fps(FPS),
        |dot, delta| dot.opacity(delta),
    );
    div().relative().flex_none().size(rems_from_px(7.)).child(ring).child(dot)
}

/// The loudness as four bars. Flat when nothing is heard — a muted
/// microphone shows at once, not after the recognition comes back empty —
/// and moving with the voice when it is heard; the wobble only keeps four
/// bars of one number from moving as one.
fn meter(dictation: &Dictation, color: Hsla) -> impl IntoElement {
    const WOBBLE: [(f32, f32); 4] = [(1.7, 0.0), (2.3, 0.35), (1.3, 0.6), (2.9, 0.15)];
    let (level, shown, started) = (dictation.level.clone(), dictation.shown_level.clone(), dictation.started);
    div().h(rems_from_px(12.)).flex().items_center().gap(rems_from_px(2.)).with_animation(
        "dictation-meter",
        Animation::new(Duration::from_secs(1)).repeat().with_max_fps(FPS),
        move |bars, _| {
            // Speech sits between -55 and -15 dBFS; that range is the meter.
            let db = 20.0 * level.get().max(1e-5).log10();
            let target = ((db + 55.0) / 40.0).clamp(0.0, 1.0);
            // Up at once, down slowly: a meter that drops between syllables
            // flickers.
            let previous = shown.get();
            let now = previous + (target - previous) * if target > previous { 0.6 } else { 0.18 };
            shown.set(now);
            let t = started.elapsed().as_secs_f32();
            bars.children(WOBBLE.map(|(speed, phase)| {
                let wobble = 0.65 + 0.35 * (TAU * (t * speed + phase)).sin();
                div().w(rems_from_px(2.)).h(rems_from_px(3.0 + 9.0 * now * wobble)).rounded(px(1.)).bg(color)
            }))
        },
    )
}
/// Comes in from below, the way it leaves nothing behind when it goes.
fn arrive<E: Styled + IntoElement + 'static>(id: &'static str, element: E) -> impl IntoElement {
    element.with_animation(
        id,
        Animation::new(Duration::from_millis(180)).with_easing(gpui_kit::ease_out_quint()),
        |el, delta| el.opacity(delta).mb(rems_from_px(6.0 * (1.0 - delta))),
    )
}

/// The pill in the target terminal, bottom right. Recording: the beacon,
/// the time, the meter — pressing it stops and pastes — and a cross that
/// throws the recording away. Transcribing: the same place, quiet, with a
/// spinner. Each button's tooltip names its key, as the keymap has it.
pub fn pill(dictation: &Dictation, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let place = |el: Stateful<Div>| {
        el.absolute()
            .right(rems_from_px(12.))
            .bottom(rems_from_px(12.))
            .h(rems_from_px(26.))
            .flex()
            .items_center()
            .rounded_full()
            .border_1()
            .shadow_md()
            .text_xs()
            .occlude()
            // The terminal under it must not start a selection.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    };
    match dictation.phase {
        Phase::Recording => {
            let (rec, text) = recording_colors(cx);
            let hover = rec.opacity(0.14);
            let started = dictation.started;
            let stop = control(Role::Button, t!("voice-stop-here"))
                .h_full()
                .flex()
                .items_center()
                .gap(rems_from_px(8.))
                .pl(rems_from_px(10.))
                .pr(rems_from_px(6.))
                .rounded_l_full()
                .hover(move |s| s.bg(hover))
                .child(beacon("dictation-beacon", rec))
                .child(div().min_w(rems_from_px(26.)).font_weight(gpui_kit::FontWeight::MEDIUM).with_animation(
                    "dictation-elapsed",
                    Animation::new(Duration::from_secs(1)).repeat().with_max_fps(4.0),
                    move |time, _| time.child(elapsed(started)),
                ))
                .child(meter(dictation, text))
                .tooltip(|window, cx| {
                    Tooltip::new(t!("voice-stop-here")).action(&actions::Dictate, Some("Terminal")).build(window, cx)
                })
                .on_click(|_, _, cx| shell::later(cx, |shell, cx| shell.stop_dictation(cx)));
            let discard = control(Role::Button, t!("voice-discard"))
                .size(rems_from_px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_r_full()
                .hover(move |s| s.bg(hover))
                .child(gpui_kit::component::Icon::new(IconName::Close).xsmall())
                .tooltip(|window, cx| {
                    Tooltip::new(t!("voice-discard"))
                        .action(&actions::Cancel, Some("Terminal dictating"))
                        .build(window, cx)
                })
                .on_click(|_, _, cx| shell::later(cx, |shell, cx| shell.cancel_dictation(cx)));
            arrive(
                "dictation-recording",
                place(div().id("dictation-pill"))
                    .text_color(text)
                    .bg(rec.mix_oklab(theme.popover, 0.14))
                    .border_color(rec.opacity(0.4))
                    .child(stop)
                    .child(div().w(px(1.)).h(rems_from_px(14.)).flex_none().bg(rec.opacity(0.35)))
                    .child(discard),
            )
            .into_any_element()
        }
        Phase::Transcribing => {
            let said = SharedString::from(t!("voice-transcribing"));
            arrive(
                "dictation-transcribing",
                place(div().id("dictation-pill"))
                    .role(Role::Status)
                    .aria_label(said.clone())
                    .gap(rems_from_px(7.))
                    .pl(rems_from_px(10.))
                    .pr(rems_from_px(12.))
                    .text_color(theme.popover_foreground)
                    .bg(theme.popover)
                    .border_color(theme.border)
                    .child(Spinner::new().xsmall().color(theme.muted_foreground))
                    .child(said),
            )
            .into_any_element()
        }
    }
}

/// The same in a window's top bar, for a window that does not show the
/// target: the microphone is open here too.
pub fn badge(dictation: &Dictation, cx: &App) -> AnyElement {
    let theme = cx.theme();
    match dictation.phase {
        Phase::Recording => {
            let (rec, text) = recording_colors(cx);
            let started = dictation.started;
            control(Role::Button, t!("voice-stop"))
                .flex_none()
                .h(rems_from_px(20.))
                .px(rems_from_px(8.))
                .flex()
                .items_center()
                .gap(rems_from_px(6.))
                .rounded_full()
                .text_xs()
                .text_color(text)
                .bg(rec.opacity(0.14))
                .hover(move |s| s.bg(rec.opacity(0.24)))
                .child(beacon("dictation-badge-beacon", rec))
                .child(div().with_animation(
                    "dictation-badge-elapsed",
                    Animation::new(Duration::from_secs(1)).repeat().with_max_fps(4.0),
                    move |time, _| time.child(elapsed(started)),
                ))
                .tooltip(|window, cx| {
                    Tooltip::new(t!("voice-stop")).action(&actions::Dictate, Some("Terminal")).build(window, cx)
                })
                .on_click(|_, _, cx| shell::later(cx, |shell, cx| shell.stop_dictation(cx)))
                .into_any_element()
        }
        Phase::Transcribing => div()
            .flex_none()
            .flex()
            .items_center()
            .gap(rems_from_px(6.))
            .px(rems_from_px(6.))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(Spinner::new().xsmall().color(theme.muted_foreground))
            .child(SharedString::from(t!("voice-transcribing")))
            .into_any_element(),
    }
}

/// On the target's tab and row: where the text will go.
pub fn target_dot(dictation: &Dictation, cx: &App) -> AnyElement {
    match dictation.phase {
        Phase::Recording => beacon("dictation-target", recording_colors(cx).0).into_any_element(),
        Phase::Transcribing => {
            div().flex_none().size(rems_from_px(7.)).rounded_full().bg(cx.theme().muted_foreground).into_any_element()
        }
    }
}

/// What to say for the window's half of it — the microphone and the WAV.
/// The detail in the slot is the audio stack's: not ours to translate. The
/// service's failures come back from the daemon as a `CallError` and are
/// worded in `errors::describe`.
pub(crate) fn describe(error: &Error) -> String {
    match error {
        Error::NoMicrophone => t!("voice-no-microphone"),
        Error::MicrophoneOpen(detail) => t!("voice-microphone-failed", detail = detail.as_str()),
        Error::MicrophoneLost(detail) => t!("voice-microphone-lost", detail = detail.as_str()),
        // macOS asks per app, and a refusal sounds like a muted microphone.
        Error::Silence if cfg!(target_os = "macos") => t!("voice-silence-macos"),
        Error::Silence => t!("voice-silence"),
        Error::TooLong => t!("voice-too-long"),
        Error::Transport(detail) | Error::Convert(detail) => t!("voice-failed", detail = detail.as_str()),
        // The daemon's half, which the window never produces.
        Error::NoApiKey | Error::Service { .. } => t!("error-failed"),
    }
}
