//! The Settings window (C14), as the macOS design draws it: panes for this
//! Mac — `settings.json` and the keys — and for the daemon — `daemon.json`,
//! which the daemon watches and takes in by itself. Every control writes one
//! key through the same edits that keep the files' comments (S8); nothing
//! here holds a value of its own.

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, FontWeight, Global, Hsla, SharedString,
    Stateful, Window, WindowBounds, WindowOptions, div, point, prelude::*, px, size,
};
use gpui_component::{
    Icon, Root, Sizable as _,
    button::Button,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
};
use molf_keymap::actions::{terminal, voice, workspace};
use molf_proto::{Call, CallResult, DeviceInfo};
use molf_settings::{
    DaemonSettings, Edit,
    daemon::VoiceMode,
    gui::{Bell, Cursor, Mode, Notify},
};

use super::{
    chrome::{Chrome, chrome},
    shell::{self, Shell},
};
use crate::t;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Appearance,
    Terminal,
    Notifications,
    Keyboard,
    Microphone,
    Sessions,
    Agents,
    Dictation,
    Remote,
    Background,
}

const THIS_MAC: [Pane; 5] = [Pane::Appearance, Pane::Terminal, Pane::Notifications, Pane::Keyboard, Pane::Microphone];
const DAEMON: [Pane; 5] = [Pane::Sessions, Pane::Agents, Pane::Dictation, Pane::Remote, Pane::Background];

impl Pane {
    fn title(self) -> String {
        match self {
            Pane::Appearance => t!("settings-appearance"),
            Pane::Terminal => t!("settings-terminal"),
            Pane::Notifications => t!("settings-notifications"),
            Pane::Keyboard => t!("settings-keyboard"),
            Pane::Microphone => t!("settings-microphone"),
            Pane::Sessions => t!("settings-sessions"),
            Pane::Agents => t!("settings-agents"),
            Pane::Dictation => t!("settings-dictation"),
            Pane::Remote => t!("settings-remote"),
            Pane::Background => t!("settings-background"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Pane::Appearance => "molf/settings-appearance.svg",
            Pane::Terminal => "molf/settings-terminal.svg",
            Pane::Notifications => "molf/settings-notifications.svg",
            Pane::Keyboard => "molf/settings-keyboard.svg",
            Pane::Microphone => "molf/settings-microphone.svg",
            Pane::Sessions => "molf/settings-sessions.svg",
            Pane::Agents => "molf/settings-agents.svg",
            Pane::Dictation => "molf/settings-dictation.svg",
            Pane::Remote => "molf/settings-remote.svg",
            Pane::Background => "molf/settings-background.svg",
        }
    }

    /// The tile behind the icon, as System Settings colours them.
    fn tile(self) -> Hsla {
        gpui::rgb(match self {
            Pane::Appearance => 0x5E5CE6,
            Pane::Terminal => 0x3A3A3C,
            Pane::Notifications => 0xFF3B30,
            Pane::Keyboard => 0x8E8E93,
            Pane::Microphone => 0xFF2D55,
            Pane::Sessions => 0x34C759,
            Pane::Agents => 0x0A84FF,
            Pane::Dictation => 0xFF9F0A,
            Pane::Remote => 0x30B0C7,
            Pane::Background => 0x636366,
        })
        .into()
    }

    fn daemon(self) -> bool {
        DAEMON.contains(&self)
    }
}

/// The one Settings window, when it is open.
struct Open(AnyWindowHandle, #[cfg_attr(not(feature = "snapshots"), allow(dead_code))] gpui::WeakEntity<SettingsView>);

impl Global for Open {}

pub fn open(cx: &mut App) {
    if let Some(handle) = cx.try_global::<Open>().map(|open| open.0)
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let bounds = gpui::Bounds::centered(None, size(px(900.), px(640.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(t!("settings-title").into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(21.), px(23.))),
        }),
        app_owns_titlebar_drag: true,
        window_min_size: Some(size(px(720.), px(480.))),
        app_id: Some("molf".to_string()),
        ..Default::default()
    };
    let mut view = None;
    let opened = cx.open_window(options, |window, cx| {
        let settings = cx.new(|cx| SettingsView::new(window, cx));
        view = Some(settings.downgrade());
        cx.new(|cx| Root::new(settings, window, cx))
    });
    match (opened, view) {
        (Ok(handle), Some(view)) => cx.set_global(Open(handle.into(), view)),
        (Err(error), _) => tracing::warn!("the settings window did not open: {error}"),
        _ => {}
    }
}

/// The snapshots' way through the panes, in the order of the sidebar.
#[cfg(feature = "snapshots")]
pub fn show_pane(index: usize, cx: &mut App) {
    let Some(view) = cx.try_global::<Open>().and_then(|open| open.1.upgrade()) else { return };
    let panes: Vec<Pane> = THIS_MAC.iter().chain(DAEMON.iter()).copied().collect();
    if let Some(pane) = panes.get(index).copied() {
        view.update(cx, |view, cx| view.go(pane, cx));
    }
}

struct SettingsView {
    pane: Pane,
    back: Vec<Pane>,
    forward: Vec<Pane>,
    search: Entity<InputState>,
    /// The paired phones, as the daemon last listed them.
    devices: Option<Vec<DeviceInfo>>,
    should_move: bool,
    _subscriptions: Vec<gpui::Subscription>,
}

impl SettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-search")));
        let shell = shell::shell(cx);
        let subscriptions = vec![
            cx.observe(&shell, |_, _, cx| cx.notify()),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.on_release(|_, cx| {
                cx.remove_global::<Open>();
            }),
        ];
        let mut view = SettingsView {
            pane: Pane::Appearance,
            back: Vec::new(),
            forward: Vec::new(),
            search,
            devices: None,
            should_move: false,
            _subscriptions: subscriptions,
        };
        view.list_devices(cx);
        view
    }

    fn go(&mut self, pane: Pane, cx: &mut Context<Self>) {
        if pane != self.pane {
            self.back.push(self.pane);
            self.forward.clear();
            self.pane = pane;
            cx.notify();
        }
    }

    fn list_devices(&mut self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            shell.request(Call::ListDevices, move |_, result, cx| {
                if let CallResult::Devices { devices } = result {
                    let _ = view.update(cx, |view, cx| {
                        view.devices = Some(devices);
                        cx.notify();
                    });
                }
            });
        });
    }

    fn revoke(&mut self, device: DeviceInfo, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &t!("settings-revoke-title", name = device.name.as_str()),
            Some(&t!("settings-revoke-body")),
            &[gpui::PromptButton::cancel(t!("dialog-cancel")), gpui::PromptButton::new(t!("settings-revoke-ok"))],
            cx,
        );
        let fingerprint = device.fingerprint.clone();
        cx.spawn(async move |view, cx| {
            if let Ok(1) = answer.await {
                let _ = view.update(cx, move |_, cx| {
                    let view = cx.weak_entity();
                    shell::later(cx, move |shell, _| {
                        shell.request(Call::RevokeDevice { fingerprint }, move |shell, result, cx| {
                            if let CallResult::Error(error) = result {
                                shell.notice(crate::errors::describe(&error), cx);
                            }
                            let _ = view.update(cx, |view, cx| view.list_devices(cx));
                        });
                    });
                });
            }
        })
        .detach();
    }
}

