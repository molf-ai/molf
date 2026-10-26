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
//! `settings.json`, `keymap.json`, the microphone — and under "Hosts"
//! each host is an item of its own (D219), its pages what every window
//! and every phone connected to it share.

mod accounts;
mod app;
mod daemon;
mod devices;
mod dictation;
mod host;
mod integrations;
mod keyboard;
mod microphone;
mod sounds;
mod whisper;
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
    host::status::Kind,
    shell::{self, Shell, config::FileToOpen},
    table::LOCAL,
};
use crate::gui::scale::rems_from_px;
use crate::{gui::assets::Glyph, t};

pub use widgets::Colors;

/// A page of the settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Terminal,
    Notifications,
    Keyboard,
    Microphone,
    /// A host's own page: how it stands, its name, how it is reached.
    Host,
    Sessions,
    Agents,
    Accounts,
    Agent(Agent),
    /// The services the host is connected to (D400).
    Integrations,
    Dictation,
    Devices,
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
            Section::Host
            | Section::Sessions
            | Section::Accounts
            | Section::Agents
            | Section::Agent(_)
            | Section::Integrations
            | Section::Dictation
            | Section::Devices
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
            Section::Host => "host",
            Section::Sessions => "sessions",
            Section::Agents => "agents",
            Section::Accounts => "accounts",
            Section::Agent(Agent::Claude) => "agent-claude",
            Section::Agent(Agent::Codex) => "agent-codex",
            Section::Integrations => "integrations",
            Section::Dictation => "dictation",
            Section::Devices => "devices",
            Section::Background => "background",
        }
    }
}

const WIDTH: f32 = 1100.;
const HEIGHT: f32 = 760.;

/// The window's least size (D442). Every page fits in 380 at 100 %: the
/// list of sections steps aside, rows put their controls under the text.
const MIN_WIDTH: f32 = 380.;
const MIN_HEIGHT: f32 = 420.;

/// Below this width — pixels at 100 %, so a zoom moves it — the list of
/// sections gives way to the page and comes back from a button over it
/// (D442): beside a page in a window this narrow it left no room to read.
const COMPACT_BELOW: f32 = 600.;
/// The list of sections beside the page.
const SIDEBAR: f32 = 232.;
/// An island narrower than this gives up the page's wide margins.
const ROOMY: f32 = 600.;
/// The page's column at its widest, margins included.
const PAGE_MAX: f32 = 780.;

/// Opens the settings window at `section`, or brings the open one forward
/// and turns it there. Outside the shell's update: a window that opens
/// draws at once, and its view reads the shell.
pub fn open(section: Option<Section>, cx: &mut App) {
    open_on(section, None, cx)
}

/// [`open`], its Daemon pages about `host`: the one of the tab the
/// window was opened from (spec/remote.md RM13).
///
/// Asked from a view's handler, inside that window's update: the shell is
/// touched only once the update is over, as [`shell::later`] would (W6),
/// and the window opens outside the shell's update all the same.
pub fn open_on(section: Option<Section>, host: Option<u16>, cx: &mut App) {
    cx.defer(move |cx| open_now(section, host, cx));
}

fn open_now(section: Option<Section>, host: Option<u16>, cx: &mut App) {
    let shell = shell::shell(cx);
    if let Some(host) = host {
        shell.update(cx, |shell, cx| shell.set_settings_host(host, cx));
    }
    if let Some((handle, view)) = shell.read(cx).settings_window() {
        if let Some(section) = section {
            view.update(cx, |view, cx| view.go(section, cx));
        }
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let surfaces = crate::gui::look::Surfaces::new(&shell.read(cx).settings().window);
    // See-through as the terminal windows are (D287). On macOS the system's
    // titlebar is transparent over the window's own strip, which then holds
    // its buttons; AppKit still moves the window by it.
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx))),
        app_id: Some("molf".to_string()),
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        titlebar: Some(gpui_kit::TitlebarOptions {
            title: None,
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: None,
        }),
        window_background: surfaces.backdrop(),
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

/// A word to say beside a host, and whether it warns.
type Word = (String, bool);

