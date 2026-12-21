//! The window's own pages: Appearance, Terminal, Notifications. Every
//! control here is one key of `settings.json`, written as the palette's
//! theme commands write it — through the syntax tree, comments kept —
//! except Option
//! as Alt on a Mac, which the daemon's engine reads.

use crate::gui::control::control_with_id;
use crate::gui::problems::ConfigFile;
use gpui_kit::component::{Sizable as _, ThemeMode, ThemeRegistry, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Hsla, IntoElement, ParentElement as _, Role, SharedString, Styled as _, Toggled, div,
    prelude::*, px,
};
use molf_settings::{
    Edit,
    daemon::{OptionAsAlt, OptionSide},
    gui::{Bell, Cursor, Mode, Notify, Sound},
};

use super::{
    SettingsView, daemon_set, mono,
    widgets::{self, Colors, card, choice, note, row, section, segmented, select, select_drawn, stepper, switch},
    with_shell,
};
use crate::{
    gui::{
        scale::{self, rems_from_px},
        shell::{self, config::Zoom},
    },
    t,
};

#[derive(Default)]
pub struct State {
    /// "Send test notification" was pressed: the row says what to make of
    /// silence.
    tested: bool,
}

/// Font sizes a person can step through, in points.
const FONT_SIZES: std::ops::RangeInclusive<f32> = 6.0..=72.0;

