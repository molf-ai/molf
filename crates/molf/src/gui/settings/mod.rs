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

mod app;
mod daemon;
mod devices;
mod dictation;
mod host;
mod keyboard;
mod microphone;
mod widgets;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, button::Button, button::ButtonVariants as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, FocusHandle, Focusable, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, Styled as _, Subscription, Window, WindowBounds, WindowOptions, div, prelude::*, px,
    size,
};
use molf_core::activity::{Act, Kind};
use molf_proto::SettingEdit;

use crate::gui::problems::{About, ConfigFile};
use serde::Serialize;

use super::{
    shell::{self, Shell, config::FileToOpen},
    table::{HostId, LOCAL},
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
    Dictation,
    Devices,
    Background,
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
            | Section::Agents
            | Section::Dictation
            | Section::Devices
            | Section::Background => Some(File::Daemon),
        }
    }

    /// The page a setting is on, by its file and the first parts of its
    /// key: where Show setting takes the person (D330), and which page's
    /// item in the sidebar carries the dot. `None` for a key no page shows.
    pub fn of(file: ConfigFile, key: &[String]) -> Option<Section> {
        let first = key.first().map(String::as_str);
        let second = key.get(1).map(String::as_str);
        Some(match (file, first) {
            (ConfigFile::Keymap, _) => Section::Keyboard,
            // Pictures are set in the file alone (D363): no page has a row
            // to take the person to.
            (ConfigFile::Daemon, Some("terminal")) if second == Some("images") => return None,
            (ConfigFile::Settings, Some("terminal")) if matches!(second, Some("show_images" | "images_cache_mb")) => {
                return None;
            }
            (ConfigFile::Settings, Some("appearance")) => Section::Appearance,
            (ConfigFile::Settings, Some("terminal")) => Section::Terminal,
            (ConfigFile::Settings, Some("agent")) => Section::Notifications,
            (ConfigFile::Settings, Some("microphone")) => Section::Microphone,
            (ConfigFile::Settings, Some("voice")) => Section::Dictation,
            (ConfigFile::Daemon, Some("net" | "mobile")) => Section::Devices,
            (ConfigFile::Daemon, Some("agents")) => Section::Agents,
            (ConfigFile::Daemon, Some("voice")) => Section::Dictation,
            (ConfigFile::Daemon, Some("tray" | "idle_exit_seconds")) => Section::Background,
            (ConfigFile::Daemon, Some("name")) => Section::Host,
            // The option key is the terminal's, set on the Terminal page.
            (ConfigFile::Daemon, Some("terminal")) if second == Some("option_as_alt") => Section::Terminal,
            (ConfigFile::Daemon, Some("terminal" | "sessions")) => Section::Sessions,
            _ => return None,
        })
    }

    /// Whether the page is one of a host's, its settings in `daemon.json`.
    fn is_hosts(self) -> bool {
        self.file() == Some(File::Daemon)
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
            Section::Dictation => "dictation",
            Section::Devices => "devices",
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

/// [`open`], its Daemon pages about `host`: the one of the tab the
/// window was opened from (spec/remote.md RM13).
///
/// Asked from a view's handler, inside that window's update: the shell is
/// touched only once the update is over, as [`shell::later`] would (W6),
/// and the window opens outside the shell's update all the same.
pub fn open_on(section: Option<Section>, host: Option<u16>, cx: &mut App) {
    cx.defer(move |cx| open_now(section, host, cx));
}

/// The settings window on the page and the row of a setting a condition
/// is about (D330): `host` is whose condition it is, `None` the window's
/// own files.
pub fn show(about: About, host: Option<HostId>, cx: &mut App) {
    let section = Section::of(about.file, &about.key);
    let host = if about.file == ConfigFile::Daemon { host } else { None };
    cx.defer(move |cx| {
        open_now(section, host, cx);
        if let Some((_, view)) = shell::shell(cx).read(cx).settings_window() {
            view.update(cx, |view, cx| {
                view.pointed = Some((about.file, about.key));
                cx.notify();
            });
        }
    });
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

/// A word to say beside a host, and whether it warns.
type Word = (String, bool);

/// The word beside a host in the sidebar, when there is one to say,
/// and whether it is a warning: a host that is plainly there has none.
fn state_word(shell: &Shell, host: u16) -> Option<Word> {
    let status = shell.status(host);
    let warns = status.warns();
    (!status.connected()).then_some((status.word, warns))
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
    focus: FocusHandle,
    scroll: ScrollHandle,
    app: app::State,
    host: host::State,
    daemon: daemon::State,
    dictation: dictation::State,
    devices: devices::State,
    keyboard: keyboard::State,
    microphone: microphone::State,
    /// Every Activity entry as of this frame (D330, D342): read once a
    /// frame, and every row looks for its own in it.
    conditions: Vec<super::activity::Entry>,
    /// The setting Show setting brought the person to: its row is marked
    /// until they go to another page.
    pointed: Option<(ConfigFile, Vec<String>)>,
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
        let observe = cx.observe(&shell, |_, _, cx| cx.notify());
        let mut subscriptions = vec![observe];
        let mut view = Self {
            section,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            app: app::State::default(),
            host: host::State::new(window, cx, &mut subscriptions),
            daemon: daemon::State::new(window, cx, &mut subscriptions),
            dictation: dictation::State::new(window, cx, &mut subscriptions),
            devices: devices::State::new(window, cx, &mut subscriptions),
            keyboard: keyboard::State::new(window, cx, &mut subscriptions),
            microphone: microphone::State::default(),
            conditions: Vec::new(),
            pointed: None,
            _subscriptions: Vec::new(),
        };
        view._subscriptions = subscriptions;
        view.entered(cx);
        view.focus.focus(window, cx);
        view
    }

    /// The page on view.
    #[cfg(test)]
    pub fn section(&self) -> Section {
        self.section
    }

    /// To another page. What a page asks the daemon for is asked when it is
    /// opened, not kept fresh behind the person's back.
    pub fn go(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section == section {
            return;
        }
        self.left(cx);
        self.section = section;
        self.pointed = None;
        self.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
        self.entered(cx);
        cx.notify();
    }

    fn entered(&mut self, cx: &mut Context<Self>) {
        match self.section {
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
                .children(super::activity::view::dot(
                    self.section_kind(section, cx),
                    format!("dot-{}", section.id()),
                    cx,
                ))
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
                    .children(super::activity::view::dot(self.host_kind(host), format!("dot-host-{host}"), cx))
                    .into_any_element(),
            );
            if host != current {
                continue;
            }
            out.push(self.sub_item(Section::Sessions, t!("settings-sessions").into(), colors, cx));
            out.push(self.sub_item(Section::Agents, t!("settings-agents").into(), colors, cx));
            out.push(self.sub_item(Section::Dictation, t!("settings-dictation").into(), colors, cx));
            out.push(self.sub_item(Section::Devices, t!("settings-devices").into(), colors, cx));
            out.push(self.sub_item(Section::Background, t!("settings-background").into(), colors, cx));
        }
        out
    }

    /// A page under a host, a step further in.
    fn sub_item(&self, section: Section, label: SharedString, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let on = self.section == section;
        let view = cx.entity();
        div()
            .id(SharedString::from(format!("nav-{}", section.id())))
            .debug_selector(move || format!("nav-{}", section.id()))
            .h(rems_from_px(28.))
            .flex_none()
            .pl(rems_from_px(37.))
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
            .children(super::activity::view::dot(self.section_kind(section, cx), format!("dot-{}", section.id()), cx))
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
            Section::Dictation => self.dictation_page(colors, window, cx),
            Section::Devices => self.devices_page(colors, window, cx),
            Section::Background => self.background_page(colors, window, cx),
        }
    }
}

