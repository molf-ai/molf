//! Daemon · Dictation, when the model is whisper on the host (D385): the
//! options that model has — the Python that runs it, the language, where it
//! computes and how precisely, the prompt — and a button that loads it and
//! says where it runs, or plainly what is missing (D386, D387).

use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};
use molf_proto::{Call, CallResult};
use molf_settings::daemon::{Voice, WhisperCompute, WhisperDevice};
use serde_json::Value;

use super::{
    SettingsView, daemon_set,
    widgets::{Colors, card, choice, row, segmented, select, stacked_row},
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::{gui::shell, t};

/// faster-whisper's own names, from the most accurate to the smallest. A
/// repository or a folder is daemon.json's to name, and shown when it is.
pub const WHISPER_MODELS: &[&str] = &["large-v3-turbo", "large-v3", "medium", "small", "base", "tiny"];

const COMPUTE: &[WhisperCompute] = &[
    WhisperCompute::Auto,
    WhisperCompute::Float16,
    WhisperCompute::Int8Float16,
    WhisperCompute::Int8,
    WhisperCompute::Float32,
    WhisperCompute::Bfloat16,
    WhisperCompute::Int8Bfloat16,
    WhisperCompute::Int8Float32,
    WhisperCompute::Int16,
];

pub struct State {
    python: Entity<InputState>,
    spoken: Entity<InputState>,
    prompt: Entity<InputState>,
    check: Check,
    /// Which check an answer is for: a newer one, or another setup since,
    /// makes an older answer nobody's.
    checks: u64,
}

/// "Load now": `PrepareTranscribe` to the host, and what it said, for the
/// setup it was asked with — a change of model makes the answer stale.
enum Check {
    Idle,
    Loading { generation: u64, setup: String },
    Done { said: String, failed: bool, setup: String },
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let python = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-whisper-python-placeholder")));
        let spoken = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-whisper-language-placeholder")));
        let prompt = cx.new(|cx| InputState::new(window, cx));
        for (input, commit) in [
            (&python, SettingsView::commit_python as fn(&mut SettingsView, &mut Context<SettingsView>)),
            (&spoken, SettingsView::commit_spoken),
            (&prompt, SettingsView::commit_prompt),
        ] {
            subscriptions.push(cx.subscribe_in(input, window, move |view, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    commit(view, cx);
                }
            }));
        }
        Self { python, spoken, prompt, check: Check::Idle, checks: 0 }
    }
}

/// What a worker is: an answer about another is stale.
fn setup_of(voice: &Voice) -> String {
    let whisper = &voice.whisper;
    let command = command_line(voice);
    format!("{command}\n{}\n{}\n{}", whisper.model, whisper.device.as_str(), whisper.compute_type.as_str())
}

/// The command as one line to edit: its words with spaces between.
fn command_line(voice: &Voice) -> String {
    voice.whisper.command.as_ref().map(|command| command.words().join(" ")).unwrap_or_default()
}

impl SettingsView {
    fn whisper_voice(&self, cx: &Context<Self>) -> Option<Voice> {
        let shell = shell::shell(cx);
        shell.read(cx).daemon_settings_of(self.about(cx)).map(|daemon| daemon.settings.voice.clone())
    }

    /// The Python as typed: empty is the default, one word a program, more
    /// a program and its arguments. A path with a space in it is
    /// daemon.json's to write.
    fn commit_python(&mut self, cx: &mut Context<Self>) {
        let typed = self.dictation.whisper.python.read(cx).value().trim().to_string();
        let Some(voice) = self.whisper_voice(cx) else { return };
        if typed == command_line(&voice) {
            return;
        }
        let words: Vec<&str> = typed.split_whitespace().collect();
        let value = match words.as_slice() {
            [] => Value::Null,
            [program] => Value::from(*program),
            words => Value::from(words.to_vec()),
        };
        with_shell(cx, move |shell, cx| {
            shell.edit_daemon(vec![daemon_set(&["voice", "whisper", "command"], value)], cx)
        });
    }