/// The word beside a host in the sidebar, when there is one to say,
/// and whether it is a warning: a host that is plainly there has none.
fn state_word(shell: &Shell, host: u16) -> Option<Word> {
    let status = shell.status(host);
    let warns = status.warns();
    (status.kind != Kind::Connected).then_some((status.word, warns))
}

/// The last item of the group: a host comes in through its dialog.
fn add_host(colors: Colors) -> AnyElement {
    div()
        .id("nav-add-host")
        .debug_selector(|| "nav-add-host".into())
        .h(rems_from_px(32.))
        .flex_none()
        .pl(rems_from_px(12.))
        .pr_3()
        .flex()
        .items_center()
        .gap(rems_from_px(10.))
        .rounded(rems_from_px(6.))
        .cursor_pointer()
        .text_size(rems_from_px(14.))
        .text_color(colors.description)
        .hover(|this| this.bg(colors.selected.opacity(0.5)))
        .on_click(|_, window, cx| crate::gui::host::add::open_add(None, window, cx))
        .child(Icon::new(Glyph::Plus).size(rems_from_px(15.)))
        .child(t!("settings-add-host"))
        .into_any_element()
}

/// The window's own close button.
fn close(window: &mut Window, cx: &mut App) {
    shell::later(cx, |shell, _| shell.set_settings_window(None));
    window.remove_window();
}

pub struct SettingsView {
    section: Section,
    /// What the window last asked the desktop for (D287).
    backdrop: Option<crate::gui::look::Surfaces>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The list of sections is shown in place of the page: a narrow window
    /// has no room for both (D442).
    nav_open: bool,
    /// The width the page's rows have this frame, in pixels at 100 %: what
    /// a page that lays out columns of its own goes by (D442).
    page_width: f32,
    /// The window's material and the page's island as last drawn: what the
    /// tests see of a theme on screen (D442).
    #[cfg(test)]
    drawn: Option<(gpui_kit::Hsla, gpui_kit::Hsla)>,
    app: app::State,
    accounts: accounts::State,
    host: host::State,
    daemon: daemon::State,
    dictation: dictation::State,
    integrations: integrations::State,
    devices: devices::State,
    keyboard: keyboard::State,
    microphone: microphone::State,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    /// The host the Daemon pages are about (C13, D219): named by every
    /// page that reads its daemon, never assumed by the shell.
    pub(super) fn about(&self, cx: &App) -> super::table::HostId {
        shell::shell(cx).read(cx).settings_host()
    }

    fn new(section: Section, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        let observe = cx.observe_in(&shell, window, |this: &mut Self, _, window, cx| {
            this.follow_backdrop(window, cx);
            cx.notify();
        });
        // The library's root, which the backdrop touches, exists only once
        // this view does.
        cx.defer_in(window, |this, window, cx| this.follow_backdrop(window, cx));
        let mut subscriptions = vec![observe];
        let mut view = Self {
            section,
            backdrop: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            nav_open: false,
            page_width: PAGE_MAX,
            #[cfg(test)]
            drawn: None,
            app: app::State::default(),
            accounts: accounts::State::new(window, cx, &mut subscriptions),
            host: host::State::new(window, cx, &mut subscriptions),
            daemon: daemon::State::new(window, cx, &mut subscriptions),
            dictation: dictation::State::new(window, cx, &mut subscriptions),
            integrations: integrations::State::new(window, cx, &mut subscriptions),
            devices: devices::State::new(window, cx, &mut subscriptions),
            keyboard: keyboard::State::new(window, cx, &mut subscriptions),
            microphone: microphone::State::default(),
            _subscriptions: Vec::new(),
        };
        view._subscriptions = subscriptions;
        view.entered(cx);
        view.focus.focus(window, cx);
        view
    }

