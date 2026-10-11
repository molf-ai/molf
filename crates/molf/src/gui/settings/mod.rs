//! The settings window (C13): one window beside the terminal windows, a
//! list of sections on the left, the section's page on the right.
//!
//! It holds no configuration of its own. What it shows is read from the
//! same places the rest of molf reads: `settings.json` and `keymap.json`
//! from the shell's stores, `daemon.json` from the daemon, which is that
//! file's one owner (C1). What it changes goes the same way back — an edit
//! of the window's files through the syntax tree, an edit of the daemon's
//! handed to the daemon — so a hand edit in an editor and a click here are
//! the same thing, and each shows up in the other at once.
//!
//! The sections split by who owns them: "This app" is the window's —
//! `settings.json`, `keymap.json`, the microphone — and "Daemon" is what
//! every window and every phone connected to this computer share.

mod app;
mod daemon;
mod dictation;
mod keyboard;
mod microphone;
mod remote;
mod widgets;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, button::Button, button::ButtonVariants as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, FocusHandle, Focusable, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, Styled as _, Subscription, Window, WindowBounds, WindowOptions, div, prelude::*, px,
    size,
};
use molf_proto::SettingEdit;
use serde::Serialize;

use super::{
    shell::{self, LinkState, Shell},
    table::HERE,
};
use crate::gui::scale::rems_from_px;
use crate::{assets::Glyph, t};

pub use widgets::Colors;

/// A page of the settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Terminal,
    Notifications,
    Keyboard,
    Microphone,
    Sessions,
    Agents,
    Agent(Agent),
    Dictation,
    Remote,
    Background,
}

/// The agents molf has adapters for, each a page of its own under Agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub const ALL: [Agent; 2] = [Agent::Claude, Agent::Codex];

    /// The word on the wire and the command a person types.
    pub fn command(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }

    /// The letter on its tile.
    pub fn letter(self) -> &'static str {
        match self {
            Agent::Claude => "C",
            Agent::Codex => "X",
        }
    }

    /// Product names: not translated.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
        }
    }
}

/// Which file a section's values live in, for the button that opens it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum File {
    Settings,
    Keymap,
    Daemon,
}

impl Section {
    fn file(self) -> Option<File> {
        match self {
            Section::Appearance | Section::Terminal | Section::Notifications => Some(File::Settings),
            Section::Microphone => Some(File::Settings),
            Section::Keyboard => Some(File::Keymap),
            Section::Sessions
            | Section::Agents
            | Section::Agent(_)
            | Section::Dictation
            | Section::Remote
            | Section::Background => Some(File::Daemon),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Section::Appearance => "appearance",
            Section::Terminal => "terminal",
            Section::Notifications => "notifications",
            Section::Keyboard => "keyboard",
            Section::Microphone => "microphone",
            Section::Sessions => "sessions",
            Section::Agents => "agents",
            Section::Agent(Agent::Claude) => "agent-claude",
            Section::Agent(Agent::Codex) => "agent-codex",
            Section::Dictation => "dictation",
            Section::Remote => "remote",
            Section::Background => "background",
        }
    }
}

const WIDTH: f32 = 1100.;
const HEIGHT: f32 = 760.;

/// Opens the settings window at `section`, or brings the open one forward
/// and turns it there. Outside the shell's update: a window that opens
/// draws at once, and its view reads the shell.
pub fn open(section: Option<Section>, cx: &mut App) {
    open_on(section, None, cx)
}

/// [`open`], its Daemon pages about `computer`: the one of the tab the
/// window was opened from (plan/remote.md).
pub fn open_on(section: Option<Section>, computer: Option<u16>, cx: &mut App) {
    let shell = shell::shell(cx);
    if let Some(computer) = computer {
        shell.update(cx, |shell, cx| shell.set_settings_computer(computer, cx));
    }
    if let Some((handle, view)) = shell.read(cx).settings_window() {
        if let Some(section) = section {
            view.update(cx, |view, cx| view.go(section, cx));
        }
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx))),
        app_id: Some("molf".to_string()),
        window_min_size: Some(size(px(760.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title(&t!("settings-title"));
        cx.new(|cx| SettingsView::new(section.unwrap_or(Section::Appearance), window, cx))
    });
    match opened {
        Ok((handle, view)) => {
            let _ = handle.update(cx, |_, window, cx| {
                window.on_window_should_close(cx, |_, cx| {
                    shell::later(cx, |shell, _| shell.set_settings_window(None));
                    true
                });
            });
            shell.update(cx, |shell, _| {
                shell.set_settings_window(Some((handle, view)));
                shell.ask_daemon_settings();
            });
        }
        Err(error) => tracing::error!("the settings window did not open: {error}"),
    }
}