impl SettingsView {
    pub(super) fn appearance_page(&mut self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let appearance = shell.read(cx).settings().appearance.clone();
        let themes = crate::gui::themes::available(cx);
        let theme_select = |id: &'static str, dark: bool, current: String, cx: &App| {
            let names: Vec<SharedString> = themes
                .iter()
                .filter(|(_, mode)| (*mode == ThemeMode::Dark) == dark)
                .map(|(name, _)| name.clone())
                .collect();
            let shown = h_flex().gap_2().items_center().child(swatches(&current, colors, cx)).child(current.clone());
            select_drawn(colors, id, 260., 32., current.clone().into(), shown, move |mut menu, _, _| {
                for name in &names {
                    let key = if dark { "dark" } else { "light" };
                    let picked = name.to_string();
                    menu = menu.item(choice(name.clone(), *name == current.as_str(), move |_, cx| {
                        let picked = picked.clone();
                        with_shell(cx, move |shell, cx| {
                            shell.edit_settings(vec![Edit::set(&["appearance", key], picked)], cx)
                        })
                    }));
                }
                menu
            })
        };
        let mode = segmented(
            colors,
            "appearance-mode",
            vec![
                (Mode::System, t!("settings-mode-system").into()),
                (Mode::Light, t!("settings-mode-light").into()),
                (Mode::Dark, t!("settings-mode-dark").into()),
            ],
            appearance.mode,
            |mode, _, cx| with_shell(cx, move |shell, cx| shell.select_mode(mode, cx)),
        );
        let languages = crate::i18n::languages();
        let language = appearance.language.clone();
        let shown_language = if language == "system" {
            t!("settings-language-system", language = crate::i18n::autonym(&crate::i18n::current()))
        } else {
            crate::i18n::autonym(&language)
        };
        let language_select = select(colors, "language", 260., shown_language, move |mut menu, _, _| {
            menu = menu.item(choice(t!("settings-language-follow"), language == "system", |_, cx| {
                with_shell(cx, |shell, cx| {
                    shell.edit_settings(vec![Edit::set(&["appearance", "language"], "system")], cx)
                })
            }));
            for tag in &languages {
                let picked = tag.clone();
                menu = menu.item(choice(crate::i18n::autonym(tag), language == *tag, move |_, cx| {
                    let picked = picked.clone();
                    with_shell(cx, move |shell, cx| {
                        shell.edit_settings(vec![Edit::set(&["appearance", "language"], picked)], cx)
                    })
                }));
            }
            menu
        });
        // The same steps as the keys, through the same call: the stepper is
        // the zoom keys under a mouse.
        let percent = (scale::clamp(appearance.zoom.get()) * 100.0).round() as i64;
        let zoom = stepper(
            colors,
            "zoom",
            t!("settings-zoom-value", percent = percent),
            56.,
            |_, _, cx| with_shell(cx, |shell, cx| shell.zoom(Zoom::Out, cx)),
            |_, _, cx| with_shell(cx, |shell, cx| shell.zoom(Zoom::In, cx)),
            mono(cx),
        );
        v_flex()
            .gap_6()
            .child(card(
                colors,
                [
                    self.keyed(
                        ConfigFile::Settings,
                        &["appearance", "mode"],
                        row(colors, t!("settings-mode"), Some(t!("settings-mode-about").into()), mode),
                        colors,
                        cx,
                    ),
                    self.keyed(
                        ConfigFile::Settings,
                        &["appearance", "dark"],
                        row(
                            colors,
                            t!("settings-dark-theme"),
                            Some(t!("settings-dark-theme-about").into()),
                            theme_select("theme-dark", true, appearance.dark.clone(), cx),
                        ),
                        colors,
                        cx,
                    ),
                    self.keyed(
                        ConfigFile::Settings,
                        &["appearance", "light"],
                        row(
                            colors,
                            t!("settings-light-theme"),
                            Some(t!("settings-light-theme-about").into()),
                            theme_select("theme-light", false, appearance.light.clone(), cx),
                        ),
                        colors,
                        cx,
                    ),
                    self.keyed(
                        ConfigFile::Settings,
                        &["appearance", "zoom"],
                        row(colors, t!("settings-zoom"), Some(t!("settings-zoom-about").into()), zoom),
                        colors,
                        cx,
                    ),
                ],
            ))
            .child(card(
                colors,
                [self.keyed(
                    ConfigFile::Settings,
                    &["appearance", "language"],
                    row(colors, t!("settings-language"), Some(t!("settings-language-about").into()), language_select),
                    colors,
                    cx,
                )],
            ))
            .into_any_element()
    }

    pub(super) fn terminal_page(&mut self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let terminal = shell.read(cx).settings().terminal.clone();
        let font = mono(cx);
        let size = terminal.font_size.get();

        let font_select = font_picker(colors, terminal.font_family.clone(), font.clone(), cx);
        let set_size = |size: f32| {
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, cx: &mut App| {
                let size = size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
                with_shell(cx, move |shell, cx| {
                    shell.edit_settings(vec![Edit::set(&["terminal", "font_size"], size)], cx)
                })
            }
        };
        let size_stepper = stepper(
            colors,
            "font-size",
            format_size(size),
            44.,
            set_size(size.floor() - 1.),
            set_size(size.floor() + 1.),
            font.clone(),
        );

        let cursor = cursor_shapes(colors, terminal.cursor, font.clone());

        let preview = self.terminal_preview(colors, &terminal, cx);

        let bell = segmented(
            colors,
            "bell",
            vec![(Bell::Visual, t!("settings-bell-flash").into()), (Bell::None, t!("settings-bell-off").into())],
            terminal.bell,
            |bell, _, cx| {
                with_shell(cx, move |shell, cx| shell.edit_settings(vec![Edit::set(&["terminal", "bell"], bell)], cx))
            },
        );
        let toggle = |id: &'static str, key: &'static str, label: String, on: bool| {
            switch(id, label, on, move |on, _, cx| {
                with_shell(cx, move |shell, cx| shell.edit_settings(vec![Edit::set(&["terminal", key], on)], cx))
            })
        };
        let mut behavior = vec![
            self.keyed(
                ConfigFile::Settings,
                &["terminal", "bell"],
                row(colors, t!("settings-bell"), Some(t!("settings-bell-about").into()), bell),
                colors,
                cx,
            ),
            self.keyed(
                ConfigFile::Settings,
                &["terminal", "copy_on_select"],
                row(
                    colors,
                    t!("settings-copy-on-select"),
                    Some(t!("settings-copy-on-select-about").into()),
                    toggle("copy-on-select", "copy_on_select", t!("settings-copy-on-select"), terminal.copy_on_select),
                ),
                colors,
                cx,
            ),
            self.keyed(
                ConfigFile::Settings,
                &["terminal", "clipboard_write"],
                row(
                    colors,
                    t!("settings-clipboard-write"),
                    Some(t!("settings-clipboard-write-about").into()),
                    toggle(
                        "clipboard-write",
                        "clipboard_write",
                        t!("settings-clipboard-write"),
                        terminal.clipboard_write,
                    ),
                ),
                colors,
                cx,
            ),
            self.keyed(
                ConfigFile::Settings,
                &["terminal", "confirm_multiline_paste"],
                row(
                    colors,
                    t!("settings-confirm-paste"),
                    Some(t!("settings-confirm-paste-about").into()),
                    toggle(
                        "confirm-paste",
                        "confirm_multiline_paste",
                        t!("settings-confirm-paste"),
                        terminal.confirm_multiline_paste,
                    ),
                ),
                colors,
                cx,
            ),
        ];
        behavior.extend(self.option_as_alt(colors, cx));

        v_flex()
            .gap_6()
            .child(section(
                colors,
                t!("settings-text"),
                card(
                    colors,
                    [
                        self.keyed(
                            ConfigFile::Settings,
                            &["terminal", "font_family"],
                            row(colors, t!("settings-font"), Some(t!("settings-font-about").into()), font_select),
                            colors,
                            cx,
                        ),
                        self.keyed(
                            ConfigFile::Settings,
                            &["terminal", "font_size"],
                            row(colors, t!("settings-font-size"), None, size_stepper),
                            colors,
                            cx,
                        ),
                        self.keyed(
                            ConfigFile::Settings,
                            &["terminal", "cursor"],
                            row(colors, t!("settings-cursor"), Some(t!("settings-cursor-about").into()), cursor),
                            colors,
                            cx,
                        ),
                        div().px_4().pb(rems_from_px(14.)).child(preview).into_any_element(),
                    ],
                ),
            ))
            .child(section(colors, t!("settings-behavior"), card(colors, behavior)))
            .into_any_element()
    }

    /// Option as Alt is the daemon's: its engine encodes the keys.
    /// Shown here all the same, where a person looks for it — when the
    /// daemon's machine is a Mac, whatever this one is.
    fn option_as_alt(&self, colors: Colors, cx: &App) -> Option<AnyElement> {
        let host = self.about(cx);
        let shell = shell::shell(cx);
        if shell.read(cx).machine_of(host).os != molf_proto::Os::Macos {
            return None;
        }
        let daemon = shell.read(cx).daemon_settings_of(host)?;
        let current = daemon.settings.terminal.option_as_alt;
        Some(self.keyed(
            ConfigFile::Daemon,
            &["terminal", "option_as_alt"],
            row(
                colors,
                t!("settings-option-as-alt"),
                Some(t!("settings-option-as-alt-about").into()),
                segmented(
                    colors,
                    "option-as-alt",
                    vec![
                        (OptionAsAlt::Both(false), t!("settings-option-off").into()),
                        (OptionAsAlt::Both(true), t!("settings-option-both").into()),
                        (OptionAsAlt::Side(OptionSide::Left), t!("settings-option-left").into()),
                        (OptionAsAlt::Side(OptionSide::Right), t!("settings-option-right").into()),
                    ],
                    current,
                    |value, _, cx| {
                        let value = match value {
                            OptionAsAlt::Both(on) => serde_json::json!(on),
                            OptionAsAlt::Side(OptionSide::Left) => serde_json::json!("left"),
                            OptionAsAlt::Side(OptionSide::Right) => serde_json::json!("right"),
                        };
                        with_shell(cx, move |shell, cx| {
                            shell.edit_daemon(vec![daemon_set(&["terminal", "option_as_alt"], value)], cx)
                        })
                    },
                ),
            ),
            colors,
            cx,
        ))
    }

    /// Two prompts in the terminal's own face and colours, with the cursor
    /// in the chosen shape at the end.
    fn terminal_preview(
        &self,
        colors: Colors,
        terminal: &molf_settings::gui::TerminalLook,
        cx: &App,
    ) -> impl IntoElement {
        let look = crate::gui::look::colors(terminal, cx);
        let rgb = |value: u32| Hsla::from(gpui_kit::rgb(value));
        let (fg, bg) = (rgb(look.foreground), rgb(look.background));
        let (green, blue, dim) = (rgb(look.palette[2]), rgb(look.palette[4]), rgb(look.palette[8]));
        let cursor = match terminal.cursor {
            Cursor::Block => "█",
            Cursor::Bar => "▏",
            Cursor::Underline => "▁",
        };
        let prompt = |command: &'static str| {
            h_flex()
                .child(div().text_color(green).child("~/projects/molf"))
                .child(" ")
                .child(div().text_color(blue).child("main"))
                .child(" ")
                .child(div().text_color(dim).child("❯"))
                .child(" ")
                .child(command)
        };
        v_flex()
            .px(rems_from_px(14.))
            .py_3()
            .rounded(rems_from_px(6.))
            .bg(bg)
            .border_1()
            .border_color(colors.line)
            .font_family(SharedString::from(terminal.font_family.clone()))
            .text_size(rems_from_px(terminal.font_size.get()))
            .line_height(rems_from_px(terminal.font_size.get() * 1.3))
            .text_color(fg)
            .child(prompt("cargo test -p molf-settings"))
            .child(h_flex().child("test layers_merge_objects ... ").child(div().text_color(green).child("ok")))
            .child(prompt("git st").child(cursor))
    }

    pub(super) fn notifications_page(&mut self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let agent = shell.read(cx).settings().agent.clone();
        let options = [
            (Notify::Done, t!("settings-notify-done"), t!("settings-notify-done-about")),
            (Notify::Waiting, t!("settings-notify-waiting"), t!("settings-notify-waiting-about")),
            (Notify::Never, t!("settings-notify-never"), t!("settings-notify-never-about")),
        ];
        let radios =
            options.into_iter().enumerate().map(|(index, (value, label, about))| {
                let on = agent.notify == value;
                control_with_id(("notify", index), Role::RadioButton, label.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .flex()
                    .min_h(rems_from_px(56.))
                    .px_4()
                    .py(rems_from_px(10.))
                    .gap_3()
                    .items_center()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_settings(vec![Edit::set(&["agent", "notify"], value)], cx)
                        })
                    })
                    .child(
                        div()
                            .size(rems_from_px(16.))
                            .flex_none()
                            .rounded_full()
                            .border_color(if on { colors.accent } else { colors.faint })
                            .when(on, |this| this.border_2())
                            .when(!on, |this| this.border_1())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(rems_from_px(6.)).rounded_full().when(on, |this| this.bg(colors.accent))),
                    )
                    .child(v_flex().flex_1().gap(rems_from_px(2.)).child(div().text_sm().child(label)).child(
                        div().text_xs().line_height(rems_from_px(17.)).text_color(colors.description).child(about),
                    ))
                    .into_any_element()
            });
        let sound = select(
            colors,
            "sound",
            240.,
            match agent.sound {
                Sound::Waiting => t!("settings-sound-waiting"),
                Sound::Done => t!("settings-sound-done"),
                Sound::Never => t!("settings-sound-never"),
            },
            move |menu, _, _| {
                let pick = |sound: Sound| {
                    move |_: &mut gpui_kit::Window, cx: &mut App| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_settings(vec![Edit::set(&["agent", "sound"], sound)], cx)
                        })
                    }
                };
                menu.item(choice(t!("settings-sound-waiting"), agent.sound == Sound::Waiting, pick(Sound::Waiting)))
                    .item(choice(t!("settings-sound-done"), agent.sound == Sound::Done, pick(Sound::Done)))
                    .item(choice(t!("settings-sound-never"), agent.sound == Sound::Never, pick(Sound::Never)))
            },
        );
        let attention = switch("attention", t!("settings-attention"), agent.attention, |on, _, cx| {
            with_shell(cx, move |shell, cx| shell.edit_settings(vec![Edit::set(&["agent", "attention"], on)], cx))
        });
        let view = cx.entity();
        let test = gpui_kit::component::button::Button::new("send-test")
            .label(t!("settings-send-test"))
            .small()
            .h(rems_from_px(32.))
            .on_click(move |_, _, cx| {
                view.update(cx, |view, cx| {
                    view.app.tested = true;
                    cx.notify();
                });
                with_shell(cx, |shell, cx| shell.test_notification(cx));
            });
        let tested = if self.app.tested { t!("settings-test-sent") } else { t!("settings-test-about") };
        v_flex()
            .gap_6()
            .child(section(colors, t!("settings-notify-me"), card(colors, radios)))
            .child(
                v_flex()
                    .gap_2()
                    .child(widgets::caption_text(colors, t!("settings-how")))
                    .child(card(
                        colors,
                        [
                            self.keyed(
                                ConfigFile::Settings,
                                &["agent", "sound"],
                                row(colors, t!("settings-sound"), Some(t!("settings-sound-about").into()), sound),
                                colors,
                                cx,
                            ),
                            self.keyed(
                                ConfigFile::Settings,
                                &["agent", "attention"],
                                row(
                                    colors,
                                    t!("settings-attention"),
                                    Some(t!("settings-attention-about").into()),
                                    attention,
                                ),
                                colors,
                                cx,
                            ),
                            row(colors, t!("settings-try-it"), Some(tested.into()), test),
                        ],
                    ))
                    .child(note(colors, t!("settings-notify-note"))),
            )
            .into_any_element()
    }
}