    /// `window.opacity` and `window.blur`, live (D287).
    fn follow_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let surfaces = crate::gui::look::Surfaces::new(&shell::shell(cx).read(cx).settings().window);
        if self.backdrop != Some(surfaces) {
            self.backdrop = Some(surfaces);
            crate::gui::window::apply_backdrop(surfaces, window, cx);
        }
    }

    /// To another page. What a page asks the daemon for is asked when it is
    /// opened, not kept fresh behind the person's back.
    pub fn go(&mut self, section: Section, cx: &mut Context<Self>) {
        // Picked from the list a narrow window shows instead of the page:
        // the page comes back, even the one that was open.
        if self.nav_open {
            self.nav_open = false;
            cx.notify();
        }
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
            Section::Devices => self.devices.ask(cx),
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

    /// The list of sections: beside the page, or `alone` in its place in a
    /// narrow window (D442), where it takes the window's width.
    fn sidebar(&self, colors: Colors, alone: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
            .id("settings-sections")
            .when(alone, |this| this.w_full())
            .when(!alone, |this| this.w(rems_from_px(SIDEBAR)))
            .flex_none()
            .h_full()
            // Many hosts, each open with its pages, outgrow a short window.
            .overflow_y_scroll()
            .px_2()
            .py_3()
            .gap(rems_from_px(2.))
            .child(group(t!("settings-group-app").into()))
            .child(item(Section::Appearance, t!("settings-appearance").into(), Some(Glyph::Palette), cx))
            .child(item(Section::Terminal, t!("settings-terminal").into(), Some(Glyph::Terminal), cx))
            .child(item(Section::Notifications, t!("settings-notifications").into(), Some(Glyph::Bell), cx))
            .child(item(Section::Keyboard, t!("settings-keyboard").into(), Some(Glyph::Keyboard), cx))
            .child(item(Section::Microphone, t!("settings-microphone").into(), Some(Glyph::Mic), cx))
            .child(div().h_4())
            .child(group(t!("settings-group-hosts").into()))
            .children(self.hosts(colors, cx))
            .child(add_host(colors))
    }

    /// Every host an item of its own, this one first, each with a word
    /// when it is not plainly there; the one the pages are about opens into
    /// them (D219).
    fn hosts(&self, colors: Colors, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let shell = shell::shell(cx);
        let (hosts, current) = {
            let shell = shell.read(cx);
            let current = shell.settings_host();
            let hosts: Vec<(u16, String, Option<Word>)> =
                shell.hosts().into_iter().map(|c| (c, shell.host_name(c), state_word(shell, c))).collect();
            (hosts, current)
        };
        let view = cx.entity();
        let mut out = Vec::new();
        for (host, name, word) in hosts {
            let on = host == current && self.section == Section::Host;
            let view = view.clone();
            let icon = if host == LOCAL { Glyph::Monitor } else { Glyph::Server };
            out.push(
                div()
                    .id(SharedString::from(format!("nav-host-{host}")))
                    .debug_selector(move || format!("nav-host-{host}"))
                    .h(rems_from_px(32.))
                    .flex_none()
                    .pl(rems_from_px(12.))
                    .pr_3()
                    .flex()
                    .items_center()
                    .gap(rems_from_px(10.))
                    .rounded(rems_from_px(6.))
                    .cursor_pointer()
                    .text_size(rems_from_px(14.))
                    .when(on, |this| this.bg(colors.selected).text_color(colors.strong))
                    .when(!on, |this| this.text_color(colors.text).hover(|this| this.bg(colors.selected.opacity(0.5))))
                    .on_click(move |_, _, cx| {
                        shell::later(cx, move |shell, cx| shell.set_settings_host(host, cx));
                        view.update(cx, |view, cx| view.go(Section::Host, cx));
                    })
                    .child(Icon::new(icon).size(rems_from_px(15.)))
                    .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(name))
                    .children(word.map(|(word, warn)| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(if warn { colors.warning } else { colors.faint })
                            .child(word)
                    }))
                    .into_any_element(),
            );
            if host != current {
                continue;
            }
            let agents_open = matches!(self.section, Section::Agents | Section::Agent(_));
            out.push(self.sub_item(Section::Sessions, t!("settings-sessions").into(), colors, cx));
            out.push(self.sub_item(Section::Agents, t!("settings-agents").into(), colors, cx));
            if agents_open {
                for agent in Agent::ALL {
                    out.push(self.sub_item(Section::Agent(agent), agent.name().into(), colors, cx));
                }
            }
            out.push(self.sub_item(Section::Accounts, t!("settings-accounts").into(), colors, cx));
            out.push(self.sub_item(Section::Integrations, t!("settings-integrations").into(), colors, cx));
            out.push(self.sub_item(Section::Dictation, t!("settings-dictation").into(), colors, cx));
            out.push(self.sub_item(Section::Devices, t!("settings-devices").into(), colors, cx));
            out.push(self.sub_item(Section::Background, t!("settings-background").into(), colors, cx));
        }
        out
    }

    /// A page under a host, or an agent under Agents, a step further in.
    fn sub_item(&self, section: Section, label: SharedString, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let on = self.section == section;
        let deeper = matches!(section, Section::Agent(_));
        let view = cx.entity();
        div()
            .id(SharedString::from(format!("nav-{}", section.id())))
            .debug_selector(move || format!("nav-{}", section.id()))
            .h(rems_from_px(28.))
            .flex_none()
            .pl(rems_from_px(if deeper { 51. } else { 37. }))
            .pr_3()
            .flex()
            .items_center()
            .rounded(rems_from_px(6.))
            .cursor_pointer()
            .text_size(rems_from_px(13.))
            .when(on, |this| this.bg(colors.selected).text_color(colors.strong))
            .when(!on, |this| this.text_color(colors.text).hover(|this| this.bg(colors.selected.opacity(0.5))))
            .on_click(move |_, _, cx| view.update(cx, |view, cx| view.go(section, cx)))
            .child(div().flex_1().child(label))
            .into_any_element()
    }

    fn header(&self, colors: Colors, cx: &App) -> impl IntoElement {
        let (title, subtitle) = match self.section {
            Section::Appearance => (t!("settings-appearance"), t!("settings-appearance-about")),
            Section::Terminal => (t!("settings-terminal"), t!("settings-terminal-about")),
            Section::Notifications => (t!("settings-notifications"), t!("settings-notifications-about")),
            Section::Keyboard => (t!("settings-keyboard"), t!("settings-keyboard-about")),
            Section::Microphone => (t!("settings-microphone"), t!("settings-microphone-about")),
            Section::Host => {
                let shell = shell::shell(cx).read(cx);
                let host = shell.settings_host();
                let about = if host == LOCAL { t!("settings-host-here-about") } else { t!("settings-host-about") };
                (shell.host_name(host), about)
            }
            Section::Sessions => (t!("settings-sessions"), t!("settings-sessions-about")),
            Section::Agents => (t!("settings-agents"), t!("settings-agents-about")),
            Section::Accounts => (t!("settings-accounts"), t!("settings-accounts-about")),
            Section::Agent(agent) => (agent.name().to_string(), t!("settings-agent-about")),
            Section::Integrations => (t!("settings-integrations"), t!("settings-integrations-about")),
            Section::Dictation => (t!("settings-dictation"), t!("settings-dictation-about")),
            Section::Devices => (t!("settings-devices"), t!("settings-devices-about")),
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
                        let file = match file {
                            File::Settings => FileToOpen::Settings,
                            File::Keymap => FileToOpen::Keymap,
                            // The daemon these pages are about.
                            File::Daemon => FileToOpen::Daemon(shell.settings_host()),
                        };
                        let window = shell.active_window();
                        shell.open_config_file(file, window, cx);
                    })
                })
        });
        h_flex()
            .items_end()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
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
            Section::Host => self.host_page(colors, window, cx),
            Section::Sessions => self.sessions_page(colors, window, cx),
            Section::Agents => self.agents_page(colors, cx),
            Section::Accounts => self.accounts_page(colors, window, cx),
            Section::Agent(agent) => self.agent_page(agent, colors, window, cx),
            Section::Integrations => self.integrations_page(colors, window, cx),
            Section::Dictation => self.dictation_page(colors, window, cx),
            Section::Devices => self.devices_page(colors, window, cx),
            Section::Background => self.background_page(colors, window, cx),
        }
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    /// How the window is laid out at its width now (D442): whether the list
    /// of sections steps aside, and the page's side margin. Pixels at 100 %,
    /// so a zoomed window lays out as a smaller one would.
    fn measure(&mut self, window: &Window) -> (bool, f32) {
        let width =
            f32::from(window.viewport_size().width) * crate::gui::scale::BASE_REM / f32::from(window.rem_size());
        let compact = width < COMPACT_BELOW;
        if !compact {
            self.nav_open = false;
        }
        let inset = crate::gui::look::ISLAND_INSET;
        let island = width - if compact { 2. * inset } else { SIDEBAR + inset };
        let margin = if island < ROOMY { 20. } else { 40. };
        // The island's edge is a pixel on each side.
        self.page_width = (island - 2.).min(PAGE_MAX) - 2. * margin;
        (compact, margin)
    }

    /// Over the page in a narrow window: the way back to the list of
    /// sections, which has no room beside it (D442).
    fn sections_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        div().flex().child(
            Button::new("settings-sections-button")
                .debug_selector(|| "settings-sections-button".into())
                .label(t!("settings-sections"))
                .ghost()
                .small()
                .on_click(move |_, _, cx| {
                    view.update(cx, |view, cx| {
                        view.nav_open = true;
                        cx.notify();
                    })
                }),
        )
    }

    #[cfg(test)]
    pub fn drawn_for_tests(&self) -> Option<(gpui_kit::Hsla, gpui_kit::Hsla)> {
        self.drawn
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = widgets::colors(cx);
        let surfaces = crate::gui::look::Surfaces::new(&shell::shell(cx).read(cx).settings().window);
        let theme = cx.theme();
        // As a terminal window is drawn (D289): the list of sections straight
        // on the window's material, the page an island beside it.
        let chrome = crate::gui::look::Chrome::of(theme);
        let (frame, island) = (surfaces.frame(&chrome), surfaces.island(&chrome));
        #[cfg(test)]
        {
            self.drawn = Some((frame, island));
        }
        let inset = rems_from_px(crate::gui::look::ISLAND_INSET);
        let (compact, margin) = self.measure(window);
        let sections = (!compact || self.nav_open).then(|| self.sidebar(colors, compact, cx).into_any_element());
        let back = (compact && !self.nav_open).then(|| self.sections_button(cx));
        #[cfg(test)]
        widgets::start_rows();
        let page = (!compact || !self.nav_open).then(|| self.page(colors, window, cx));
        let page = page.map(|page| {
            div().flex_1().min_w_0().h_full().pr(inset).pb(inset).when(compact, |this| this.pl(inset)).child(
                div()
                    .id("settings-page")
                    .debug_selector(|| "settings-page".into())
                    .size_full()
                    .rounded(rems_from_px(crate::gui::look::ISLAND_RADIUS))
                    .border_1()
                    .border_color(chrome.edge)
                    .bg(island)
                    .shadow(crate::gui::look::island_shadow())
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        v_flex()
                            .pt(rems_from_px(if compact { 20. } else { 28. }))
                            .px(rems_from_px(margin))
                            .pb(rems_from_px(40.))
                            .max_w(rems_from_px(PAGE_MAX))
                            .gap_6()
                            .child(v_flex().gap_2().children(back).child(self.header(colors, cx)))
                            .child(page),
                    ),
            )
        });
        v_flex()
            .id("settings")
            .track_focus(&self.focus)
            .key_context("Settings")
            .on_action(|_: &molf_keymap::actions::appearance::BrowseThemes, window, cx| {
                crate::gui::theme_picker::open(window, cx)
            })
            .size_full()
            .bg(frame)
            .text_color(colors.text)
            .font_family(cx.theme().font_family.clone())
            .child(
                h_flex()
                    .h(rems_from_px(28.))
                    .flex_none()
                    .px_2()
                    .items_center()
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
            .child(h_flex().flex_1().min_h_0().items_start().children(sections).children(page))
    }
}

/// The window's own close button, for the tests.
#[cfg(test)]
pub fn close_for_tests(window: &mut Window, cx: &mut App) {
    close(window, cx);
}

/// How many rows the page drawn last has; the text and the control of each
/// are `settings-row-{n}-text` and `settings-row-{n}-control` (D442).
#[cfg(test)]
pub fn rows_for_tests() -> usize {
    widgets::rows_built()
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