/// Which computer the Daemon pages are about, when the window has more
/// than one (plan/remote.md): a page of its own per computer would be five
/// pages times each computer.
fn computer_select(colors: Colors, cx: &App) -> Option<AnyElement> {
    let shell = shell::shell(cx);
    let shell = shell.read(cx);
    let computers = shell.computers();
    if computers.len() < 2 {
        return None;
    }
    let current = shell.settings_computer();
    let shown = shell.computer_name(current);
    // Each with how it stands, in words: a page of a computer that is away
    // shows nothing to change (D211).
    let named: Vec<(u16, String)> = computers
        .into_iter()
        .map(|c| {
            let host = shell.computer_name(c);
            let label = match shell.link_state_of(c) {
                _ if c == HERE => t!("computer-choice-here", host = host.as_str()),
                LinkState::Connected => host,
                LinkState::Connecting | LinkState::Reconnecting | LinkState::Stopped => {
                    t!("computer-choice-away", host = host.as_str())
                }
                _ => t!("computer-choice-trouble", host = host.as_str()),
            };
            (c, label)
        })
        .collect();
    let menu = move |mut menu: gpui_kit::component::menu::PopupMenu, _: &mut Window, _: &mut Context<_>| {
        for (computer, name) in &named {
            let computer = *computer;
            menu = menu.item(widgets::choice(name.clone(), computer == current, move |_, cx| {
                shell::later(cx, move |shell, cx| shell.set_settings_computer(computer, cx))
            }));
        }
        menu
    };
    Some(
        div()
            .px_2()
            .pb_1()
            .debug_selector(|| "settings-computer".into())
            .child(widgets::select(colors, "settings-computer", 212., SharedString::from(shown), menu))
            .into_any_element(),
    )
}

/// The window's own close button.
fn close(window: &mut Window, cx: &mut App) {
    shell::later(cx, |shell, _| shell.set_settings_window(None));
    window.remove_window();
}

pub struct SettingsView {
    section: Section,
    focus: FocusHandle,
    scroll: ScrollHandle,
    app: app::State,
    daemon: daemon::State,
    dictation: dictation::State,
    remote: remote::State,
    keyboard: keyboard::State,
    microphone: microphone::State,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    fn new(section: Section, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        let observe = cx.observe(&shell, |_, _, cx| cx.notify());
        let mut subscriptions = vec![observe];
        let mut view = Self {
            section,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            app: app::State::default(),
            daemon: daemon::State::new(window, cx, &mut subscriptions),
            dictation: dictation::State::new(window, cx, &mut subscriptions),
            remote: remote::State::new(window, cx, &mut subscriptions),
            keyboard: keyboard::State::new(window, cx, &mut subscriptions),
            microphone: microphone::State::default(),
            _subscriptions: Vec::new(),
        };
        view._subscriptions = subscriptions;
        view.entered(cx);
        view.focus.focus(window, cx);
        view
    }

    /// To another page. What a page asks the daemon for is asked when it is
    /// opened, not kept fresh behind the person's back.
    pub fn go(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section == section {
            return;
        }
        self.left(cx);
        self.section = section;
        self.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
        self.entered(cx);
        cx.notify();
    }

    fn entered(&mut self, cx: &mut Context<Self>) {
        match self.section {
            Section::Agents | Section::Agent(_) => self.daemon.ask_agents(false, cx),
            Section::Remote => self.remote.ask(cx),
            Section::Microphone => self.microphone.enter(cx),
            _ => {}
        }
    }

    fn left(&mut self, cx: &mut Context<Self>) {
        if self.section == Section::Microphone {
            self.microphone.leave(cx);
        }
        self.keyboard.cancel_recording(cx);
    }

