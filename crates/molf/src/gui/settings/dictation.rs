//! Daemon · Dictation (C13, V6–V8): the switch, the speech model and the
//! options that model has, the person's vocabulary, and a try. The model's
//! options are the model's own — a Gemini key is not a Python for whisper —
//! so they come from the model, not from a list shared by every provider;
//! the vocabulary is the person's and outlives a change of model.
//!
//! Two providers are built: Google's model and whisper on the host (D385,
//! `whisper.rs`). Picking a model picks its provider. The picker lists what
//! is, not what might be: a model that cannot be chosen is not offered.

use std::time::{Duration, Instant};

use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};
use molf_core::provider::{Capability, Choice};
use molf_proto::{Call, CallResult};
use molf_settings::daemon::{VoiceMode, VoiceProvider};
use serde_json::Value;

use super::{
    Section, SettingsView, daemon_set, mono,
    widgets::{Colors, caption_text, card, chip, choice, letter, row, segmented, select_tall, stacked_row, switch},
    with_shell,
};
use crate::errors::describe_recording;
use crate::gui::scale::rems_from_px;
use crate::gui::voice::recorder;
use crate::{gui::shell, t};

/// The models there are, by the id `voice.gemini.model` takes. One so far.
const GEMINI_MODELS: &[&str] = &["gemini-3.5-transcribe"];

pub struct State {
    key: Entity<InputState>,
    /// The key in the clear rather than as dots.
    show_key: bool,
    language: Entity<InputState>,
    word: Entity<InputState>,
    trial: Trial,
    /// Which trial an answer is for: one started after another was
    /// abandoned must not take the first one's microphone or text.
    trials: u64,
    /// The fields of whisper on the host.
    pub(super) whisper: super::whisper::State,
}

/// "Try it": a recording through this window's microphone, sent to the
/// daemon like any dictation, and the text shown here instead of typed.
enum Trial {
    Idle,
    Recording { started: Instant, recorder: Option<molf_voice::Recorder>, generation: u64 },
    Waiting { generation: u64 },
    Done { text: String, took: Duration },
    Failed(String),
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(t!("settings-key-placeholder")));
        let language = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-language-add")));
        let word = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-word-add")));
        subscriptions.push(cx.subscribe_in(&key, window, |view, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.commit_key(cx);
            }
        }));
        subscriptions.push(cx.subscribe_in(&language, window, |view, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                view.add_to_list("languages", &view.dictation.language.clone(), window, cx);
            }
        }));
        subscriptions.push(cx.subscribe_in(&word, window, |view, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                view.add_to_list("vocabulary", &view.dictation.word.clone(), window, cx);
            }
        }));
        let whisper = super::whisper::State::new(window, cx, subscriptions);
        Self { key, show_key: false, language, word, trial: Trial::Idle, trials: 0, whisper }
    }
}

