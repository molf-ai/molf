//! This app · Keyboard (C13, C6–C10): every command a key can run, the keys
//! that run it now, where it works, a pencil to record new keys and — for a
//! command the person changed — a way back to the shipped ones.
//!
//! The list is the registry's (C10): the commands the palette offers, one
//! row per way to run them. The keys are what the layers say after the
//! person's file, worked out the way GPUI resolves them (`molf_keymap::edit`).
//! A change is a change of `keymap.json` through its syntax tree.
//!
//! Recording takes the next keystroke before anything is bound to it — an
//! interceptor, not a key listener: by the time a listener hears
//! `ctrl-shift-p`, the palette has opened.

use std::sync::Arc;

use gpui_kit::component::{
    Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Subscription, Window,
    div, prelude::*,
};
use molf_keymap::{
    COMMANDS, Loaded,
    edit::{self, Target},
};
use molf_platform::Platform;
use serde_json::Value;

use super::{
    SettingsView, mono,
    widgets::{Colors, key_cap, note},
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::gui::{assets::Glyph, shell};
use crate::t;

/// The page width, pixels at 100 %, below which a command's keys and where
/// they work go under its name (D442): the three columns are 376 wide, and
/// beside them the name keeps about 160.
const COLUMNS_BESIDE: f32 = 600.;

pub struct State {
    search: Entity<InputState>,
    recording: Option<Recording>,
    /// Takes keys away from the bindings while a row records.
    intercept: Option<Subscription>,
}

/// A row waiting for keys, or holding keys that are someone else's.
struct Recording {
    row: usize,
    /// The keys pressed, as written, once there are any.
    keys: Option<String>,
    /// Pressed and refused: why.
    refused: Option<String>,
    /// The command that has these keys now, by name.
    taken_from: Option<String>,
}

/// One row: a command with its arguments, and where it works.
#[derive(Clone)]
struct Row {
    command: &'static str,
    args: Option<Value>,
    context: Option<&'static str>,
    label: String,
}

impl Row {
    fn target(&self) -> Target<'_> {
        Target { command: self.command, args: self.args.as_ref(), context: self.context }
    }
}

fn rows() -> Vec<Row> {
    COMMANDS
        .iter()
        .filter(|spec| spec.palette && matches!(spec.context, None | Some("Terminal")))
        .flat_map(|spec| {
            spec.invocations().into_iter().map(move |invocation| Row {
                command: spec.id,
                args: invocation.args,
                context: spec.context,
                label: crate::i18n::label(invocation.label),
            })
        })
        .collect()
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-keys-search")));
        subscriptions.push(cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        }));
        Self { search, recording: None, intercept: None }
    }

    pub fn cancel_recording(&mut self, cx: &mut Context<SettingsView>) {
        if self.recording.take().is_some() {
            self.intercept = None;
            cx.notify();
        }
    }
}

/// The keys that run `command` in `context` now, as written.
pub fn keys_for(loaded: &Loaded, command: &str, context: Option<&str>) -> Vec<String> {
    edit::keys(loaded, &Target { command, args: None, context })
}

/// A binding's keys as caps: `ctrl-shift-e` is `Ctrl`, `Shift`, `E`. Key
/// names are what is printed on the keys, not words to translate.
pub fn caps(written: &str) -> Vec<String> {
    let mac = Platform::current() == Platform::MacOs;
    let mut out = Vec::new();
    for keystroke in written.split_whitespace() {
        let (modifiers, key) = match keystroke.strip_suffix('-') {
            Some(rest) if rest.is_empty() || rest.ends_with('-') => (rest, "-"),
            _ => keystroke.rsplit_once('-').unwrap_or(("", keystroke)),
        };
        for modifier in modifiers.split('-').filter(|m| !m.is_empty()) {
            out.push(
                match modifier {
                    "ctrl" => "Ctrl",
                    "alt" if mac => "Option",
                    "alt" => "Alt",
                    "shift" => "Shift",
                    "cmd" | "super" | "win" => "Cmd",
                    "secondary" if mac => "Cmd",
                    "secondary" => "Ctrl",
                    "fn" => "Fn",
                    other => other,
                }
                .to_string(),
            );
        }
        out.push(match key {
            "pageup" => "PgUp".to_string(),
            "pagedown" => "PgDn".to_string(),
            "space" => "Space".to_string(),
            "enter" => "Enter".to_string(),
            "escape" => "Esc".to_string(),
            "tab" => "Tab".to_string(),
            "backspace" => "Backspace".to_string(),
            "delete" => "Delete".to_string(),
            "home" => "Home".to_string(),
            "end" => "End".to_string(),
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            other if other.chars().count() == 1 => other.to_uppercase(),
            other => {
                let mut chars = other.chars();
                chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
            }
        });
    }
    out
}

