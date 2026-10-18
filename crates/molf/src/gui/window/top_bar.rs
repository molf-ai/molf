//! What the window says of itself, with no strip of its own (D287): the
//! sidebar toggle and the window's number at the start of the strip in the
//! top left corner, the rest at the end of the strip in the top right one;
//! the line about this machine's daemon, and the panel for a daemon of
//! another build.

use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::{AnyElement, App, SharedString, div, prelude::*, px};
use molf_keymap::actions::{settings as settings_actions, workspace as ws_actions};
use molf_layout::WindowId;
use molf_settings::gui::Side as SidebarSide;

use super::WindowView;
use crate::gui::look::{self, Surfaces};
use crate::gui::scale::{rems_from_px, scaled_px};
use crate::gui::{
    host::status::Action,
    shell::{self, Shell},
    table::LOCAL,
    voice,
};
use crate::t;

impl WindowView {
    /// The sidebar toggle, when the list's edge is the left one, and with two
    /// windows or more which one this is: the start of the top-left strip.
    pub(super) fn lead(&self, shell: &Shell, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let toggle = (shell.settings().sidebar.side == SidebarSide::Left).then(|| sidebar_toggle(SidebarSide::Left));
        // With two windows or more each says which it is, as the list does.
        let model = shell.model();
        let badge_number = (model.windows().len() > 1).then(|| model.window(self.id).map(|w| w.number)).flatten();
        let window_badge = badge_number.map(|n| {
            div()
                .flex_none()
                .px(rems_from_px(8.))
                .py(rems_from_px(2.))
                .rounded(rems_from_px(look::CONTROL_RADIUS))
                .border_1()
                .border_color(Surfaces::hairline(theme))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(SharedString::from(t!("window-badge", n = n)))
                .into_any_element()
        });
        toggle.into_iter().chain(window_badge).collect()
    }