    fn sidebar(&self, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |section: Section, label: SharedString, icon: Option<Glyph>, cx: &mut Context<Self>| {
            let on = self.section == section;
            let sub = icon.is_none();
            let view = cx.entity();
            div()
                .id(SharedString::from(format!("nav-{}", section.id())))
                .debug_selector(move || format!("nav-{}", section.id()))
                .h(rems_from_px(if sub { 28. } else { 32. }))
                .flex_none()
                .pl(rems_from_px(if sub { 37. } else { 12. }))
                .pr_3()
                .flex()
                .items_center()
                .gap(rems_from_px(10.))
                .rounded(rems_from_px(6.))
                .cursor_pointer()
                .text_size(rems_from_px(if sub { 13. } else { 14. }))
                .when(on, |this| this.bg(colors.selected).text_color(colors.strong))
                .when(!on, |this| this.text_color(colors.text).hover(|this| this.bg(colors.selected.opacity(0.5))))
                .on_click(move |_, _, cx| view.update(cx, |view, cx| view.go(section, cx)))
                .children(icon.map(|icon| Icon::new(icon).size(rems_from_px(15.))))
                .child(div().flex_1().child(label))
        };
        let group = |label: SharedString| {
            div()
                .h(rems_from_px(26.))
                .px_3()
                .flex()
                .items_center()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(colors.description)
                .child(label)
        };
        v_flex()
            .w(rems_from_px(232.))
            .flex_none()
            .h_full()
            .px_2()
            .py_3()
            .gap(rems_from_px(2.))
            .bg(colors.card)
            .border_r_1()
            .border_color(colors.border)
            .child(group(t!("settings-group-app").into()))
            .child(item(Section::Appearance, t!("settings-appearance").into(), Some(Glyph::Palette), cx))
            .child(item(Section::Terminal, t!("settings-terminal").into(), Some(Glyph::Terminal), cx))
            .child(item(Section::Notifications, t!("settings-notifications").into(), Some(Glyph::Bell), cx))
            .child(item(Section::Keyboard, t!("settings-keyboard").into(), Some(Glyph::Keyboard), cx))
            .child(item(Section::Microphone, t!("settings-microphone").into(), Some(Glyph::Mic), cx))
            .child(div().h_4())
            .child(group(t!("settings-group-daemon").into()))
            .children(computer_select(colors, cx))
            .child(item(Section::Sessions, t!("settings-sessions").into(), Some(Glyph::List), cx))
            .child(item(Section::Agents, t!("settings-agents").into(), Some(Glyph::Bot), cx))
            .children(Agent::ALL.map(|agent| item(Section::Agent(agent), agent.name().into(), None, cx)))
            .child(item(Section::Dictation, t!("settings-dictation").into(), Some(Glyph::AudioLines), cx))
            .child(item(Section::Remote, t!("settings-remote").into(), Some(Glyph::Wifi), cx))
            .child(item(Section::Background, t!("settings-background").into(), Some(Glyph::Power), cx))
            .child(
                div()
                    .px_3()
                    .pt(rems_from_px(6.))
                    .text_xs()
                    .line_height(rems_from_px(17.))
                    .text_color(colors.faint)
                    .child({
                        let shell = shell::shell(cx).read(cx);
                        let computer = shell.settings_computer();
                        if computer == HERE {
                            t!("settings-daemon-shared")
                        } else {
                            let host = shell.computer_name(computer);
                            t!("settings-daemon-shared-there", host = host.as_str())
                        }
                    }),
            )
    }

    fn header(&self, colors: Colors, cx: &App) -> impl IntoElement {
        let (title, subtitle) = match self.section {
            Section::Appearance => (t!("settings-appearance"), t!("settings-appearance-about")),
            Section::Terminal => (t!("settings-terminal"), t!("settings-terminal-about")),
            Section::Notifications => (t!("settings-notifications"), t!("settings-notifications-about")),
            Section::Keyboard => (t!("settings-keyboard"), t!("settings-keyboard-about")),
            Section::Microphone => (t!("settings-microphone"), t!("settings-microphone-about")),
            Section::Sessions => (t!("settings-sessions"), t!("settings-sessions-about")),
            Section::Agents => (t!("settings-agents"), t!("settings-agents-about")),
            Section::Agent(agent) => (agent.name().to_string(), t!("settings-agent-about")),
            Section::Dictation => (t!("settings-dictation"), t!("settings-dictation-about")),
            Section::Remote => (t!("settings-remote"), t!("settings-remote-about")),
            Section::Background => (t!("settings-background"), t!("settings-background-about")),
        };
        let font = mono(cx);
        let file = self.section.file().map(|file| {
            let name = match file {
                File::Settings => "settings.json",
                File::Keymap => "keymap.json",
                File::Daemon => "daemon.json",
            };
            Button::new("open-file")
                .outline()
                .small()
                .h(rems_from_px(26.))
                .tooltip(t!("settings-open-file", file = name))
                .child(
                    h_flex()
                        .gap(rems_from_px(6.))
                        .items_center()
                        .font_family(font.clone())
                        .text_xs()
                        .child(Icon::new(Glyph::Braces).size_3())
                        .child(name),
                )
                .on_click(move |_, _, cx| {
                    shell::later(cx, move |shell, cx| {
                        let (computer, path) = match file {
                            File::Settings => (HERE, shell.dirs().settings_file()),
                            File::Keymap => (HERE, shell.dirs().keymap_file()),
                            // A path on the machine of the daemon these
                            // pages are about.
                            File::Daemon => {
                                (shell.settings_computer(), shell.machine().daemon_file.as_path().to_path_buf())
                            }
                        };
                        let window = shell.active_window();
                        shell.open_config_file(computer, path, window, cx);
                    })
                })
        });
        h_flex()
            .items_end()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .text_size(rems_from_px(20.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(colors.strong)
                            .debug_selector(|| "settings-page-title".into())
                            .child(title),
                    )
                    .child(div().text_xs().text_color(colors.description).child(subtitle)),
            )
            .children(file)
    }