impl SettingsView {
    /// Whose conditions a setting of `file` is shown with: a host's page
    /// is about the host the window is on, the window's own files are
    /// nobody's host.
    fn source(&self, file: ConfigFile, cx: &App) -> Option<HostId> {
        (file == ConfigFile::Daemon).then(|| self.about(cx))
    }

    /// A setting's row with what is so about it under it (D330, D342) —
    /// the same entry and buttons as in Activity, less Show
    /// setting — and marked when Show setting brought the person here.
    fn keyed(&self, file: ConfigFile, key: &[&str], row: AnyElement, colors: Colors, cx: &App) -> AnyElement {
        let source = self.source(file, cx);
        let id = format!("status-{}", key.join("-"));
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let lines: Vec<AnyElement> = self
            .conditions
            .iter()
            .filter(|entry| is_about(entry, source, file, key))
            .enumerate()
            .map(|(index, entry)| {
                let id = format!("{id}-{index}");
                // Beside its own setting: the person is there already.
                let mut entry = entry.clone();
                entry.acts.retain(|act| *act != Act::Remedy(molf_proto::Remedy::ShowSetting));
                let words = super::activity::words::of(shell, &entry);
                div()
                    .px_4()
                    .pb_3()
                    .child(super::activity::row::row(&entry, &words, super::activity::row::Size::Inline, &id, None, cx))
                    .into_any_element()
            })
            .collect();
        let pointed = self.pointed.as_ref().is_some_and(|(at, path)| *at == file && path == key);
        if lines.is_empty() && !pointed {
            return row;
        }
        v_flex()
            .when(pointed, |this| this.debug_selector(|| "setting-pointed".into()).bg(colors.selected.opacity(0.35)))
            .child(row)
            .children(lines)
            .into_any_element()
    }

    /// The most urgent of what the list counts (D330, D342), among the
    /// entries of `section`'s page — of the host the pages are about, for
    /// a host's.
    fn section_kind(&self, section: Section, cx: &App) -> Option<Kind> {
        let source = if section.is_hosts() { Some(self.about(cx)) } else { None };
        self.conditions
            .iter()
            .filter(|entry| entry.listed() && entry.scope.host() == source)
            .filter(|entry| {
                entry.about.as_ref().is_some_and(|about| Section::of(about.file, &about.key) == Some(section))
            })
            .map(|entry| entry.kind)
            .max()
    }

    /// The most urgent of a host's own, for its item in the sidebar: its
    /// daemon's conditions and how it stands.
    fn host_kind(&self, host: HostId) -> Option<Kind> {
        self.conditions.iter().filter(|entry| entry.listed() && entry.scope.host() == Some(host)).map(|e| e.kind).max()
    }
}

/// Whether an entry is about the setting at `key` of `file` on `host`'s
/// pages (`None`: the window's own).
pub fn is_about(entry: &super::activity::Entry, host: Option<HostId>, file: ConfigFile, key: &[&str]) -> bool {
    let whose = if file == ConfigFile::Daemon { entry.scope.host() } else { None };
    whose == host && entry.about.as_ref().is_some_and(|about| about.file == file && about.key == key)
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = widgets::colors(cx);
        self.conditions = shell::shell(cx).read(cx).activity().all().into_iter().cloned().collect();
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