impl SettingsView {
    /// The key as typed; empty gives the environment's back (V7).
    fn commit_key(&mut self, cx: &mut Context<Self>) {
        let typed = self.dictation.key.read(cx).value().trim().to_string();
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return };
        let current = daemon.settings.voice.gemini.api_key.clone().unwrap_or_default();
        if typed == current {
            return;
        }
        let value = if typed.is_empty() { Value::Null } else { Value::String(typed) };
        with_shell(cx, move |shell, cx| {
            shell.edit_daemon(vec![daemon_set(&["voice", "gemini", "api_key"], value)], cx)
        });
    }

    fn add_to_list(
        &mut self,
        key: &'static str,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = input.read(cx).value().trim().to_string();
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return };
        let mut list = match key {
            "languages" => daemon.settings.voice.languages.clone(),
            _ => daemon.settings.voice.vocabulary.clone(),
        };
        input.update(cx, |input, cx| input.set_value("", window, cx));
        if typed.is_empty() || list.contains(&typed) {
            return;
        }
        list.push(typed);
        with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["voice", key], list)], cx));
    }

    fn remove_from_list(key: &'static str, word: String, cx: &mut gpui_kit::App) {
        with_shell(cx, move |shell, cx| {
            let Some(daemon) = shell.daemon_settings_of(shell.settings_host()) else { return };
            let mut list = match key {
                "languages" => daemon.settings.voice.languages.clone(),
                _ => daemon.settings.voice.vocabulary.clone(),
            };
            list.retain(|entry| *entry != word);
            shell.edit_daemon(vec![daemon_set(&["voice", key], list)], cx)
        });
    }

    /// Which host recognises (D214): a setting of this window's,
    /// `voice.host` in `settings.json` — so it lives with the app's own
    /// voice settings, on Microphone, and not among a daemon's pages — and
    /// under it, in words, what that means now. `None` while there is
    /// nothing to choose from (D255): the core says when, and which words.
    pub(super) fn runs_on(&self, colors: Colors, cx: &Context<Self>) -> Option<AnyElement> {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let now = match shell.voice_choice()? {
            Choice::Automatic => t!("runs-on-automatic"),
            Choice::There(key) => t!("runs-on-there", host = shell.host_by_key(&key).1),
            Choice::Away(key) => t!("runs-on-away", host = shell.host_by_key(&key).1),
            Choice::Off(key) => t!("runs-on-off", host = shell.host_by_key(&key).1),
        };
        let named = shell.settings().voice.host.clone();
        // Stored by what the window knows the host by, shown by its name.
        let hosts: Vec<(String, String, bool)> = shell
            .candidates()
            .into_iter()
            .map(|c| {
                let serves = c.serves(Capability::Voice);
                let name = shell.host_by_key(&c.key).1;
                (c.key, name, serves)
            })
            .collect();
        let shown: SharedString = named
            .as_deref()
            .map(|key| shell.host_by_key(key).1)
            .unwrap_or_else(|| t!("runs-on-automatic-choice"))
            .into();
        let picker = super::widgets::select(colors, "runs-on", 212., shown, move |mut menu, _, _| {
            menu = menu.item(choice(t!("runs-on-automatic-choice"), named.is_none(), |_, cx| {
                shell::later(cx, |shell, cx| {
                    shell.edit_settings(vec![molf_settings::Edit::remove(&["voice", "host"])], cx)
                })
            }));
            menu = menu.separator();
            for (key, name, serves) in &hosts {
                let label = if *serves { name.clone() } else { t!("runs-on-choice-away", host = name.as_str()) };
                let picked = key.clone();
                menu = menu.item(choice(label, named.as_deref() == Some(key.as_str()), move |_, cx| {
                    let picked = picked.clone();
                    shell::later(cx, move |shell, cx| {
                        shell.edit_settings(vec![molf_settings::Edit::set(&["voice", "host"], picked)], cx)
                    })
                }));
            }
            menu
        });
        let picker = div().debug_selector(|| "runs-on".into()).child(picker);
        Some(row(colors, t!("runs-on"), Some(now.into()), picker))
    }

    pub(super) fn dictation_page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The choice of host is the app's: here only a line that says
        // where it is made — and none while there is nothing to choose.
        let choosing = shell::shell(cx).read(cx).voice_choice().is_some();
        let runs_on = choosing.then(|| runs_on_elsewhere(colors, cx));
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else {
            return v_flex()
                .gap_6()
                .children(runs_on)
                .child(div().text_sm().text_color(colors.description).child(shell.read(cx).daemon_away(self.about(cx))))
                .into_any_element();
        };
        let voice = daemon.settings.voice.clone();
        let font = mono(cx);
        // The field shows the file's key unless the person is typing one.
        let key = voice.gemini.api_key.clone().unwrap_or_default();
        let typing = self.dictation.key.read(cx).focus_handle(cx).is_focused(window);
        if !typing && self.dictation.key.read(cx).value() != key.as_str() {
            self.dictation.key.update(cx, |input, cx| input.set_value(key.clone(), window, cx));
        }

        let enabled = card(
            colors,
            [row(
                colors,
                t!("settings-dictation"),
                Some(t!("settings-dictation-switch-about").into()),
                switch("voice-enabled", t!("settings-dictation"), voice.enabled, |on, _, cx| {
                    with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["voice", "enabled"], on)], cx))
                }),
            )],
        );

        let whisper = voice.provider == VoiceProvider::Whisper;
        let model = if whisper { voice.whisper.model.clone() } else { voice.gemini.model.clone() };
        let picker = model_picker(colors, &voice);
        let about_model = if whisper { t!("settings-model-whisper-about") } else { t!("settings-model-google-about") };
        let options = if whisper {
            self.whisper_options(colors, &voice, font.clone(), window, cx)
        } else {
            self.gemini_options(colors, &voice, font.clone(), cx)
        };
        let vocabulary = self.vocabulary(colors, &voice.vocabulary, font);
        // A model on the host has a state of its own — loaded, where, or
        // what is missing — said next to the choice of it (D387).
        let mut model_rows = vec![row(colors, t!("settings-model"), Some(about_model.into()), picker)];
        if whisper {
            model_rows.push(self.check_row(colors, &voice, cx));
        }

        let dimmed = !voice.enabled;
        v_flex()
            .gap_6()
            .children(runs_on)
            .child(enabled)
            .child(
                v_flex()
                    .gap_6()
                    .when(dimmed, |this| this.opacity(0.45))
                    .child(
                        v_flex()
                            .gap_2()
                            .child(caption_text(colors, t!("settings-speech-model")))
                            .child(card(colors, model_rows)),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .px_1()
                                    .gap_2()
                                    .items_baseline()
                                    .child(caption_text(colors, model.clone()).px_0())
                                    .child(
                                        div().text_xs().text_color(colors.faint).child(t!("settings-model-options")),
                                    ),
                            )
                            .child(options),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .px_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(caption_text(colors, t!("settings-your-vocabulary")).px_0()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(colors.description)
                                            .child(t!("settings-words", count = voice.vocabulary.len())),
                                    ),
                            )
                            .child(vocabulary),
                    )
                    .child(self.trial(colors, voice.enabled, &model, window, cx)),
            )
            .into_any_element()
    }

    /// The options card of Google's model: its key, its clean-up, the
    /// languages it is told.
    fn gemini_options(
        &mut self,
        colors: Colors,
        voice: &molf_settings::daemon::Voice,
        font: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key_field = self.key_field(font, cx);
        let languages = h_flex()
            .flex_wrap()
            .gap(rems_from_px(6.))
            .children(voice.languages.iter().enumerate().map(|(index, tag)| {
                let removed = tag.clone();
                chip(
                    colors,
                    ("remove-language", index),
                    tag.clone(),
                    None,
                    move |_, _, cx| SettingsView::remove_from_list("languages", removed.clone(), cx),
                    t!("settings-remove").into(),
                )
            }))
            .child(div().w(rems_from_px(180.)).child(Input::new(&self.dictation.language).small()));
        let mode = segmented(
            colors,
            "voice-mode",
            vec![
                (VoiceMode::Smart, t!("settings-mode-smart").into()),
                (VoiceMode::Verbatim, t!("settings-mode-verbatim").into()),
            ],
            voice.mode,
            |mode, _, cx| {
                let value = match mode {
                    VoiceMode::Smart => "smart",
                    VoiceMode::Verbatim => "verbatim",
                };
                with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["voice", "mode"], value)], cx))
            },
        );
        card(
            colors,
            [
                row(colors, t!("settings-google-key"), Some(t!("settings-google-key-about").into()), key_field),
                row(colors, t!("settings-clean-up"), Some(t!("settings-clean-up-about").into()), mode),
                stacked_row(colors, t!("settings-languages"), Some(t!("settings-languages-about").into()), languages),
                row(
                    colors,
                    t!("settings-vocabulary"),
                    Some(t!("settings-vocabulary-gemini").into()),
                    div()
                        .text_xs()
                        .text_color(colors.success)
                        .child(t!("settings-uses-words", count = voice.vocabulary.len())),
                ),
            ],
        )
        .into_any_element()
    }

    /// The field for the service's key, and the button that shows it.
    fn key_field(&self, font: SharedString, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let show_key = self.dictation.show_key;
        h_flex()
            .w(rems_from_px(300.))
            .max_w_full()
            .gap_1()
            .child(div().flex_1().child(Input::new(&self.dictation.key).font_family(font.clone()).small()))
            .child(
                Button::new("show-key")
                    .label(if show_key { t!("settings-key-hide") } else { t!("settings-key-show") })
                    .small()
                    .on_click(move |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.dictation.show_key = !view.dictation.show_key;
                            let masked = !view.dictation.show_key;
                            view.dictation.key.update(cx, |input, cx| input.set_masked(masked, window, cx));
                            cx.notify();
                        })
                    }),
            )
    }

    /// The words the service is told to expect, as chips, and the field
    /// for one more.
    fn vocabulary(&self, colors: Colors, words: &[String], font: SharedString) -> impl IntoElement + use<> {
        v_flex()
            .px_4()
            .pt_3()
            .pb(rems_from_px(14.))
            .gap(rems_from_px(10.))
            .border_1()
            .border_color(colors.border)
            .rounded(rems_from_px(8.))
            .bg(colors.card)
            .child(
                div()
                    .text_xs()
                    .line_height(rems_from_px(17.))
                    .text_color(colors.description)
                    .child(t!("settings-vocabulary-about")),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(rems_from_px(6.))
                    .children(words.iter().enumerate().map(|(index, word)| {
                        let removed = word.clone();
                        chip(
                            colors,
                            ("remove-word", index),
                            word.clone(),
                            Some(font.clone()),
                            move |_, _, cx| SettingsView::remove_from_list("vocabulary", removed.clone(), cx),
                            t!("settings-remove").into(),
                        )
                    }))
                    .child(div().w(rems_from_px(180.)).child(Input::new(&self.dictation.word).small())),
            )
    }

    fn trial(
        &mut self,
        colors: Colors,
        enabled: bool,
        model: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shell = shell::shell(cx);
        let device = shell.read(cx).settings().microphone.device.clone();
        let microphone = device.clone().or_else(molf_voice::record::default_microphone).unwrap_or_default();
        let font = mono(cx);
        let (title, button, recording) = match &self.dictation.trial {
            Trial::Recording { .. } => (t!("settings-try-listening"), t!("settings-try-stop"), true),
            Trial::Waiting { .. } => (t!("settings-try-waiting"), t!("settings-try-stop"), false),
            Trial::Done { .. } | Trial::Failed(_) => (t!("settings-try-title"), t!("settings-try-again"), false),
            Trial::Idle => (t!("settings-try-title"), t!("settings-try-start"), false),
        };
        let elapsed = match &self.dictation.trial {
            Trial::Recording { started, .. } => {
                window.request_animation_frame();
                Some(started.elapsed().as_secs())
            }
            _ => None,
        };
        let view = cx.entity();
        let waiting = matches!(self.dictation.trial, Trial::Waiting { .. });
        let action = Button::new("try-dictation")
            .label(button)
            .small()
            .h(rems_from_px(32.))
            .when(recording, |this| this.danger())
            .when(!recording, |this| this.primary())
            .disabled(!enabled || waiting)
            .on_click(move |_, _, cx| view.update(cx, |view, cx| view.toggle_trial(cx)));
        let mut body = v_flex().gap_3().child(
            h_flex()
                .gap_3()
                .items_center()
                .child(
                    v_flex().flex_1().gap(rems_from_px(2.)).child(div().text_sm().child(title)).child(
                        h_flex()
                            .gap_1()
                            .text_xs()
                            .text_color(colors.description)
                            .child(t!("settings-try-microphone", microphone = microphone))
                            .child(
                                div()
                                    .id("try-change-microphone")
                                    .cursor_pointer()
                                    .text_color(colors.accent)
                                    .on_click(cx.listener(|view, _, _, cx| view.go(Section::Microphone, cx)))
                                    .child(t!("settings-change")),
                            ),
                    ),
                )
                .children(elapsed.map(|seconds| {
                    h_flex()
                        .gap_2()
                        .items_center()
                        .font_family(font.clone())
                        .text_size(rems_from_px(13.))
                        .text_color(colors.danger)
                        .child(div().size(rems_from_px(8.)).rounded_full().bg(colors.danger))
                        .child(format!("{}:{:02}", seconds / 60, seconds % 60))
                }))
                .child(action),
        );
        match &self.dictation.trial {
            Trial::Done { text, took } => {
                body = body.child(
                    v_flex()
                        .px(rems_from_px(14.))
                        .py_3()
                        .gap(rems_from_px(6.))
                        .rounded(rems_from_px(6.))
                        .bg(colors.background)
                        .border_1()
                        .border_color(colors.line)
                        .child(div().text_xs().text_color(colors.description).child(t!(
                            "settings-try-took",
                            model = model,
                            seconds = format!("{:.1}", took.as_secs_f32())
                        )))
                        .child(
                            div()
                                .font_family(font.clone())
                                .text_sm()
                                .text_color(colors.strong)
                                .debug_selector(|| "try-text".into())
                                .child(SharedString::from(text.clone())),
                        ),
                )
            }
            Trial::Failed(reason) => {
                body = body.child(div().text_xs().text_color(colors.danger).child(SharedString::from(reason.clone())))
            }
            _ => {}
        }
        v_flex()
            .gap_2()
            .child(caption_text(colors, t!("settings-try-it")))
            .child(
                div()
                    .px_4()
                    .py(rems_from_px(14.))
                    .border_1()
                    .border_color(colors.border)
                    .rounded(rems_from_px(8.))
                    .bg(colors.card)
                    .child(body),
            )
            .into_any_element()
    }

    fn toggle_trial(&mut self, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.dictation.trial, Trial::Idle) {
            Trial::Recording { recorder: Some(recorder), generation, .. } => {
                self.finish_trial(recorder, generation, cx)
            }
            // Still opening: pressed again, it is dropped.
            Trial::Recording { recorder: None, .. } => {}
            Trial::Waiting { generation } => self.dictation.trial = Trial::Waiting { generation },
            _ => self.start_trial(cx),
        }
        cx.notify();
    }

    fn start_trial(&mut self, cx: &mut Context<Self>) {
        self.dictation.trials += 1;
        let generation = self.dictation.trials;
        let device = shell::shell(cx).read(cx).settings().microphone.device.clone();
        self.dictation.trial = Trial::Recording { started: Instant::now(), recorder: None, generation };
        // Opened off this thread, as a dictation's is (V3).
        let opening = recorder::open(recorder::open_named, device, Box::new(|| {}));
        cx.spawn(async move |view, cx| {
            let opened = opening.await;
            let _ = view.update(cx, |view, cx| {
                match (&mut view.dictation.trial, opened) {
                    (Trial::Recording { recorder, generation: current, .. }, Ok(opened)) if *current == generation => {
                        *recorder = Some(opened)
                    }
                    (Trial::Recording { generation: current, .. }, Err(error)) if *current == generation => {
                        view.dictation.trial = Trial::Failed(describe_recording(&error))
                    }
                    (_, Ok(opened)) => recorder::drop_off_thread(opened),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_trial(&mut self, recorder: molf_voice::Recorder, generation: u64, cx: &mut Context<Self>) {
        self.dictation.trial = Trial::Waiting { generation };
        let stopping = recorder::stop(recorder, |pcm| molf_voice::wav::wrap(&pcm));
        cx.spawn(async move |view, cx| {
            let recorded = stopping.await;
            let _ = view.update(cx, |view, cx| match recorded {
                Err(error) => {
                    view.dictation.trial = Trial::Failed(describe_recording(&error));
                    cx.notify();
                }
                Ok(audio) => {
                    let started = Instant::now();
                    let weak = cx.weak_entity();
                    shell::later(cx, move |shell, _| {
                        let host = shell.settings_host();
                        let named = shell.daemon_named(host);
                        shell.request(host, Call::Transcribe { audio }, move |_, result, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                if !matches!(view.dictation.trial, Trial::Waiting { generation: g } if g == generation)
                                {
                                    return;
                                }
                                view.dictation.trial = match result {
                                    CallResult::Text { text } => Trial::Done { text, took: started.elapsed() },
                                    CallResult::Error(error) => {
                                        Trial::Failed(crate::errors::describe_on(&error, named.as_deref()))
                                    }
                                    _ => Trial::Failed(t!("error-unknown")),
                                };
                                cx.notify();
                            });
                        });
                    });
                }
            });
        })
        .detach();
    }
}

/// The choice of host is the app's: here only a line that says where it
/// is made.
fn runs_on_elsewhere(colors: Colors, cx: &mut Context<SettingsView>) -> AnyElement {
    h_flex()
        .gap_1()
        .text_xs()
        .text_color(colors.description)
        .child(t!("runs-on-elsewhere"))
        .child(
            div()
                .id("go-runs-on")
                .debug_selector(|| "go-runs-on".into())
                .cursor_pointer()
                .text_color(colors.accent)
                .on_click(cx.listener(|view, _, _, cx| view.go(Section::Microphone, cx)))
                .child(t!("settings-change")),
        )
        .into_any_element()
}

/// The models of one provider: the ones there are, and the file's own when
/// it names another.
fn models_of(known: &[&str], configured: &str) -> Vec<String> {
    let mut models: Vec<String> = known.iter().map(|m| m.to_string()).collect();
    if !models.iter().any(|m| m == configured) {
        models.push(configured.to_string());
    }
    models
}

/// The speech model, Google's and whisper's in one list: picking one picks
/// its provider too.
fn model_picker(colors: Colors, voice: &molf_settings::daemon::Voice) -> impl IntoElement + use<> {
    let whisper = voice.provider == VoiceProvider::Whisper;
    let (model, mark, provider) = if whisper {
        (voice.whisper.model.clone(), "W", t!("settings-model-whisper"))
    } else {
        (voice.gemini.model.clone(), "G", t!("settings-model-google"))
    };
    let shown = h_flex().gap(rems_from_px(10.)).items_center().child(letter(colors, mark, 22.)).child(
        v_flex()
            .min_w_0()
            .child(div().text_sm().child(model))
            .child(div().text_size(rems_from_px(11.)).text_color(colors.description).child(provider)),
    );
    let groups = [
        (
            t!("settings-provider-google"),
            "gemini",
            models_of(GEMINI_MODELS, &voice.gemini.model),
            (!whisper).then(|| voice.gemini.model.clone()),
        ),
        (
            t!("settings-provider-whisper"),
            "whisper",
            models_of(super::whisper::WHISPER_MODELS, &voice.whisper.model),
            whisper.then(|| voice.whisper.model.clone()),
        ),
    ];
    select_tall(colors, "speech-model", 340., 40., shown, move |mut menu, _, _| {
        for (index, (label, provider, models, current)) in groups.iter().enumerate() {
            if index > 0 {
                menu = menu.separator();
            }
            menu = menu.label(label.clone());
            for id in models {
                let (picked, provider) = (id.clone(), *provider);
                menu = menu.item(choice(id.clone(), current.as_ref() == Some(id), move |_, cx| {
                    let picked = picked.clone();
                    with_shell(cx, move |shell, cx| {
                        shell.edit_daemon(
                            vec![
                                daemon_set(&["voice", "provider"], provider),
                                daemon_set(&["voice", provider, "model"], picked),
                            ],
                            cx,
                        )
                    })
                }));
            }
        }
        menu
    })
}