/// `13` rather than `13.0`, `13.5` as it is.
fn format_size(size: f32) -> String {
    if size.fract() == 0.0 { format!("{}", size as i32) } else { format!("{size}") }
}

/// Four colours of a theme, to tell themes apart in a list: its background,
/// its primary, and two of its hues.
fn swatches(name: &str, colors: Colors, cx: &App) -> impl IntoElement {
    let registry = ThemeRegistry::global(cx);
    let config = registry.themes().get(name).cloned();
    let parse = |value: &Option<SharedString>| {
        value.as_ref().and_then(|value| gpui_kit::component::theme::try_parse_color(value).ok())
    };
    let shades: Vec<Hsla> = config
        .map(|config| {
            let c = &config.colors;
            [parse(&c.background), parse(&c.primary), parse(&c.warning), parse(&c.success)]
                .into_iter()
                .flatten()
                .collect()
        })
        .unwrap_or_default();
    h_flex()
        .flex_none()
        .rounded(rems_from_px(3.))
        .overflow_hidden()
        .border_1()
        .border_color(colors.border)
        .children(shades.into_iter().map(|shade| div().w(rems_from_px(10.)).h(rems_from_px(14.)).bg(shade)))
}

/// The terminal's font, from every family the system has, molf's own first.
fn font_picker(colors: Colors, current: String, font: SharedString, cx: &App) -> impl IntoElement + use<> {
    let mut families: Vec<String> = cx.text_system().all_font_names();
    families.sort_by_key(|name| name.to_lowercase());
    families.dedup();
    families.retain(|name| name != crate::gui::fonts::MONO_FAMILY);
    families.insert(0, crate::gui::fonts::MONO_FAMILY.to_string());
    select_drawn(
        colors,
        "font-family",
        200.,
        32.,
        current.clone().into(),
        div().font_family(font.clone()).child(current.clone()),
        move |mut menu, _, _| {
            for family in &families {
                let picked = family.clone();
                menu = menu.item(choice(family.clone(), *family == current, move |_, cx| {
                    let picked = picked.clone();
                    with_shell(cx, move |shell, cx| {
                        shell.edit_settings(vec![Edit::set(&["terminal", "font_family"], picked)], cx)
                    })
                }));
            }
            menu
        },
    )
}