/// Whether a person can type with this key held: then it is not a key for
/// a command. A function key is fine alone.
fn types(keystroke: &gpui_kit::Keystroke) -> bool {
    let function_key = keystroke.key.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok());
    let m = &keystroke.modifiers;
    !(m.control || m.alt || m.platform || m.function || function_key)
}

impl SettingsView {
    fn start_recording(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.keyboard.recording = Some(Recording { row, keys: None, refused: None, taken_from: None });
        let view = cx.weak_entity();
        let here = window.window_handle().window_id();
        self.keyboard.intercept = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != here {
                return;
            }
            let keystroke = event.keystroke.clone();
            // A modifier alone is the start of a chord, not a key.
            if matches!(keystroke.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
                cx.stop_propagation();
                return;
            }
            cx.stop_propagation();
            let _ = view.update(cx, |view, cx| view.recorded(keystroke, cx));
        }));
        cx.notify();
    }

    fn recorded(&mut self, keystroke: gpui_kit::Keystroke, cx: &mut Context<Self>) {
        let Some(recording) = self.keyboard.recording.as_mut() else { return };
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            return self.keyboard.cancel_recording(cx);
        }
        if types(&keystroke) {
            recording.keys = None;
            recording.taken_from = None;
            recording.refused = Some(t!("settings-keys-needs-modifier"));
            return cx.notify();
        }
        let written = keystroke.unparse();
        let shell = shell::shell(cx);
        let loaded = shell.read(cx).keymap().loaded().clone();
        let Ok(canonical) = molf_keymap::canonical(&written, loaded.platform) else {
            recording.refused = Some(t!("settings-keys-not-a-key"));
            return cx.notify();
        };
        let all = rows();
        let Some(row) = all.get(recording.row).cloned() else { return };
        let owner = edit::owner(&loaded, &canonical, row.context)
            .filter(|binding| !(binding.command.as_deref() == Some(row.command) && binding.args == row.args))
            .map(|binding| {
                all.iter()
                    .find(|r| Some(r.command) == binding.command.as_deref() && r.args == binding.args)
                    .map(|r| r.label.clone())
                    .unwrap_or_else(|| binding.command.clone().unwrap_or_default())
            });
        recording.refused = None;
        recording.keys = Some(written.clone());
        recording.taken_from = owner.clone();
        if owner.is_none() {
            self.save_recording(cx);
        }
        cx.notify();
    }

    fn save_recording(&mut self, cx: &mut Context<Self>) {
        let Some(recording) = self.keyboard.recording.take() else { return };
        self.keyboard.intercept = None;
        let (Some(keys), Some(row)) = (recording.keys, rows().get(recording.row).cloned()) else { return };
        let change: crate::gui::shell::config::KeymapChange =
            Arc::new(move |text, loaded| edit::rebind(text, loaded, &row.target(), &keys));
        with_shell(cx, move |shell, cx| shell.edit_keymap(change, cx));
        cx.notify();
    }

    fn reset_row(row: Row, cx: &mut App) {
        let change: crate::gui::shell::config::KeymapChange =
            Arc::new(move |text, loaded| edit::reset(text, loaded, &row.target()));
        with_shell(cx, move |shell, cx| shell.edit_keymap(change, cx));
    }

    /// A row's keys as caps, or — while it records — what is being pressed.
    fn keys_cell(&self, keys: &[String], is_recording: bool, colors: Colors, font: SharedString) -> AnyElement {
        if is_recording {
            let pressed = self.keyboard.recording.as_ref().and_then(|r| r.keys.clone());
            h_flex()
                .h(rems_from_px(24.))
                .px_2()
                .gap(rems_from_px(6.))
                .items_center()
                .border_1()
                .border_color(colors.warning)
                .rounded(rems_from_px(4.))
                .text_xs()
                .text_color(colors.strong)
                .debug_selector(|| "keys-recording".into())
                .child(match pressed {
                    Some(keys) => div().font_family(font.clone()).child(caps(&keys).join(" ")),
                    None => div().text_color(colors.description).child(t!("settings-keys-press")),
                })
                .into_any_element()
        } else {
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(keys.iter().enumerate().flat_map(|(n, key)| {
                    let separator =
                        (n > 0).then(|| div().px_1().text_xs().text_color(colors.faint).child("/").into_any_element());
                    separator
                        .into_iter()
                        .chain(caps(key).into_iter().map(|cap| key_cap(colors, cap, font.clone()).into_any_element()))
                }))
                .into_any_element()
        }
    }

    /// Under the row being recorded: what to do, what was refused, or whose
    /// the keys already are.
    fn recording_note(&self, label: &str, colors: Colors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let recording = self.keyboard.recording.as_ref()?;
        let (message, conflict) = match (&recording.refused, &recording.taken_from, &recording.keys) {
            (Some(reason), _, _) => (reason.clone(), false),
            (None, Some(owner), Some(keys)) => {
                (t!("settings-keys-taken", keys = caps(keys).join(" "), owner = owner.as_str(), command = label), true)
            }
            _ => (t!("settings-keys-recording"), false),
        };
        Some(
            h_flex()
                .px_4()
                .pt_2()
                .pb_3()
                .gap(rems_from_px(10.))
                .items_center()
                .bg(colors.accent.opacity(0.08))
                .text_xs()
                .line_height(rems_from_px(17.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(if conflict { colors.warning } else { colors.description })
                        .child(SharedString::from(message)),
                )
                .child(
                    Button::new("keys-cancel")
                        .label(t!("dialog-cancel"))
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| view.keyboard.cancel_recording(cx))),
                )
                .when(conflict, |this| {
                    this.child(
                        div().debug_selector(|| "keys-save-anyway".into()).child(
                            Button::new("keys-save-anyway")
                                .label(t!("settings-keys-save-anyway"))
                                .primary()
                                .small()
                                .on_click(cx.listener(|view, _, _, cx| view.save_recording(cx))),
                        ),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn keyboard_page(&mut self, colors: Colors, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let loaded = shell.read(cx).keymap().loaded().clone();
        let font = mono(cx);
        let query = self.keyboard.search.read(cx).value().to_lowercase();
        let squash = |text: &str| text.to_lowercase().replace(['-', ' '], "");
        let all = rows();
        let shown: Vec<(usize, Row, Vec<String>, bool)> = all
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let keys = edit::keys(&loaded, &row.target());
                let changed = edit::changed(&loaded, &row.target());
                (index, row, keys, changed)
            })
            .filter(|(_, row, keys, _)| {
                query.is_empty()
                    || row.label.to_lowercase().contains(query.trim())
                    || keys.iter().any(|key| squash(&caps(key).join(" ")).contains(&squash(&query)))
            })
            .collect();

        // The columns beside a command's name took all of a narrow page and
        // left the name a few letters wide: there they go under it (D442).
        let narrow = self.page_width < COLUMNS_BESIDE;
        let header = h_flex()
            .h(rems_from_px(32.))
            .px_4()
            .gap_3()
            .items_center()
            .text_xs()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(colors.description)
            .border_b_1()
            .border_color(colors.border)
            .child(div().flex_1().child(t!("settings-keys-command")))
            .when(!narrow, |this| {
                this.child(div().w(rems_from_px(190.)).child(t!("settings-keys-keys")))
                    .child(div().w(rems_from_px(130.)).child(t!("settings-keys-works")))
                    .child(div().w(rems_from_px(56.)))
            });
        let recording = self.keyboard.recording.as_ref().map(|r| r.row);
        let mut body = v_flex();
        for (position, (index, row, keys, changed)) in shown.into_iter().enumerate() {
            let is_recording = recording == Some(index);
            let keys_cell = self.keys_cell(&keys, is_recording, colors, font.clone());
            let works = match row.context {
                None => t!("settings-keys-everywhere"),
                Some(_) => t!("settings-keys-in-terminal"),
            };
            let reset = changed.then(|| {
                let row = row.clone();
                let selector = format!("keys-reset-{index}");
                div().debug_selector(move || selector.clone()).child(
                    Button::new(("reset-keys", index))
                        .icon(Icon::new(Glyph::RotateCcw).size_3())
                        .ghost()
                        .xsmall()
                        .tooltip(t!("settings-keys-reset"))
                        .accessibility_label(t!("settings-keys-reset"))
                        .on_click(move |_, _, cx| SettingsView::reset_row(row.clone(), cx)),
                )
            });
            let edit = Button::new(("change-keys", index))
                .icon(Icon::new(Glyph::Pencil).size_3())
                .ghost()
                .xsmall()
                .when(is_recording, |this| this.text_color(colors.warning))
                .tooltip(t!("settings-keys-change"))
                .accessibility_label(t!("settings-keys-change"))
                .on_click(cx.listener(move |view, _, window, cx| {
                    if view.keyboard.recording.as_ref().is_some_and(|r| r.row == index) {
                        view.keyboard.cancel_recording(cx);
                    } else {
                        view.start_recording(index, window, cx);
                    }
                }));
            let cells = h_flex()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .map(|this| if narrow { this.flex_1().min_w_0() } else { this.w(rems_from_px(190.)) })
                        .child(keys_cell),
                )
                .child(
                    div()
                        .map(|this| if narrow { this.flex_none() } else { this.w(rems_from_px(130.)) })
                        .text_xs()
                        .text_color(colors.description)
                        .child(works),
                )
                .child(
                    h_flex()
                        .w(rems_from_px(56.))
                        .flex_none()
                        .justify_end()
                        .children(reset)
                        .child(div().debug_selector(move || format!("keys-change-{index}")).child(edit)),
                );
            let command = row.command;
            body = body.child(
                div()
                    .flex()
                    .map(|this| {
                        if narrow {
                            this.flex_col().gap_1().py(rems_from_px(8.))
                        } else {
                            this.flex_row().gap_3().items_center()
                        }
                    })
                    .min_h(rems_from_px(36.))
                    .px_4()
                    .text_sm()
                    .when(position > 0, |this| this.border_t_1().border_color(colors.line))
                    .when(is_recording, |this| this.bg(colors.accent.opacity(0.08)))
                    .debug_selector(move || format!("keys-row-{}", row.command))
                    .child(
                        div()
                            .when(!narrow, |this| this.flex_1().min_w_0())
                            .debug_selector(move || format!("keys-name-{command}"))
                            .child(row.label.clone()),
                    )
                    .child(cells),
            );
            if is_recording {
                body = body.children(self.recording_note(&row.label, colors, cx));
            }
        }
        v_flex()
            .gap_3()
            .child(
                // A search field is a pill (D287).
                Input::new(&self.keyboard.search)
                    .prefix(Icon::new(Glyph::Search).size_3p5())
                    .cleanable(true)
                    .rounded_full(),
            )
            .child(
                v_flex()
                    .border_1()
                    .border_color(colors.border)
                    .rounded(rems_from_px(8.))
                    .bg(colors.card)
                    .overflow_hidden()
                    .child(header)
                    .child(body),
            )
            .child(note(colors, t!("settings-keys-note")))
            .into_any_element()
    }
}