    /// The end of the top-right strip: the way back for a moved-out
    /// terminal, the microphone, what is wrong with the configuration and
    /// with the daemon's files, the way into the settings window (C3, C12,
    /// C13), and the sidebar toggle when the list's edge is the right one.
    pub(super) fn trail(&self, shell: &Shell, cx: &App) -> Vec<AnyElement> {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let theme = cx.theme();
        let problems: Vec<(SharedString, SharedString)> = shell
            .config_problems()
            .iter()
            .map(|problem| {
                (crate::gui::problems::place(problem).into(), crate::gui::problems::message(&problem.kind).into())
            })
            // Every host's, not only the one the settings window is
            // about: the list beside shows all their sessions (D211), and
            // a broken file of any of them is this window's business.
            // With several hosts the place names whose (D258).
            .chain(shell.hosts().into_iter().flat_map(|host| {
                let name = shell.daemon_named(host);
                shell.daemon_problems_of(host).iter().map(move |problem| {
                    let place = crate::gui::problems::daemon_place(problem);
                    let place = match &name {
                        Some(name) => t!("problem-place-on", host = name.as_str(), place = place),
                        None => place,
                    };
                    (place.into(), crate::gui::problems::daemon_message(problem).into())
                })
            }))
            .collect();
        let count = problems.len();
        let muted = theme.muted_foreground;
        // A place in a file reads best in the terminal's own face.
        let mono: SharedString = shell.settings().terminal.font_family.clone().into();
        let badge = (count > 0).then(|| {
            Button::new("config-problems")
                .debug_selector(|| "config-problems".into())
                .label(SharedString::from(t!("config-problems", count = count)))
                .danger()
                .xsmall()
                .on_click(move |_, window, cx| {
                    let problems = problems.clone();
                    let mono = mono.clone();
                    window.open_dialog(cx, move |dialog, window, _| {
                        dialog.title(SharedString::from(t!("config-problems-title"))).w(scaled_px(720., window)).child(
                            gpui_kit::component::v_flex().gap_1().children(problems.iter().map(|(place, message)| {
                                gpui_kit::component::h_flex()
                                    .gap_2()
                                    .items_start()
                                    .text_sm()
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(mono.clone())
                                            .text_color(muted)
                                            .child(place.clone()),
                                    )
                                    .child(div().child(message.clone()))
                            })),
                        )
                    });
                })
                .into_any_element()
        });
        // The theme menu that used to sit here went once the settings window
        // had an Appearance page: two places for one choice, and the palette
        // icon hid the way to everything else.
        let settings = Button::new("open-settings")
            .icon(IconName::Settings)
            .ghost()
            .small()
            .accessibility_label(t!("cmd-settings-open"))
            .tooltip_with_action(t!("cmd-settings-open"), &settings_actions::Open, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(settings_actions::Open), cx));
        let settings = div().flex_none().debug_selector(|| "open-settings".into()).child(settings).into_any_element();
        let toggle = (shell.settings().sidebar.side == SidebarSide::Right).then(|| sidebar_toggle(SidebarSide::Right));
        // The microphone is open, and every window says so (V5). Where the
        // target terminal is on screen, the pill in it says it; elsewhere a
        // small copy of the pill goes here.
        let model = shell.model();
        let dictation = shell
            .dictation()
            .filter(|dictation| !shows(model, self.id, dictation.target.session))
            .map(|dictation| voice::badge(dictation, cx).into_any_element());
        // A window with one terminal puts it back where it came from (W22).
        // Not `DetachTab`: that acts on the selected tab, and with the list
        // selected it would take the list out rather than the terminal back.
        let id = self.id;
        let reattach = model.reattach_target(id).map(|_| {
            Button::new("reattach")
                .icon(IconName::ArrowLeft)
                .ghost()
                .small()
                .accessibility_label(t!("window-reattach"))
                .tooltip(t!("window-reattach"))
                .on_click(move |_, _, cx| {
                    shell::later(cx, move |shell, cx| shell.apply(cx, |ws| drop(ws.reattach(id))))
                })
                .into_any_element()
        });
        let changes = crate::gui::changes::toggle_button(self.id, cx);
        reattach.into_iter().chain(dictation).chain(badge).chain([changes, settings]).chain(toggle).collect()
    }

    /// A daemon of another build here, with sessions, and this window has
    /// no terminal to show: the question in the terminal's place, not only
    /// at the foot of the list, since `molf DIR` from a hotkey otherwise
    /// opens a window with nothing in it (D223). With the list's edge.
    pub(super) fn other_build(&self, shell: &Shell, cx: &App) -> Option<(AnyElement, bool)> {
        use gpui_kit::component::{
            button::{Button, ButtonVariants as _},
            v_flex,
        };
        let status = shell.status(LOCAL);
        if status.action != Some(Action::Restart) {
            return None;
        }
        let window = shell.model().window(self.id)?;
        if window.groups().any(|group| group.tabs().iter().any(|tab| tab.session().is_some())) {
            return None;
        }
        let theme = cx.theme();
        let surfaces = Surfaces::new(&shell.settings().window);
        let panel = div()
            .debug_selector(|| "other-build".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(rems_from_px(look::CARD_RADIUS))
            .border_1()
            .border_color(Surfaces::hairline(theme))
            .bg(surfaces.card(theme.background, theme))
            .child(
                v_flex()
                    .w(rems_from_px(360.))
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(SharedString::from(status.title)),
                    )
                    .children(
                        status.detail.into_iter().map(|body| {
                            div().text_sm().text_color(theme.muted_foreground).child(SharedString::from(body))
                        }),
                    )
                    .child(
                        h_flex().child(
                            Button::new("other-build-restart")
                                .debug_selector(|| "other-build-restart".into())
                                .label(crate::gui::host::status::label(Action::Restart))
                                .danger()
                                .small()
                                .on_click(|_, _, cx| shell::later(cx, |shell, cx| shell.retry_host(LOCAL, true, cx))),
                        ),
                    ),
            )
            .into_any_element();
        Some((panel, shell.list_edge() == molf_layout::ListEdge::Right))
    }

    /// What the window says when it has nothing to show, or no daemon:
    /// only this machine's line is the window's to speak of, and of it
    /// only what leaves the window nothing to show; anything else is a line
    /// at the foot of the list, as for any host (D211). A card above the
    /// others, so on macOS the window's buttons sit on it when `lights`.
    pub(super) fn status(&self, shell: &Shell, lights: bool, cx: &App) -> Option<AnyElement> {
        let status = shell.status(LOCAL);
        if !status.bar {
            return None;
        }
        let theme = cx.theme();
        let surfaces = Surfaces::new(&shell.settings().window);
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .min_h(rems_from_px(look::STRIP_HEIGHT + 2. * look::STRIP_INSET))
                .px_3()
                .py_1()
                .gap_3()
                .items_center()
                .text_sm()
                .rounded(rems_from_px(look::CARD_RADIUS))
                .border_1()
                .border_color(Surfaces::hairline(theme))
                .bg(surfaces.card(theme.secondary, theme))
                .text_color(theme.muted_foreground)
                .when(lights, |line| {
                    line.child(self.grip("grip-status", div().flex_none().w(px(look::TRAFFIC_LIGHTS_SPACE)).h_full()))
                })
                .child(div().flex_1().child(status.title))
                .into_any_element(),
        )
    }
}

/// The list has no key of its own to show it (W11), so without this button
/// a window whose list is folded — every moved-out window (W8) — gives no
/// hint that there is one.
fn sidebar_toggle(side: SidebarSide) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    Button::new("toggle-sidebar")
        .icon(match side {
            SidebarSide::Left => IconName::PanelLeft,
            SidebarSide::Right => IconName::PanelRight,
        })
        .ghost()
        .small()
        .accessibility_label(t!("cmd-workspace-toggle-sidebar"))
        .tooltip_with_action(t!("cmd-workspace-toggle-sidebar"), &ws_actions::ToggleSidebar, None)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::ToggleSidebar), cx))
        .into_any_element()
}

/// Whether `window` has `session` on screen: the selected tab of one of its
/// groups, not merely one of its tabs.
fn shows(model: &molf_layout::Workspace, window: WindowId, session: crate::gui::table::Key) -> bool {
    model
        .window(window)
        .is_some_and(|w| w.groups().any(|group| group.selected().and_then(|tab| tab.session()) == Some(session)))
}