/// The three cursor shapes, each drawn after a little `ls` in the
/// terminal's face.
fn cursor_shapes(colors: Colors, current: Cursor, font: SharedString) -> impl IntoElement + use<> {
    h_flex()
        .flex_none()
        .p(rems_from_px(2.))
        .gap(rems_from_px(2.))
        .rounded(rems_from_px(6.))
        .bg(colors.control)
        .children(
            [
                (Cursor::Block, t!("settings-cursor-block"), 7., 15.),
                (Cursor::Bar, t!("settings-cursor-bar"), 2., 15.),
                (Cursor::Underline, t!("settings-cursor-underline"), 7., 2.),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (shape, label, w, h))| {
                let on = current == shape;
                let fg = if on { colors.strong } else { colors.description };
                control_with_id(("cursor-shape", index), Role::RadioButton, label.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .h(rems_from_px(30.))
                    .px(rems_from_px(10.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(rems_from_px(4.))
                    .cursor_pointer()
                    .text_size(rems_from_px(13.))
                    .text_color(fg)
                    .when(on, |this| this.bg(colors.background))
                    .on_click(move |_, _, cx| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_settings(vec![Edit::set(&["terminal", "cursor"], shape)], cx)
                        })
                    })
                    .child(
                        h_flex()
                            .h(rems_from_px(16.))
                            .items_end()
                            .when(shape != Cursor::Underline, |this| this.items_center())
                            .font_family(font.clone())
                            .text_size(rems_from_px(13.))
                            .text_color(colors.text)
                            .child("ls")
                            .child(div().ml(px(1.)).w(rems_from_px(w)).h(rems_from_px(h)).bg(fg)),
                    )
                    .child(label)
            }),
        )
}
