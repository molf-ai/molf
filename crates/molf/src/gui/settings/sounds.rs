//! The Notifications page's sounds (D380): a row for a finished turn and one
//! for a question, each with its sound, a ▶ and, for a file of the person's,
//! a × back to the default; and one volume for both.

use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::PopupMenuItem,
    slider::{Slider, SliderEvent, SliderState},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, div, prelude::*,
};
use molf_core::attention::Ask;
use molf_settings::gui::{Agent, Notify, Sound};

use super::{
    SettingsView,
    widgets::{Colors, choice, row, select},
    with_shell,
};
use crate::{
    gui::{
        assets::Glyph,
        scale::rems_from_px,
        shell,
        sound::{PLAYS, Sounds},
    },
    t,
};

/// The volume slider, made the first time the page is drawn.
pub struct Volume {
    state: Entity<SliderState>,
    /// `agent.volume` when the slider was last set from it: the file
    /// changed by hand moves the slider; the slider's own write, once it
    /// comes back, does not move it again.
    seen: f32,
    _released: Subscription,
}

impl SettingsView {
    /// A refused write must not leave the slider showing an unsaved volume.
    pub(in crate::gui) fn reset_volume(&mut self, cx: &mut Context<Self>) {
        self.app.volume = None;
        cx.notify();
    }

    #[cfg(test)]
    pub fn volume_for_tests(&self, cx: &App) -> Option<f32> {
        self.app.volume.as_ref().map(|slider| slider.state.read(cx).value().end())
    }

    /// The rows of the page's "How" card that are about sounds.
    pub(super) fn sound_rows(&mut self, colors: Colors, agent: &Agent, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let about = |ask: Ask| match (ask, agent.notify) {
            (_, Notify::Never) => t!("settings-sound-off"),
            (Ask::Done, Notify::Waiting) => t!("settings-sound-off-done"),
            (Ask::Done, _) => t!("settings-sound-done-about"),
            (Ask::Waiting, _) => t!("settings-sound-waiting-about"),
        };
        let mut rows = vec![
            row(
                colors,
                t!("settings-sound-done"),
                Some(about(Ask::Done).into()),
                sound_control(colors, Ask::Done, agent.sounds.done.clone()),
            ),
            row(
                colors,
                t!("settings-sound-waiting"),
                Some(about(Ask::Waiting).into()),
                sound_control(colors, Ask::Waiting, agent.sounds.waiting.clone()),
            ),
        ];
        if PLAYS {
            let volume = self.volume_slider(agent.volume.get(), cx);
            rows.push(row(colors, t!("settings-volume"), Some(t!("settings-volume-about").into()), volume));
        }
        rows
    }

    fn volume_slider(&mut self, volume: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let stale = self.app.volume.as_ref().is_none_or(|slider| (slider.seen - volume).abs() > 1e-4);
        if stale {
            let state = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.05).default_value(volume));
            // Written when let go, not on every step of the drag: a file
            // rewritten sixty times a second wakes every watcher of it.
            let released = cx.subscribe(&state, |_, _, event: &SliderEvent, cx| {
                if let SliderEvent::Release(value) = event {
                    let value = value.end();
                    with_shell(cx, move |shell, cx| shell.set_volume(value, cx));
                }
            });
            self.app.volume = Some(Volume { state, seen: volume, _released: released });
        }
        let state = self.app.volume.as_ref().map(|slider| slider.state.clone()).expect("made above");
        let percent = (state.read(cx).value().end() * 100.0).round() as i64;
        h_flex()
            .gap_3()
            .items_center()
            .child(div().w(rems_from_px(180.)).debug_selector(|| "sound-volume".into()).child(Slider::new(&state)))
            .child(
                div()
                    .w(rems_from_px(40.))
                    .text_sm()
                    .text_right()
                    .debug_selector(|| "sound-volume-value".into())
                    .child(t!("settings-volume-value", percent = percent)),
            )
    }
}

/// The selector's name for a row's parts: `sound-done`, `sound-waiting-play`.
fn id(ask: Ask, part: &str) -> SharedString {
    let ask = match ask {
        Ask::Done => "done",
        Ask::Waiting => "waiting",
    };
    if part.is_empty() { format!("sound-{ask}").into() } else { format!("sound-{ask}-{part}").into() }
}

/// What the list shows for a sound: its words, its name, or its file's name.
fn shown(sound: &Sound) -> String {
    match sound {
        Sound::None => t!("settings-sound-none"),
        Sound::System => t!("settings-sound-system"),
        Sound::Named(name) => name.clone(),
        Sound::File(path) => file_name(path),
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The list, the × of a file, the ▶.
fn sound_control(colors: Colors, ask: Ask, current: Sound) -> impl IntoElement {
    let current = if !PLAYS && current != Sound::None { Sound::System } else { current };
    let pick = move |sound: Sound| {
        move |_: &mut gpui_kit::Window, cx: &mut App| {
            let sound = sound.clone();
            with_shell(cx, move |shell, cx| shell.set_sound(ask, Some(sound), cx))
        }
    };
    let list = {
        let current = current.clone();
        select(colors, id(ask, ""), 200., shown(&current), move |mut menu, _, cx| {
            if PLAYS {
                menu = menu.item(
                    PopupMenuItem::new(t!("settings-sound-choose"))
                        .on_click(move |_, _, cx| with_shell(cx, move |shell, cx| shell.choose_sound(ask, cx))),
                );
                if let Sound::File(path) = &current {
                    menu = menu.item(choice(file_name(path), true, |_, _| {}));
                }
                menu = menu.separator();
            }
            menu = menu
                .item(choice(t!("settings-sound-none"), current == Sound::None, pick(Sound::None)))
                .item(choice(t!("settings-sound-system"), current == Sound::System, pick(Sound::System)));
            if !PLAYS {
                return menu;
            }
            // Read as the list opens: a sound put into ~/Library/Sounds
            // while flof runs is there the next time.
            let names = shell::shell(cx).read(cx).sound_names();
            if !names.is_empty() {
                menu = menu.separator();
            }
            for name in names {
                let on = matches!(&current, Sound::Named(chosen) if chosen.eq_ignore_ascii_case(&name));
                menu = menu.item(choice(name.clone(), on, pick(Sound::Named(name))));
            }
            menu
        })
    };
    // The × keeps its place when there is none, so the two lists stand
    // one under the other whichever row has a file.
    let clear = div().w(rems_from_px(24.)).flex_none().when(matches!(current, Sound::File(_)), |slot| {
        slot.debug_selector(move || id(ask, "clear").into()).child(
            Button::new(id(ask, "clear"))
                .icon(Icon::new(Glyph::X).size_3())
                .ghost()
                .small()
                .tooltip(t!("settings-sound-clear"))
                .accessibility_label(t!("settings-sound-clear"))
                .on_click(move |_, _, cx| with_shell(cx, move |shell, cx| shell.set_sound(ask, None, cx))),
        )
    });
    let play = PLAYS.then(|| {
        div().debug_selector(move || id(ask, "play").into()).child(
            Button::new(id(ask, "play"))
                .icon(Icon::new(Glyph::Play).size_3())
                .rounded_full()
                .small()
                .tooltip(t!("settings-sound-play"))
                .accessibility_label(t!("settings-sound-play"))
                .disabled(!Sounds::can_preview(&current))
                .on_click(move |_, _, cx| with_shell(cx, move |shell, _| shell.preview_sound(ask))),
        )
    });
    h_flex()
        .gap_2()
        .items_center()
        .child(div().debug_selector(move || id(ask, "").into()).child(list))
        .when(PLAYS, |control| control.child(clear))
        .children(play)
}