fn set(edits: Vec<Edit>, cx: &mut App) {
    shell::later(cx, move |shell, cx| shell.edit_settings(edits, cx));
}

fn set_daemon(edits: Vec<Edit>, cx: &mut App) {
    shell::later(cx, move |shell, cx| shell.edit_daemon(edits, cx));
}

// ── Rows and controls ───────────────────────────────────────────────────
//
// One card of rows, as the design has it: a label and, under it, a line
// that explains; the control at the end.

struct Group {
    header: Option<String>,
    rows: Vec<AnyElement>,
    footer: Option<String>,
}

fn group(header: Option<String>, rows: Vec<AnyElement>, footer: Option<String>) -> Group {
    Group { header, rows, footer }
}

fn draw_group(group: Group, c: &Chrome) -> AnyElement {
    let count = group.rows.len();
    let headless = group.header.is_none();
    div()
        .flex()
        .flex_col()
        .children(group.header.map(|header| {
            div().pt(px(14.)).pb(px(6.)).px(px(4.)).text_size(px(13.)).font_weight(FontWeight::BOLD).child(header)
        }))
        .when(headless, |d| d.pt(px(14.)))
        .child(div().flex().flex_col().rounded(px(10.)).bg(c.card).border_1().border_color(c.card_edge).children(
            group.rows.into_iter().enumerate().map(|(i, row)| {
                div()
                    .relative()
                    .child(row)
                    .when(i + 1 < count, |d| {
                        d.child(div().absolute().left(px(12.)).right(px(12.)).bottom_0().h(px(1.)).bg(c.card_edge))
                    })
                    .into_any_element()
            }),
        ))
        .children(group.footer.map(|footer| {
            div().mt(px(6.)).mx(px(12.)).text_size(px(11.)).line_height(px(15.)).text_color(c.secondary).child(footer)
        }))
        .into_any_element()
}

fn row(label: impl Into<SharedString>, detail: Option<(String, Hsla)>, control: Option<AnyElement>) -> AnyElement {
    div()
        .min_h(px(38.))
        .px(px(12.))
        .py(px(7.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(px(13.)).line_height(px(17.)).child(label.into()))
                .children(
                    detail.map(|(text, color)| {
                        div().text_size(px(11.)).line_height(px(14.)).text_color(color).child(text)
                    }),
                ),
        )
        .children(control)
        .into_any_element()
}

fn value(text: impl Into<SharedString>, c: &Chrome) -> AnyElement {
    div().flex_none().text_color(c.secondary).child(text.into()).into_any_element()
}