    fn page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.section {
            Section::Appearance => self.appearance_page(colors, cx),
            Section::Terminal => self.terminal_page(colors, cx),
            Section::Notifications => self.notifications_page(colors, cx),
            Section::Keyboard => self.keyboard_page(colors, window, cx),
            Section::Microphone => self.microphone_page(colors, window, cx),
            Section::Sessions => self.sessions_page(colors, window, cx),
            Section::Agents => self.agents_page(colors, cx),
            Section::Agent(agent) => self.agent_page(agent, colors, cx),
            Section::Dictation => self.dictation_page(colors, window, cx),
            Section::Remote => self.remote_page(colors, window, cx),
            Section::Background => self.background_page(colors, window, cx),
        }
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = widgets::colors(cx);
        let theme = cx.theme();
        let (title_bar, title_bar_border) = (theme.title_bar, theme.title_bar_border);
        let page = self.page(colors, window, cx);
        v_flex()
            .id("settings")
            .track_focus(&self.focus)
            .key_context("Settings")
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .font_family(cx.theme().font_family.clone())
            .child(
                h_flex()
                    .h(rems_from_px(28.))
                    .flex_none()
                    .px_2()
                    .items_center()
                    .bg(title_bar)
                    .border_b_1()
                    .border_color(title_bar_border)
                    .child(div().w(rems_from_px(20.)))
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .text_xs()
                            .text_color(colors.description)
                            .child(t!("settings-title")),
                    )
                    .child(
                        Button::new("settings-close")
                            .icon(Icon::new(Glyph::X).size_3())
                            .ghost()
                            .xsmall()
                            .accessibility_label(t!("settings-close"))
                            .tooltip(t!("settings-close"))
                            .on_click(|_, window, cx| close(window, cx)),
                    ),
            )
            .child(
                h_flex().flex_1().min_h_0().items_start().child(self.sidebar(colors, cx)).child(
                    div()
                        .id("settings-page")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(
                            v_flex()
                                .pt(rems_from_px(28.))
                                .px(rems_from_px(40.))
                                .pb(rems_from_px(40.))
                                .max_w(rems_from_px(780.))
                                .gap_6()
                                .child(self.header(colors, cx))
                                .child(page),
                        ),
                ),
            )
    }
}

/// The window's own close button, for the tests.
#[cfg(test)]
pub fn close_for_tests(window: &mut Window, cx: &mut App) {
    close(window, cx);
}

/// The keys of a command without arguments, as the Keyboard page shows them.
#[cfg(test)]
pub fn keys_for_tests(loaded: &molf_keymap::Loaded, command: &str) -> Vec<String> {
    keyboard::keys_for(loaded, command, None)
}

/// The terminal's face, for what is a name in a file, a key or a path.
fn mono(cx: &App) -> SharedString {
    shell::shell(cx).read(cx).settings().terminal.font_family.clone().into()
}

/// One key of `daemon.json`, set.
fn daemon_set(path: &[&str], value: impl Serialize) -> SettingEdit {
    SettingEdit {
        path: path.iter().map(|part| part.to_string()).collect(),
        value: Some(serde_json::to_value(value).expect("a settings value is plain JSON")),
    }
}

/// Run `f` on the shell, from a click.
fn with_shell(cx: &mut App, f: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static) {
    shell::later(cx, f);
}
