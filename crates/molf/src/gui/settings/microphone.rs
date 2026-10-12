//! This app · Microphone (C13, V3): which input the window records from,
//! a meter to see it hears, and a check that records five seconds and
//! plays them back. The microphone is the window's — `microphone.device`
//! in settings.json — and nothing of the check leaves this computer.
//!
//! The meter keeps the microphone open only while the page is on screen:
//! it is opened when the page is entered and closed when it is left. The
//! page redraws every frame while it is open, as a meter must; nothing
//! ticks once it is closed (D112).

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement as _, Styled as _, Window, div, px};
use molf_settings::Edit;
use molf_voice::{Recorder, record::Level};

use super::{
    Section, SettingsView, mono,
    widgets::{Colors, caption_text, card, choice, key_cap, row, select},
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::{assets::Glyph, gui::shell, t};

/// How long the check records.
const CHECK: Duration = Duration::from_secs(5);

/// Bars of the recording's picture.
const BARS: usize = 80;

#[derive(Default)]
pub struct State {
    /// The inputs there are, and the default one; `None` until listed.
    devices: Option<(Vec<String>, Option<String>)>,
    /// The meter's own recording: open while the page is.
    meter: Option<Recorder>,
    level: Level,
    /// The meter's reading, eased from frame to frame.
    shown: f32,
    check: Check,
    /// Which opening is the current one: a page left and entered again
    /// must not take the first opening's microphone.
    generation: u64,
}

#[derive(Default)]
enum Check {
    #[default]
    Idle,
    Recording {
        started: Instant,
        recorder: Option<Recorder>,
    },
    Stopping,
    Recorded {
        pcm: Arc<Vec<u8>>,
        bars: Vec<f32>,
        playing: Option<(Instant, Arc<AtomicBool>)>,
    },
    Silent,
    Failed(String),
}

impl State {
    pub fn enter(&mut self, cx: &mut Context<SettingsView>) {
        self.generation += 1;
        let generation = self.generation;
        let device = shell::shell(cx).read(cx).settings().microphone.device.clone();
        let (sender, receiver) = oneshot::channel();
        let spawned = std::thread::Builder::new().name("molf-microphones".into()).spawn(move || {
            let devices = (molf_voice::record::microphones(), molf_voice::record::default_microphone());
            let meter = Recorder::open_named(device.as_deref(), || {});
            let _ = sender.send((devices, meter));
        });
        if spawned.is_err() {
            return;
        }
        cx.spawn(async move |view, cx| {
            let Ok((devices, meter)) = receiver.await else { return };
            let _ = view.update(cx, |view, cx| {
                let state = &mut view.microphone;
                state.devices = Some(devices);
                match meter {
                    Ok(meter) if state.generation == generation && view.section == Section::Microphone => {
                        state.level = meter.level();
                        state.meter = Some(meter);
                    }
                    Ok(meter) => drop_off_thread(meter),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn leave(&mut self, _: &mut Context<SettingsView>) {
        self.generation += 1;
        if let Some(meter) = self.meter.take() {
            drop_off_thread(meter);
        }
        if let Check::Recording { recorder: Some(recorder), .. } = std::mem::take(&mut self.check) {
            drop_off_thread(recorder);
        }
        if let Check::Recorded { playing: Some((_, stop)), .. } = &self.check {
            stop.store(true, std::sync::atomic::Ordering::Release);
        }
        self.level = Level::default();
    }
}

/// Closing a stream can take a moment on CoreAudio: not on the window's
/// thread.
fn drop_off_thread(recorder: Recorder) {
    let _ = std::thread::Builder::new().name("molf-voice-abort".into()).spawn(move || recorder.abort());
}

impl SettingsView {
    pub(super) fn microphone_page(
        &mut self,
        colors: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shell = shell::shell(cx);
        let device = shell.read(cx).settings().microphone.device.clone();
        let voice_off = shell.read(cx).voice_unavailable();
        let font = mono(cx);
        let state = &mut self.microphone;
        let (devices, default) = state.devices.clone().unwrap_or_default();
        let none = state.devices.is_some() && devices.is_empty();

        // The meter moves while the page is open.
        let recording = matches!(state.check, Check::Recording { .. });
        let level = match &state.check {
            Check::Recording { recorder: Some(recorder), .. } => recorder.level().get(),
            _ => state.level.get(),
        };
        let target = (level * 4.0).clamp(0.0, 1.0);
        state.shown += (target - state.shown) * 0.35;
        let live =
            state.meter.is_some() || recording || matches!(state.check, Check::Recorded { playing: Some(_), .. });
        if live {
            window.request_animation_frame();
        }

        let shown_device = match (&device, &default) {
            _ if none => t!("settings-no-microphone"),
            (Some(name), _) => name.clone(),
            (None, Some(default)) => t!("settings-microphone-default", name = default.as_str()),
            (None, None) => t!("settings-microphone-default-none"),
        };
        let listed = devices.clone();
        let current = device.clone();
        let picker = select(colors, "microphone-device", 300., shown_device, move |mut menu, _, _| {
            menu = menu.item(choice(t!("settings-microphone-follow"), current.is_none(), |_, cx| {
                with_shell(cx, |shell, cx| {
                    shell.edit_settings(vec![Edit::set(&["microphone", "device"], serde_json::Value::Null)], cx)
                })
            }));
            for name in &listed {
                let picked = name.clone();
                menu = menu.item(choice(name.clone(), current.as_deref() == Some(name.as_str()), move |_, cx| {
                    let picked = picked.clone();
                    with_shell(cx, move |shell, cx| {
                        shell.edit_settings(vec![Edit::set(&["microphone", "device"], picked)], cx)
                    })
                }));
            }
            menu
        });
        let meter = {
            let filled = state.shown;
            let segments = 32;
            h_flex().w(rems_from_px(300.)).h(rems_from_px(10.)).gap(rems_from_px(2.)).children((0..segments).map(
                move |index| {
                    let on = (index as f32 + 0.5) / segments as f32 <= filled;
                    div().flex_1().h_full().rounded(px(1.)).bg(if on { colors.success } else { colors.control })
                },
            ))
        };
        let device_card = card(
            colors,
            [
                row(
                    colors,
                    t!("settings-microphone"),
                    Some(
                        if none {
                            t!("settings-microphone-none-about")
                        } else {
                            t!("settings-microphone-about-device")
                        }
                        .into(),
                    ),
                    picker,
                ),
                row(colors, t!("settings-input-level"), Some(t!("settings-input-level-about").into()), meter),
            ],
        );

        let check = self.check_block(colors, none, font.clone(), cx);

        let dictate_key =
            super::keyboard::keys_for(shell.read(cx).keymap().loaded(), "voice::Dictate", Some("Terminal"))
                .into_iter()
                .next()
                .map(|keys| super::keyboard::caps(&keys));
        let runs_on = self.runs_on(colors, cx);
        let used_for = card(
            colors,
            [
                Some(row(
                    colors,
                    t!("settings-dictation"),
                    Some(
                        voice_off
                            .map_or_else(
                                || t!("settings-dictation-on"),
                                |why| why.sentence(|| t!("settings-dictation-off")),
                            )
                            .into(),
                    ),
                    h_flex()
                        .gap_3()
                        .items_center()
                        .children(dictate_key.map(|caps| {
                            h_flex().gap_1().children(caps.into_iter().map(|cap| key_cap(colors, cap, font.clone())))
                        }))
                        .child(
                            Button::new("go-dictation")
                                .label(t!("settings-set-up"))
                                .small()
                                .h(rems_from_px(32.))
                                .on_click(cx.listener(|view, _, _, cx| view.go(Section::Dictation, cx))),
                        ),
                )),
                runs_on,
            ]
            .into_iter()
            .flatten(),
        );

        v_flex()
            .gap_6()
            .child(device_card)
            .child(v_flex().gap_2().child(caption_text(colors, t!("settings-check"))).child(check))
            .child(v_flex().gap_2().child(caption_text(colors, t!("settings-used-for"))).child(used_for))
            .into_any_element()
    }

    fn check_block(
        &mut self,
        colors: Colors,
        none: bool,
        font: gpui_kit::SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body: AnyElement = match &self.microphone.check {
            _ if none => v_flex()
                .gap_1()
                .child(div().text_sm().child(t!("settings-no-microphone-found")))
                .child(div().text_xs().text_color(colors.description).child(t!("settings-no-microphone-plug")))
                .into_any_element(),
            Check::Idle => h_flex()
                .gap_4()
                .items_center()
                .child(div().flex_1().text_sm().child(t!("settings-check-about")))
                .child(
                    Button::new("record-test")
                        .icon(Icon::new(Glyph::Mic).size_3p5())
                        .label(t!("settings-record-test"))
                        .primary()
                        .small()
                        .h(rems_from_px(32.))
                        .on_click(cx.listener(|view, _, _, cx| view.start_check(cx))),
                )
                .into_any_element(),
            Check::Recording { started, .. } => {
                let seconds = started.elapsed().as_secs().min(CHECK.as_secs());
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(div().size(rems_from_px(8.)).rounded_full().bg(colors.danger))
                    .child(div().text_sm().text_color(colors.danger).child(t!("settings-recording")))
                    .child(
                        div()
                            .flex_1()
                            .font_family(font)
                            .text_size(rems_from_px(13.))
                            .text_color(colors.description)
                            .child(format!("0:{seconds:02} / 0:{:02}", CHECK.as_secs())),
                    )
                    .child(
                        Button::new("stop-test")
                            .label(t!("settings-try-stop"))
                            .small()
                            .h(rems_from_px(32.))
                            .on_click(cx.listener(|view, _, _, cx| view.stop_check(cx))),
                    )
                    .into_any_element()
            }
            Check::Stopping => {
                div().text_sm().text_color(colors.description).child(t!("settings-check-stopping")).into_any_element()
            }
            Check::Recorded { bars, playing, pcm } => {
                let seconds = pcm.len() as f32 / (molf_voice::SAMPLE_RATE as f32 * 2.0);
                let played = playing
                    .as_ref()
                    .map_or(1.0, |(since, _)| (since.elapsed().as_secs_f32() / seconds.max(0.1)).min(1.0));
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        Button::new("play-test")
                            .icon(Icon::new(Glyph::Play).size_3())
                            .rounded_full()
                            .tooltip(t!("settings-play"))
                            .accessibility_label(t!("settings-play"))
                            .disabled(playing.is_some())
                            .on_click(cx.listener(|view, _, _, cx| view.play_check(cx))),
                    )
                    .child(h_flex().flex_1().h(rems_from_px(28.)).gap(rems_from_px(2.)).items_center().children(
                        bars.iter().enumerate().map(|(index, height)| {
                            let heard = playing.is_some() && (index as f32 / BARS as f32) < played;
                            div()
                                .w(rems_from_px(3.))
                                .flex_none()
                                .rounded(px(1.))
                                .h(rems_from_px((height * 26.0).max(3.0)))
                                .bg(if heard { colors.accent } else { colors.input })
                        }),
                    ))
                    .child(
                        div()
                            .font_family(font)
                            .text_size(rems_from_px(13.))
                            .text_color(colors.description)
                            .child(format!("0:{:02}", seconds.round() as u64)),
                    )
                    .child(
                        Button::new("again-test")
                            .label(t!("settings-again"))
                            .small()
                            .h(rems_from_px(32.))
                            .on_click(cx.listener(|view, _, _, cx| view.start_check(cx))),
                    )
                    .into_any_element()
            }
            Check::Silent | Check::Failed(_) => {
                let (title, about) = match &self.microphone.check {
                    Check::Failed(reason) => (reason.clone(), None),
                    _ => (t!("settings-only-silence"), Some(t!("settings-only-silence-about"))),
                };
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(Icon::new(Glyph::Alert).size_4().text_color(colors.warning))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(div().text_sm().child(title))
                            .children(about.map(|about| div().text_xs().text_color(colors.description).child(about))),
                    )
                    .child(
                        Button::new("again-test")
                            .label(t!("settings-again"))
                            .small()
                            .h(rems_from_px(32.))
                            .on_click(cx.listener(|view, _, _, cx| view.start_check(cx))),
                    )
                    .into_any_element()
            }
        };
        div()
            .p_4()
            .border_1()
            .border_color(colors.border)
            .rounded(rems_from_px(8.))
            .bg(colors.card)
            .child(body)
            .into_any_element()
    }

    fn start_check(&mut self, cx: &mut Context<Self>) {
        // One microphone at a time: the meter's gives way to the check's,
        // whose level the meter then shows.
        if let Some(meter) = self.microphone.meter.take() {
            drop_off_thread(meter);
        }
        self.microphone.check = Check::Recording { started: Instant::now(), recorder: None };
        let generation = self.microphone.generation;
        let device = shell::shell(cx).read(cx).settings().microphone.device.clone();
        let (sender, receiver) = oneshot::channel();
        let spawned = std::thread::Builder::new().name("molf-voice-open".into()).spawn(move || {
            let _ = sender.send(Recorder::open_named(device.as_deref(), || {}));
        });
        if let Err(error) = spawned {
            // Waiting on a thread that never started is a check that records
            // for ever: no recorder ever arrives for Stop to stop.
            self.microphone.check =
                Check::Failed(crate::gui::voice::describe(&molf_voice::Error::MicrophoneOpen(error.to_string())));
            cx.notify();
            return;
        }
        cx.spawn(async move |view, cx| {
            let opened = receiver.await;
            let _ = view.update(cx, |view, cx| {
                let current = view.microphone.generation == generation;
                match (&mut view.microphone.check, opened) {
                    (Check::Recording { recorder, .. }, Ok(Ok(opened))) if current => *recorder = Some(opened),
                    (Check::Recording { .. }, Ok(Err(error))) if current => {
                        view.microphone.check = Check::Failed(crate::gui::voice::describe(&error))
                    }
                    // The opening thread ended without a word — it panicked.
                    // Left in `Recording`, the check would never end: there is
                    // no recorder for the timer's stop to stop.
                    (Check::Recording { .. }, Err(_)) if current => {
                        view.microphone.check = Check::Failed(t!("settings-microphone-check-broke"))
                    }
                    (_, Ok(Ok(opened))) => drop_off_thread(opened),
                    _ => {}
                }
                cx.notify();
            });
            // Five seconds, then the stop a press of Stop would make.
            cx.background_executor().timer(CHECK).await;
            let _ = view.update(cx, |view, cx| {
                if view.microphone.generation == generation {
                    view.stop_check(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn stop_check(&mut self, cx: &mut Context<Self>) {
        let Check::Recording { recorder: Some(_), .. } = &self.microphone.check else { return };
        let Check::Recording { recorder: Some(recorder), .. } =
            std::mem::replace(&mut self.microphone.check, Check::Stopping)
        else {
            return;
        };
        let (sender, receiver) = oneshot::channel();
        let _ = std::thread::Builder::new().name("molf-voice".into()).spawn(move || {
            let _ = sender.send(recorder.stop());
        });
        let generation = self.microphone.generation;
        cx.spawn(async move |view, cx| {
            let stopped = receiver.await.unwrap_or_else(|_| Err(molf_voice::Error::Transport("stopped".into())));
            let _ = view.update(cx, |view, cx| {
                if view.microphone.generation != generation {
                    return;
                }
                view.microphone.check = match stopped {
                    Ok(pcm) if pcm.is_empty() => Check::Silent,
                    Ok(pcm) => Check::Recorded { bars: bars(&pcm), pcm: Arc::new(pcm), playing: None },
                    Err(molf_voice::Error::Silence) => Check::Silent,
                    Err(error) => Check::Failed(crate::gui::voice::describe(&error)),
                };
                // Back to the meter.
                view.microphone.enter_meter_only(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn play_check(&mut self, cx: &mut Context<Self>) {
        let Check::Recorded { pcm, playing, .. } = &mut self.microphone.check else { return };
        let stop = Arc::new(AtomicBool::new(false));
        *playing = Some((Instant::now(), stop.clone()));
        let pcm = pcm.clone();
        let (sender, receiver) = oneshot::channel();
        let _ = std::thread::Builder::new().name("molf-voice-play".into()).spawn(move || {
            let _ = sender.send(molf_voice::play::play(&pcm, stop));
        });
        cx.spawn(async move |view, cx| {
            let played = receiver.await;
            let _ = view.update(cx, |view, cx| {
                if let Check::Recorded { playing, .. } = &mut view.microphone.check {
                    *playing = None;
                }
                if let Ok(Err(error)) = played {
                    view.microphone.check = Check::Failed(crate::gui::voice::describe(&error));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl State {
    /// The meter again, after a check had the microphone.
    fn enter_meter_only(&mut self, cx: &mut Context<SettingsView>) {
        let generation = self.generation;
        let device = shell::shell(cx).read(cx).settings().microphone.device.clone();
        let (sender, receiver) = oneshot::channel();
        let _ = std::thread::Builder::new().name("molf-voice-open".into()).spawn(move || {
            let _ = sender.send(Recorder::open_named(device.as_deref(), || {}));
        });
        cx.spawn(async move |view, cx| {
            let Ok(opened) = receiver.await else { return };
            let _ = view.update(cx, |view, cx| match opened {
                Ok(meter) if view.microphone.generation == generation && view.section == Section::Microphone => {
                    view.microphone.level = meter.level();
                    view.microphone.meter = Some(meter);
                    cx.notify();
                }
                Ok(meter) => drop_off_thread(meter),
                Err(_) => {}
            });
        })
        .detach();
    }
}

/// The recording as bars: the loudest sample of each stretch, 0–1.
fn bars(pcm: &[u8]) -> Vec<f32> {
    let samples: Vec<i16> = pcm.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
    if samples.is_empty() {
        return vec![0.0; BARS];
    }
    let loudest = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(1).max(1) as f32;
    samples
        .chunks(samples.len().div_ceil(BARS))
        .map(|chunk| chunk.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as f32 / loudest)
        .collect()
}