/// Two or three choices side by side, the chosen one raised.
fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    chosen: T,
    choices: Vec<(T, String)>,
    pick: impl Fn(T, &mut App) + 'static,
    c: &Chrome,
) -> AnyElement {
    let pick = std::rc::Rc::new(pick);
    div()
        .id(id)
        .h(px(24.))
        .p(px(2.))
        .flex()
        .gap(px(2.))
        .rounded(px(7.))
        .bg(c.control)
        .children(choices.into_iter().enumerate().map(|(i, (choice, label))| {
            let on = choice == chosen;
            let pick = pick.clone();
            div()
                .id((id, i))
                .h(px(20.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .text_size(px(12.))
                .when(on, |d| d.bg(c.segment).font_weight(FontWeight::SEMIBOLD).shadow_sm())
                .child(label)
                .on_click(move |_, _, cx| pick(choice, cx))
        }))
        .into_any_element()
}

/// One entry of a pop-up: its label, whether it is the value now, and what
/// choosing it writes.
type Choice = (String, bool, Box<dyn Fn(&mut App)>);

/// A pop-up button: the value and its chevrons, the choices in a menu.
fn popup(id: &'static str, shown: impl Into<SharedString>, choices: Vec<Choice>) -> AnyElement {
    let choices = std::rc::Rc::new(choices);
    Button::new(id)
        .label(shown)
        .small()
        .child(gpui_component::Icon::default().path("molf/chevrons-up-down.svg").xsmall())
        .dropdown_menu(move |mut menu, _, _| {
            for (i, (label, checked, _)) in choices.iter().enumerate() {
                let choices = choices.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.clone()).checked(*checked).on_click(move |_, _, cx| (choices[i].2)(cx)),
                );
            }
            menu
        })
        .into_any_element()
}

/// A switch as macOS draws one: the track in the accent when on, a white
/// thumb either way.
fn toggle(id: &'static str, on: bool, flip: impl Fn(bool, &mut App) + 'static) -> AnyElement {
    div()
        .id(id)
        .w(px(38.))
        .h(px(22.))
        .flex_none()
        .p(px(2.))
        .flex()
        .when(on, |d| d.justify_end())
        .rounded_full()
        .bg(if on { Hsla::from(gpui::rgb(0x0A84FF)) } else { Hsla::from(gpui::rgba(0x7878805C)) })
        .child(div().size(px(18.)).rounded_full().bg(gpui::white()).shadow_sm())
        .on_click(move |_, _, cx| flip(!on, cx))
        .into_any_element()
}

fn button(id: &'static str, label: String, click: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    Button::new(id).label(label).small().on_click(move |_, window, cx| click(window, cx)).into_any_element()
}

fn radio(id: &'static str, on: bool, pick: impl Fn(&mut App) + 'static, c: &Chrome) -> AnyElement {
    div()
        .id(id)
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .when(on, |d| d.bg(c.dot))
        .when(!on, |d| d.border_1().border_color(c.segment))
        .children(on.then(|| div().size(px(6.)).rounded_full().bg(c.on_selection)))
        .on_click(move |_, _, cx| pick(cx))
        .into_any_element()
}

/// The size of the terminal's text: a field and a pair of arrows.
fn stepper(
    id: &'static str,
    shown: String,
    up: impl Fn(&mut App) + 'static,
    down: impl Fn(&mut App) + 'static,
    c: &Chrome,
) -> AnyElement {
    let arrow = |which: usize, path: &'static str| {
        div()
            .id((id, which))
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::empty().path(path).size(px(9.)).text_color(c.text))
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .min_w(px(34.))
                .h(px(22.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_end()
                .rounded(px(5.))
                .bg(c.field)
                .border_1()
                .border_color(c.card_edge)
                .child(shown),
        )
        .child(
            div()
                .w(px(14.))
                .h(px(22.))
                .flex()
                .flex_col()
                .rounded(px(4.))
                .bg(c.control)
                .overflow_hidden()
                .child(arrow(0, "molf/chevron-up.svg").on_click(move |_, _, cx| up(cx)))
                .child(arrow(1, "molf/chevron-down.svg").on_click(move |_, _, cx| down(cx))),
        )
        .into_any_element()
}

fn keys(caps: Vec<String>, c: &Chrome) -> AnyElement {
    div()
        .flex()
        .gap(px(4.))
        .children(caps.into_iter().map(|cap| {
            div()
                .min_w(px(22.))
                .h(px(22.))
                .px(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .bg(c.control)
                .text_size(px(12.))
                .child(cap)
        }))
        .into_any_element()
}

/// A key as caps: each modifier its own, then the key.
fn caps(keystroke: &gpui::Keystroke) -> Vec<String> {
    let m = &keystroke.modifiers;
    let mut caps: Vec<String> = [(m.control, "⌃"), (m.alt, "⌥"), (m.shift, "⇧"), (m.platform, "⌘")]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, symbol)| symbol.to_string())
        .collect();
    let mut plain = keystroke.clone();
    plain.modifiers = Default::default();
    caps.push(super::palette::key_label(&plain));
    caps
}

// ── Panes ──────────────────────────────────────────────────────────────