    fn commit_spoken(&mut self, cx: &mut Context<Self>) {
        let typed = self.dictation.whisper.spoken.read(cx).value().trim().to_string();
        let Some(voice) = self.whisper_voice(cx) else { return };
        if typed == voice.whisper.language.unwrap_or_default() {
            return;
        }
        let value = if typed.is_empty() { Value::Null } else { Value::String(typed) };
        with_shell(cx, move |shell, cx| {
            shell.edit_daemon(vec![daemon_set(&["voice", "whisper", "language"], value)], cx)
        });
    }

    fn commit_prompt(&mut self, cx: &mut Context<Self>) {
        let typed = self.dictation.whisper.prompt.read(cx).value().trim().to_string();
        let Some(voice) = self.whisper_voice(cx) else { return };
        if typed == voice.whisper.prompt {
            return;
        }
        with_shell(cx, move |shell, cx| {
            shell.edit_daemon(vec![daemon_set(&["voice", "whisper", "prompt"], typed)], cx)
        });
    }

    /// The fields show the file's values unless the person is typing.
    fn follow_file(&self, voice: &Voice, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.dictation.whisper;
        let values = [
            (&state.python, command_line(voice)),
            (&state.spoken, voice.whisper.language.clone().unwrap_or_default()),
            (&state.prompt, voice.whisper.prompt.clone()),
        ];
        for (input, value) in values {
            let typing = input.read(cx).focus_handle(cx).is_focused(window);
            if !typing && input.read(cx).value() != value.as_str() {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
    }

    /// The options card of whisper on the host.
    pub(super) fn whisper_options(
        &mut self,
        colors: Colors,
        voice: &Voice,
        font: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.follow_file(voice, window, cx);
        let state = &self.dictation.whisper;
        let python =
            div().w(rems_from_px(300.)).max_w_full().child(Input::new(&state.python).font_family(font.clone()).small());
        let spoken = div().w(rems_from_px(120.)).child(Input::new(&state.spoken).font_family(font.clone()).small());
        let prompt = Input::new(&state.prompt).small();
        let device = segmented(
            colors,
            "whisper-device",
            vec![
                (WhisperDevice::Auto, t!("settings-whisper-device-auto").into()),
                (WhisperDevice::Cuda, t!("settings-whisper-device-gpu").into()),
                (WhisperDevice::Cpu, t!("settings-whisper-device-cpu").into()),
            ],
            voice.whisper.device,
            |device, _, cx| {
                with_shell(cx, move |shell, cx| {
                    shell.edit_daemon(vec![daemon_set(&["voice", "whisper", "device"], device.as_str())], cx)
                })
            },
        );
        let current = voice.whisper.compute_type;
        let shown: SharedString = match current {
            WhisperCompute::Auto => t!("settings-whisper-compute-auto").into(),
            other => other.as_str().into(),
        };
        let compute = select(colors, "whisper-compute", 160., shown, move |mut menu, _, _| {
            for compute in COMPUTE {
                let label = match compute {
                    WhisperCompute::Auto => t!("settings-whisper-compute-auto"),
                    other => other.as_str().to_string(),
                };
                let picked = compute.as_str();
                menu = menu.item(choice(label, *compute == current, move |_, cx| {
                    with_shell(cx, move |shell, cx| {
                        shell.edit_daemon(vec![daemon_set(&["voice", "whisper", "compute_type"], picked)], cx)
                    })
                }));
            }
            menu
        });
        card(
            colors,
            [
                row(colors, t!("settings-whisper-python"), Some(t!("settings-whisper-python-about").into()), python),
                row(
                    colors,
                    t!("settings-whisper-language"),
                    Some(t!("settings-whisper-language-about").into()),
                    spoken,
                ),
                row(colors, t!("settings-whisper-device"), Some(t!("settings-whisper-device-about").into()), device),
                row(colors, t!("settings-whisper-compute"), Some(t!("settings-whisper-compute-about").into()), compute),
                stacked_row(
                    colors,
                    t!("settings-whisper-prompt"),
                    Some(t!("settings-whisper-prompt-about").into()),
                    prompt,
                ),
                row(
                    colors,
                    t!("settings-vocabulary"),
                    Some(t!("settings-vocabulary-whisper").into()),
                    div()
                        .text_xs()
                        .text_color(colors.success)
                        .child(t!("settings-uses-words", count = voice.vocabulary.len())),
                ),
            ],
        )
        .into_any_element()
    }

    /// "Load now", and what came of it: a row of the model's card.
    pub(super) fn check_row(&self, colors: Colors, voice: &Voice, cx: &mut Context<Self>) -> AnyElement {
        let setup = setup_of(voice);
        let model = voice.whisper.model.clone();
        let (said, failed, loading) = match &self.dictation.whisper.check {
            Check::Loading { setup: asked, .. } if *asked == setup => {
                (t!("settings-whisper-loading", model = model.as_str()), false, true)
            }
            Check::Done { said, failed, setup: asked } if *asked == setup => (said.clone(), *failed, false),
            _ => (t!("settings-whisper-check-about"), false, false),
        };
        // Which of the four it says, for a test to see.
        let state: &'static str = match (loading, failed, &self.dictation.whisper.check) {
            (true, _, _) => "whisper-loading",
            (_, true, _) => "whisper-failed",
            (_, _, Check::Done { setup: asked, .. }) if *asked == setup => "whisper-ready",
            _ => "whisper-unchecked",
        };
        let view = cx.entity();
        let button = Button::new("whisper-check")
            .label(t!("settings-whisper-check"))
            .small()
            .h(rems_from_px(32.))
            .outline()
            .disabled(loading || !voice.enabled)
            .on_click(move |_, _, cx| view.update(cx, |view, cx| view.check_model(cx)));
        let words = div()
            .debug_selector(move || state.into())
            .text_xs()
            .line_height(rems_from_px(17.))
            .text_color(if failed { colors.danger } else { colors.description })
            .child(SharedString::from(said));
        h_flex()
            .min_h(rems_from_px(56.))
            .px_4()
            .py(rems_from_px(10.))
            .gap_4()
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(rems_from_px(2.))
                    .child(div().text_sm().text_color(colors.text).child(t!("settings-whisper-check-title")))
                    .child(words),
            )
            .child(div().flex_none().debug_selector(|| "whisper-check".into()).child(button))
            .into_any_element()
    }