impl SettingsView {
    fn pane(&self, cx: &Context<Self>) -> Vec<Group> {
        let c = chrome(cx);
        let shell_entity = shell::shell(cx);
        let shell: &Shell = shell_entity.read(cx);
        let daemon: &DaemonSettings = shell.daemon_settings();
        let gui = shell.settings();
        match self.pane {
            Pane::Appearance => {
                let themes = crate::themes::available(cx);
                let pick_theme = |dark: bool| -> Vec<Choice> {
                    let current = if dark { gui.appearance.dark.clone() } else { gui.appearance.light.clone() };
                    themes
                        .iter()
                        .filter(|(_, mode)| mode.is_dark() == dark)
                        .map(|(name, _)| {
                            let name = name.to_string();
                            let key = if dark { "dark" } else { "light" };
                            let chosen = name == current;
                            let edit = name.clone();
                            let pick: Box<dyn Fn(&mut App)> =
                                Box::new(move |cx| set(vec![Edit::set(&["appearance", key], edit.clone())], cx));
                            (name, chosen, pick)
                        })
                        .collect()
                };
                vec![group(
                    None,
                    vec![
                        row(
                            t!("settings-appearance"),
                            None,
                            Some(segmented(
                                "mode",
                                gui.appearance.mode,
                                vec![
                                    (Mode::System, t!("menu-appearance-system")),
                                    (Mode::Light, t!("menu-appearance-light")),
                                    (Mode::Dark, t!("menu-appearance-dark")),
                                ],
                                |mode, cx| set(vec![Edit::set(&["appearance", "mode"], mode)], cx),
                                c,
                            )),
                        ),
                        row(
                            t!("settings-dark-theme"),
                            None,
                            Some(popup("dark-theme", gui.appearance.dark.clone(), pick_theme(true))),
                        ),
                        row(
                            t!("settings-light-theme"),
                            None,
                            Some(popup("light-theme", gui.appearance.light.clone(), pick_theme(false))),
                        ),
                    ],
                    Some(t!("settings-appearance-note")),
                )]
            }
            Pane::Terminal => {
                let size = gui.terminal.font_size.get().round() as u32;
                let fonts = monospace_fonts(cx);
                let font = gui.terminal.font_family.clone();
                let font_choices = fonts
                    .into_iter()
                    .map(|name| {
                        let chosen = name == font;
                        let edit = name.clone();
                        let pick: Box<dyn Fn(&mut App)> =
                            Box::new(move |cx| set(vec![Edit::set(&["terminal", "font_family"], edit.clone())], cx));
                        (name, chosen, pick)
                    })
                    .collect();
                let bell = gui.terminal.bell;
                let bell_label = match bell {
                    Bell::Visual => t!("settings-bell-flash"),
                    Bell::None => t!("settings-bell-nothing"),
                };
                let bell_choices: Vec<Choice> =
                    [(Bell::Visual, t!("settings-bell-flash")), (Bell::None, t!("settings-bell-nothing"))]
                        .into_iter()
                        .map(|(choice, label)| {
                            let pick: Box<dyn Fn(&mut App)> =
                                Box::new(move |cx| set(vec![Edit::set(&["terminal", "bell"], choice)], cx));
                            (label, choice == bell, pick)
                        })
                        .collect();
                let paste = gui.terminal.confirm_multiline_paste;
                vec![
                    group(
                        Some(t!("settings-text")),
                        vec![
                            row(t!("settings-font"), None, Some(popup("font", font.clone(), font_choices))),
                            row(
                                t!("settings-size"),
                                None,
                                Some(stepper(
                                    "size",
                                    size.to_string(),
                                    move |cx| set(vec![Edit::set(&["terminal", "font_size"], (size + 1).min(24))], cx),
                                    move |cx| {
                                        set(
                                            vec![Edit::set(&["terminal", "font_size"], size.saturating_sub(1).max(9))],
                                            cx,
                                        )
                                    },
                                    c,
                                )),
                            ),
                        ],
                        None,
                    ),
                    group(
                        Some(t!("settings-cursor")),
                        vec![row(
                            t!("settings-shape"),
                            None,
                            Some(segmented(
                                "cursor",
                                gui.terminal.cursor,
                                vec![
                                    (Cursor::Block, t!("settings-cursor-block")),
                                    (Cursor::Bar, t!("settings-cursor-bar")),
                                    (Cursor::Underline, t!("settings-cursor-underline")),
                                ],
                                |cursor, cx| set(vec![Edit::set(&["terminal", "cursor"], cursor)], cx),
                                c,
                            )),
                        )],
                        Some(t!("settings-cursor-note")),
                    ),
                    group(
                        None,
                        vec![
                            row(t!("settings-bell"), None, Some(popup("bell", bell_label, bell_choices))),
                            row(
                                t!("settings-paste"),
                                None,
                                Some(toggle("paste", paste, |on, cx| {
                                    set(vec![Edit::set(&["terminal", "confirm_multiline_paste"], on)], cx)
                                })),
                            ),
                        ],
                        Some(t!("settings-paste-note")),
                    ),
                ]
            }
            Pane::Notifications => {
                let notify = gui.agent.notify;
                let radio_row = |id: &'static str, choice: Notify, label: String, detail: String| {
                    div()
                        .flex()
                        .items_center()
                        .pl(px(12.))
                        .child(radio(
                            id,
                            notify == choice,
                            move |cx| set(vec![Edit::set(&["agent", "notify"], choice)], cx),
                            c,
                        ))
                        .child(div().flex_1().child(row(label, Some((detail, c.secondary)), None)))
                        .into_any_element()
                };
                let per_agent = |name: &'static str, label: String| {
                    let current = gui.agent.per_agent.get(name).copied().flatten();
                    let shown = match current {
                        None => t!("settings-same-as-above"),
                        Some(Notify::Done) => t!("settings-notify-done-short"),
                        Some(Notify::Waiting) => t!("settings-notify-waiting-short"),
                        Some(Notify::Never) => t!("settings-notify-never"),
                    };
                    let choices: Vec<Choice> = [
                        (None, t!("settings-same-as-above")),
                        (Some(Notify::Done), t!("settings-notify-done-short")),
                        (Some(Notify::Waiting), t!("settings-notify-waiting-short")),
                        (Some(Notify::Never), t!("settings-notify-never")),
                    ]
                    .into_iter()
                    .map(|(choice, label)| {
                        let pick: Box<dyn Fn(&mut App)> =
                            Box::new(move |cx| set(vec![Edit::set(&["agent", "per_agent", name], choice)], cx));
                        (label, choice == current, pick)
                    })
                    .collect();
                    row(label, None, Some(popup(name, shown, choices)))
                };
                vec![
                    group(
                        Some(t!("settings-notify-me")),
                        vec![
                            radio_row(
                                "notify-done",
                                Notify::Done,
                                t!("settings-notify-done"),
                                t!("settings-notify-done-desc"),
                            ),
                            radio_row(
                                "notify-waiting",
                                Notify::Waiting,
                                t!("settings-notify-waiting"),
                                t!("settings-notify-waiting-desc"),
                            ),
                            radio_row(
                                "notify-never",
                                Notify::Never,
                                t!("settings-notify-never"),
                                t!("settings-notify-never-desc"),
                            ),
                        ],
                        Some(t!("settings-notify-note")),
                    ),
                    group(
                        Some(t!("settings-per-agent")),
                        vec![
                            per_agent("claude", t!("settings-agent-claude")),
                            per_agent("codex", t!("settings-agent-codex")),
                        ],
                        None,
                    ),
                ]
            }
            Pane::Keyboard => {
                let bindings = cx.key_bindings();
                let bindings = bindings.borrow();
                let listed: [(&dyn gpui::Action, String); 9] = [
                    (&workspace::NewTerminal, crate::i18n::label("cmd-workspace-new-terminal")),
                    (&workspace::CloseTab, crate::i18n::label("cmd-workspace-close-tab")),
                    (&workspace::SplitRight, crate::i18n::label("cmd-workspace-split-right")),
                    (&workspace::SplitDown, crate::i18n::label("cmd-workspace-split-down")),
                    (&workspace::CommandPalette, crate::i18n::label("cmd-workspace-command-palette")),
                    (&workspace::SwitchSession, crate::i18n::label("cmd-workspace-switch-session")),
                    (&voice::Dictate, crate::i18n::label("cmd-voice-dictate")),
                    (&terminal::Find, crate::i18n::label("cmd-terminal-find")),
                    (&workspace::DetachTab, crate::i18n::label("cmd-workspace-detach-tab")),
                ];
                let rows = listed
                    .into_iter()
                    .map(|(action, label)| {
                        let shown = bindings
                            .bindings_for_action(action)
                            .last()
                            .and_then(|binding| binding.keystrokes().first().map(|k| caps(k.inner())));
                        row(
                            label,
                            None,
                            Some(shown.map_or_else(|| value(t!("settings-no-key"), c), |caps| keys(caps, c))),
                        )
                    })
                    .collect();
                vec![group(None, rows, Some(t!("settings-keyboard-note")))]
            }
            Pane::Microphone => vec![group(
                None,
                vec![row(t!("settings-input"), None, Some(value(t!("settings-input-default"), c)))],
                Some(t!("settings-microphone-note")),
            )],
            Pane::Sessions => {
                let shells = login_shells();
                let current = daemon.terminal.shell.as_ref().map(|program| program.as_str().to_string());
                let login_name =
                    std::env::var("SHELL").ok().and_then(|path| path.rsplit('/').next().map(str::to_string));
                let login = t!("settings-login-shell", name = login_name.unwrap_or_else(|| "zsh".to_string()));
                let shown = current.clone().unwrap_or_else(|| login.clone());
                let mut choices: Vec<Choice> = vec![(
                    login,
                    current.is_none(),
                    Box::new(|cx| set_daemon(vec![Edit::set(&["terminal", "shell"], Option::<String>::None)], cx)),
                )];
                for path in shells {
                    let chosen = current.as_deref() == Some(path.as_str());
                    let edit = path.clone();
                    choices.push((
                        path,
                        chosen,
                        Box::new(move |cx| set_daemon(vec![Edit::set(&["terminal", "shell"], edit.clone())], cx)),
                    ));
                }
                let lines = daemon.terminal.scrollback;
                let scrollback: Vec<Choice> = [1_000u32, 5_000, 10_000, 50_000, 100_000]
                    .into_iter()
                    .map(|n| {
                        let pick: Box<dyn Fn(&mut App)> =
                            Box::new(move |cx| set_daemon(vec![Edit::set(&["terminal", "scrollback"], n)], cx));
                        (t!("settings-scrollback-lines", lines = n), n == lines, pick)
                    })
                    .collect();
                vec![group(
                    None,
                    vec![
                        row(t!("settings-new-sessions"), None, Some(popup("shell", shown, choices))),
                        row(
                            t!("settings-scrollback"),
                            None,
                            Some(popup("scrollback", t!("settings-scrollback-lines", lines = lines), scrollback)),
                        ),
                    ],
                    Some(t!("settings-scrollback-note")),
                )]
            }
            Pane::Agents => {
                let running = |name: &str| {
                    shell.sessions().iter().filter(|s| s.agent.as_ref().is_some_and(|a| a.name == name)).count()
                };
                let names_prompt = daemon.sessions.names_from_prompt;
                let names_agent = daemon.sessions.names_from_agent;
                let found: Vec<AnyElement> =
                    [("claude", t!("settings-agent-claude")), ("codex", t!("settings-agent-codex"))]
                        .into_iter()
                        .filter(|(name, _)| running(name) > 0)
                        .map(|(name, label)| {
                            row(
                                label,
                                Some((t!("settings-agent-sessions", count = running(name)), c.secondary)),
                                Some(value(name, c)),
                            )
                        })
                        .collect();
                let mut groups = vec![group(
                    Some(t!("settings-every-agent")),
                    vec![
                        row(
                            t!("settings-names-from-prompt"),
                            None,
                            Some(toggle("names-prompt", names_prompt, |on, cx| {
                                set_daemon(vec![Edit::set(&["sessions", "names_from_prompt"], on)], cx)
                            })),
                        ),
                        row(
                            t!("settings-names-from-agent"),
                            None,
                            Some(toggle("names-agent", names_agent, |on, cx| {
                                set_daemon(vec![Edit::set(&["sessions", "names_from_agent"], on)], cx)
                            })),
                        ),
                    ],
                    None,
                )];
                if !found.is_empty() {
                    groups.push(group(Some(t!("settings-agents-running")), found, Some(t!("settings-agents-note"))));
                }
                groups
            }
            Pane::Dictation => {
                let voice = &daemon.voice;
                let key = voice.gemini.api_key.as_deref().map(mask).unwrap_or_else(|| t!("settings-api-key-none"));
                let languages =
                    if voice.languages.is_empty() { t!("settings-languages-auto") } else { voice.languages.join(", ") };
                let open_daemon_file = |window: &mut Window, cx: &mut App| {
                    let _ = window;
                    shell::later(cx, |shell, cx| {
                        let window = shell.active_window();
                        let path = shell.dirs().daemon_file();
                        shell.show_windows(cx);
                        shell.open_config_file(path, window, cx);
                    })
                };
                vec![
                    group(
                        None,
                        vec![row(
                            t!("settings-dictation"),
                            None,
                            Some(toggle("dictation", voice.enabled, |on, cx| {
                                set_daemon(vec![Edit::set(&["voice", "enabled"], on)], cx)
                            })),
                        )],
                        Some(t!("settings-dictation-note")),
                    ),
                    group(
                        Some(t!("settings-speech-model")),
                        vec![
                            row(t!("settings-model"), None, Some(value(voice.gemini.model.clone(), c))),
                            row(
                                t!("settings-api-key"),
                                None,
                                Some(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(value(key, c))
                                        .child(button("api-key", t!("settings-change"), |window, cx| {
                                            ask_api_key(window, cx)
                                        }))
                                        .into_any_element(),
                                ),
                            ),
                            row(
                                t!("settings-clean-up"),
                                None,
                                Some(segmented(
                                    "clean-up",
                                    voice.mode,
                                    vec![
                                        (VoiceMode::Smart, t!("settings-smart")),
                                        (VoiceMode::Verbatim, t!("settings-verbatim")),
                                    ],
                                    |mode, cx| set_daemon(vec![Edit::set(&["voice", "mode"], mode)], cx),
                                    c,
                                )),
                            ),
                            row(
                                t!("settings-languages"),
                                None,
                                Some(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(value(languages, c))
                                        .child(button("languages", t!("settings-edit"), open_daemon_file))
                                        .into_any_element(),
                                ),
                            ),
                            row(
                                t!("settings-vocabulary"),
                                None,
                                Some(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(value(
                                            t!("settings-vocabulary-words", count = voice.vocabulary.len()),
                                            c,
                                        ))
                                        .child(button("vocabulary", t!("settings-edit"), open_daemon_file))
                                        .into_any_element(),
                                ),
                            ),
                        ],
                        Some(t!("settings-dictation-footer")),
                    ),
                ]
            }
            Pane::Remote => {
                let remote = &daemon.remote;
                let interfaces: Vec<AnyElement> = remote
                    .listen
                    .iter()
                    .map(|entry| {
                        let (label, shown) = match molf_daemon::ListenSpec::parse(entry) {
                            Ok(spec @ molf_daemon::ListenSpec::Interface { .. }) => {
                                let name = entry.rsplit_once(':').map_or(entry.as_str(), |(name, _)| name).to_string();
                                let addrs: Vec<String> = spec
                                    .resolve(&molf_daemon::SystemAddresses)
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect();
                                (name, if addrs.is_empty() { t!("settings-no-address") } else { addrs.join(", ") })
                            }
                            Ok(molf_daemon::ListenSpec::Address(addr)) => (addr.ip().to_string(), addr.to_string()),
                            Err(_) => (entry.clone(), t!("settings-not-an-address")),
                        };
                        row(label, None, Some(value(shown, c)))
                    })
                    .collect();
                let mut devices: Vec<AnyElement> = self
                    .devices
                    .iter()
                    .flatten()
                    .map(|device| {
                        let short = crate::devices::short(&device.fingerprint);
                        let detail = format!("{short} · {}", crate::devices::dates(device));
                        let revoked = device.clone();
                        let revoke = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                            this.revoke(revoked.clone(), window, cx)
                        });
                        row(
                            device.name.clone(),
                            Some((detail, c.secondary)),
                            Some(
                                Button::new(SharedString::from(format!("revoke-{}", device.fingerprint)))
                                    .label(t!("settings-revoke"))
                                    .small()
                                    .on_click(revoke)
                                    .into_any_element(),
                            ),
                        )
                    })
                    .collect();
                devices.push(row(
                    t!("settings-add-phone"),
                    None,
                    Some(button("pair", crate::i18n::label("cmd-daemon-pair-phone"), |_, cx| {
                        shell::later(cx, |shell, cx| shell.pair_phone(cx))
                    })),
                ));
                let mut groups = vec![group(
                    None,
                    vec![row(
                        t!("settings-listen"),
                        None,
                        Some(toggle("listen", remote.enabled, |on, cx| {
                            set_daemon(vec![Edit::set(&["remote", "enabled"], on)], cx)
                        })),
                    )],
                    Some(t!("settings-listen-note")),
                )];
                if !interfaces.is_empty() {
                    groups.push(group(Some(t!("settings-interfaces")), interfaces, None));
                }
                groups.push(group(Some(t!("settings-paired")), devices, None));
                groups
            }
            Pane::Background => {
                let listening = daemon.remote.enabled;
                let idle = if listening {
                    t!("settings-idle-listening")
                } else {
                    t!("settings-idle-seconds", seconds = daemon.idle_exit_seconds)
                };
                vec![
                    group(
                        None,
                        vec![row(
                            t!("settings-menu-bar"),
                            Some((t!("settings-menu-bar-desc"), c.secondary)),
                            Some(toggle("menu-bar", daemon.tray, |on, cx| {
                                set_daemon(vec![Edit::set(&["tray"], on)], cx)
                            })),
                        )],
                        None,
                    ),
                    group(
                        None,
                        vec![row(t!("settings-idle"), None, Some(value(idle, c)))],
                        Some(if listening { t!("settings-idle-note-listening") } else { t!("settings-idle-note") }),
                    ),
                ]
            }
        }
    }

    fn nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = chrome(cx);
        let query = self.search.read(cx).value().to_lowercase();
        let section = |title: String, panes: &[Pane], cx: &mut Context<Self>| {
            let shown: Vec<Pane> = panes
                .iter()
                .copied()
                .filter(|pane| query.is_empty() || pane.title().to_lowercase().contains(&query))
                .collect();
            (!shown.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .pt(px(10.))
                            .pb(px(4.))
                            .px(px(10.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.secondary)
                            .child(title),
                    )
                    .children(shown.into_iter().map(|pane| {
                        let on = pane == self.pane;
                        div()
                            .id(pane.icon())
                            .h(px(30.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(8.))
                            .text_size(px(13.))
                            .when(on, |d| d.bg(c.selection).text_color(c.on_selection))
                            .when(!on, |d| d.hover(|s| s.bg(c.hover)))
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(5.))
                                    .bg(pane.tile())
                                    .child(Icon::empty().path(pane.icon()).size(px(12.)).text_color(gpui::white())),
                            )
                            .child(pane.title())
                            .on_click(cx.listener(move |this, _, _, cx| this.go(pane, cx)))
                    }))
            })
        };
        let this_mac = section(t!("settings-this-mac"), &THIS_MAC, cx);
        let daemon = section(t!("settings-daemon"), &DAEMON, cx);
        let top = self.window_drag(div().id("settings-nav-top").h(px(44.)).flex_none(), cx);
        div()
            .w(px(216.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .px(px(8.))
            .rounded(px(14.))
            .bg(c.sidebar)
            .border_1()
            .border_color(c.sidebar_edge)
            .child(top)
            .child(
                div()
                    .h(px(28.))
                    .mx(px(2.))
                    .mb(px(6.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(8.))
                    .bg(c.field)
                    .child(Icon::empty().path("molf/search.svg").size(px(13.)).text_color(c.secondary))
                    .child(div().flex_1().child(Input::new(&self.search).appearance(false).small())),
            )
            .children(this_mac)
            .children(daemon)
            .into_any_element()
    }

    fn window_drag(&self, area: Stateful<gpui::Div>, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        area.on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.should_move = true))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.should_move = false))
            .on_mouse_move(cx.listener(|this, _, window, _| {
                if std::mem::take(&mut this.should_move) {
                    window.start_window_move();
                }
            }))
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = chrome(cx);
        let groups = self.pane(cx);
        let pane = self.pane;
        let subtitle = if pane.daemon() { t!("settings-scope-daemon") } else { t!("settings-scope-mac") };
        let arrow = |id: &'static str, path: &'static str, enabled: bool| {
            div()
                .id(id)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .when(enabled, |d| d.hover(|s| s.bg(c.hover)))
                .child(Icon::empty().path(path).size(px(16.)).text_color(if enabled { c.text } else { c.secondary }))
        };
        let back =
            arrow("back", "molf/chevron-left.svg", !self.back.is_empty()).on_click(cx.listener(|this, _, _, cx| {
                if let Some(pane) = this.back.pop() {
                    this.forward.push(this.pane);
                    this.pane = pane;
                    cx.notify();
                }
            }));
        let forward = arrow("forward", "molf/chevron-right.svg", !self.forward.is_empty()).on_click(cx.listener(
            |this, _, _, cx| {
                if let Some(pane) = this.forward.pop() {
                    this.back.push(this.pane);
                    this.pane = pane;
                    cx.notify();
                }
            },
        ));
        let header = self
            .window_drag(
                div().id("settings-header").h(px(52.)).flex_none().px(px(16.)).flex().items_center().gap(px(12.)),
                cx,
            )
            .child(div().flex().gap(px(2.)).child(back).child(forward))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div().text_size(px(15.)).line_height(px(19.)).font_weight(FontWeight::BOLD).child(pane.title()),
                    )
                    .child(div().text_size(px(11.)).line_height(px(14.)).text_color(c.secondary).child(subtitle)),
            );
        let nav = self.nav(cx);
        div()
            .size_full()
            .flex()
            .bg(c.window)
            .text_color(c.text)
            .font_family(gpui_component::ActiveTheme::theme(&**cx).font_family.clone())
            .text_size(px(13.))
            .child(div().h_full().py(px(8.)).pl(px(8.)).child(nav))
            .child(
                div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(
                    div()
                        .id("settings-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(24.))
                        .pt(px(4.))
                        .pb(px(24.))
                        .children(groups.into_iter().map(|group| draw_group(group, c))),
                ),
            )
            .children(Root::render_dialog_layer(window, cx))
    }
}

/// The key as the field shows it: its last three characters, the rest dots.
fn mask(key: &str) -> String {
    let tail: String = key.chars().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect();
    format!("••••••••{tail}")
}

fn ask_api_key(window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-api-key-placeholder")));
    let field = input.clone();
    use gpui_component::WindowExt as _;
    window.open_dialog(cx, move |dialog, _, _| {
        let input = input.clone();
        dialog
            .title(SharedString::from(t!("settings-api-key")))
            .w(px(420.))
            .child(Input::new(&field))
            .button_props(
                gpui_component::dialog::DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text(t!("settings-save"))
                    .cancel_text(t!("dialog-cancel")),
            )
            .on_ok(move |_, _, cx| {
                let key = input.read(cx).value().trim().to_string();
                let key = (!key.is_empty()).then_some(key);
                set_daemon(vec![Edit::set(&["voice", "gemini", "api_key"], key)], cx);
                true
            })
    });
}

/// The shells `/etc/shells` names, the way Terminal.app offers them.
fn login_shells() -> Vec<String> {
    std::fs::read_to_string("/etc/shells")
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| line.starts_with('/'))
                .filter(|path| std::path::Path::new(path).exists())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Fonts a terminal can use that are on this machine: the one we ship, and
/// the known monospaced faces that are installed.
fn monospace_fonts(cx: &App) -> Vec<String> {
    const KNOWN: [&str; 10] = [
        "SF Mono",
        "Menlo",
        "Monaco",
        "JetBrains Mono",
        "Fira Code",
        "IBM Plex Mono",
        "Source Code Pro",
        "Cascadia Code",
        "Iosevka",
        "Hack",
    ];
    let installed = cx.text_system().all_font_names();
    std::iter::once(crate::fonts::MONO_FAMILY.to_string())
        .chain(KNOWN.iter().filter(|name| installed.iter().any(|font| font == *name)).map(|name| name.to_string()))
        .collect()
}