    /// Asks the host to load the model now (D387) and says where it runs,
    /// or what is missing, in the words a failed dictation would use.
    fn check_model(&mut self, cx: &mut Context<Self>) {
        let Some(voice) = self.whisper_voice(cx) else { return };
        self.dictation.whisper.checks += 1;
        let generation = self.dictation.whisper.checks;
        let setup = setup_of(&voice);
        self.dictation.whisper.check = Check::Loading { generation, setup: setup.clone() };
        cx.notify();
        let weak = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            let host = shell.settings_host();
            let named = shell.daemon_named(host);
            shell.request(host, Call::PrepareTranscribe, move |_, result, cx| {
                let _ = weak.update(cx, |view, cx| {
                    if !matches!(view.dictation.whisper.check, Check::Loading { generation: g, .. } if g == generation)
                    {
                        return;
                    }
                    let (said, failed) = match result {
                        CallResult::TranscribeReady { model, device, compute_type } => {
                            let compute = compute_type.unwrap_or_default();
                            let said = match device.as_deref() {
                                Some("cuda") => t!("settings-whisper-ready-gpu", model = model, compute = compute),
                                Some("cpu") => t!("settings-whisper-ready-cpu", model = model, compute = compute),
                                other => t!(
                                    "settings-whisper-ready",
                                    model = model,
                                    device = other.unwrap_or_default().to_string(),
                                    compute = compute
                                ),
                            };
                            (said, false)
                        }
                        CallResult::Error(error) => (crate::errors::describe_on(&error, named.as_deref()), true),
                        _ => (t!("error-unknown"), true),
                    };
                    view.dictation.whisper.check = Check::Done { said, failed, setup };
                    cx.notify();
                });
            });
        });
    }
}
