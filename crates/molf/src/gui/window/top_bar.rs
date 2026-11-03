//! The bars of the window: its own strip above the layout, the line under
//! it about this machine's daemon, and the panel for a daemon of another
//! build.

use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{AnyElement, App, SharedString, div, prelude::*};
use molf_keymap::actions::{settings as settings_actions, workspace as ws_actions};
use molf_layout::WindowId;
use molf_settings::gui::Side as SidebarSide;

use super::WindowView;
use crate::gui::scale::rems_from_px;
use crate::gui::{
    host::status::Action,
    shell::{self, Shell},
    table::LOCAL,
    voice,
};
use crate::t;

impl WindowView {
    /// The window's own strip above the layout: what is wrong with the
    /// configuration and with the daemon's files, and the way into the
    /// settings window (C3, C12, C13).
    pub(super) fn top_bar(&self, shell: &Shell, cx: &App) -> AnyElement {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let theme = cx.theme();
        // One list for every place (D330): the badge counts and colours
        // what the dialog lists, by the worst of it (D157).
        let all = crate::gui::problems::shown(shell);
        let count = all.iter().filter(|shown| shown.is_listed()).count();
        let error = crate::gui::problems::worst(&all) == Some(molf_proto::Level::Error);
        let badge = (count > 0).then(|| {
            Button::new("config-problems")
                .debug_selector(|| "config-problems".into())
                .label(SharedString::from(t!("config-problems", count = count)))
                .when(error, |button| button.danger())
                .when(!error, |button| button.warning())
                .xsmall()
                .on_click(move |_, window, cx| crate::gui::problems::open_dialog(window, cx))
        });
        // The theme menu that used to sit here went once the settings window
        // had an Appearance page: two places for one choice, and the palette
        // icon hid the way to everything else.
        let settings = Button::new("open-settings")
            .icon(IconName::Settings)
            .ghost()
            .xsmall()
            .accessibility_label(t!("cmd-settings-open"))
            .tooltip_with_action(t!("cmd-settings-open"), &settings_actions::Open, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(settings_actions::Open), cx));
        let settings = div().flex_none().debug_selector(|| "open-settings".into()).child(settings);
        // The list has no key of its own to show it (W11), so without this
        // button a window whose list is folded — every moved-out window (W8)
        // — gives no hint that there is one.
        let side = shell.settings().sidebar.side;
        let toggle = Button::new("toggle-sidebar")
            .icon(match side {
                SidebarSide::Left => IconName::PanelLeft,
                SidebarSide::Right => IconName::PanelRight,
            })
            .ghost()
            .xsmall()
            .accessibility_label(t!("cmd-workspace-toggle-sidebar"))
            .tooltip_with_action(t!("cmd-workspace-toggle-sidebar"), &ws_actions::ToggleSidebar, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::ToggleSidebar), cx));
        let (first, last) = match side {
            SidebarSide::Left => (Some(toggle), None),
            SidebarSide::Right => (None, Some(toggle)),
        };
        // With two windows or more each says which it is, as the list does.
        let model = shell.model();
        let badge_number = (model.windows().len() > 1).then(|| model.window(self.id).map(|w| w.number)).flatten();
        let window_badge = badge_number.map(|n| {
            div()
                .flex_none()
                .px(rems_from_px(6.))
                .rounded(rems_from_px(4.))
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(SharedString::from(t!("window-badge", n = n)))
        });
        // The microphone is open, and every window says so (V5). Where the
        // target terminal is on screen, the pill in it says it; elsewhere a
        // small copy of the pill goes here.
        let dictation = shell
            .dictation()
            .filter(|dictation| !shows(model, self.id, dictation.target.session))
            .map(|dictation| voice::badge(dictation, cx));
        // A window with one terminal puts it back where it came from (W22).
        // Not `DetachTab`: that acts on the selected tab, and with the list
        // selected it would take the list out rather than the terminal back.
        let id = self.id;
        let reattach = model.reattach_target(id).map(|_| {
            Button::new("reattach")
                .icon(IconName::ArrowLeft)
                .ghost()
                .xsmall()
                .accessibility_label(t!("window-reattach"))
                .tooltip(t!("window-reattach"))
                .on_click(move |_, _, cx| {
                    shell::later(cx, move |shell, cx| shell.apply(cx, |ws| drop(ws.reattach(id))))
                })
        });
        h_flex()
            .w_full()
            .h(rems_from_px(28.))
            .flex_none()
            .px_2()
            .gap_2()
            .items_center()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .children(first)
            .children(window_badge)
            .child(div().flex_1())
            .children(reattach)
            .children(dictation)
            .children(badge)
            .child(settings)
            .children(last)
            .into_any_element()
    }

    /// A daemon of another build here, and this window has no terminal to
    /// show: the Reopen in the terminal's place, not only at the foot of
    /// the list, since `molf DIR` from a hotkey otherwise opens a window
    /// with nothing in it (DM13–DM20). With the list's edge.
    pub(super) fn other_build(&self, shell: &Shell, cx: &App) -> Option<(AnyElement, bool)> {
        use gpui_kit::component::{button::Button, v_flex};
        let status = shell.status(LOCAL);
        let action = status.action.filter(|action| *action == Action::Reopen)?;
        let window = shell.model().window(self.id)?;
        if window.groups().any(|group| group.tabs().iter().any(|tab| tab.session().is_some())) {
            return None;
        }
        let theme = cx.theme();
        let panel =
            div()
                .debug_selector(|| "other-build".into())
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.background)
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
                        .children(status.detail.into_iter().map(|body| {
                            div().text_sm().text_color(theme.muted_foreground).child(SharedString::from(body))
                        }))
                        .child(
                            h_flex().child(
                                Button::new("other-build-restart")
                                    .debug_selector(|| "other-build-restart".into())
                                    .label(crate::gui::host::status::label(action))
                                    .small()
                                    .on_click(move |_, _, cx| {
                                        shell::later(cx, move |shell, cx| shell.act_on(LOCAL, action, cx))
                                    }),
                            ),
                        ),
                )
                .into_any_element();
        Some((panel, shell.list_edge() == molf_layout::ListEdge::Right))
    }

    /// What the window says when it has nothing to show, or no daemon:
    /// only this machine's line is the window's to speak of, and of it
    /// only what leaves the window nothing to show; anything else is a line
    /// at the foot of the list, as for any host (D211).
    pub(super) fn status(&self, shell: &Shell, cx: &App) -> Option<AnyElement> {
        let status = shell.status(LOCAL);
        if !status.bar {
            return None;
        }
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let waiting = shell.keyring_waiting();
        let theme = cx.theme();
        // A wait is grey; what did not happen is red, with its sign (D157).
        let error = status.level == molf_core::status::Level::Error;
        let (background, text) =
            if error { (theme.danger.opacity(0.12), theme.danger) } else { (theme.secondary, theme.muted_foreground) };
        Some(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .gap_2()
                .text_sm()
                .bg(background)
                .text_color(text)
                .when(error, |this| this.child(Icon::new(IconName::CircleX).size_4().text_color(text)))
                .child(
                    div()
                        .flex_1()
                        .child(status.title)
                        .children(status.detail.filter(|_| waiting).map(|detail| div().text_xs().child(detail))),
                )
                // The password window may open where nobody looks — another
                // workspace, behind this one: the way on is here too (D337).
                .when(waiting, |this| {
                    this.child(
                        Button::new("keyring-wait-skip")
                            .debug_selector(|| "keyring-wait-skip".into())
                            .label(crate::t!("daemon-keyring-wait-skip"))
                            .small()
                            .ghost()
                            .on_click(|_, _, cx| crate::gui::shell::later(cx, |shell, _| shell.skip_keyring_wait())),
                    )
                })
                .into_any_element(),
        )
    }
}

/// Whether `window` has `session` on screen: the selected tab of one of its
/// groups, not merely one of its tabs.
fn shows(model: &molf_layout::Workspace, window: WindowId, session: crate::gui::table::Key) -> bool {
    model
        .window(window)
        .is_some_and(|w| w.groups().any(|group| group.selected().and_then(|tab| tab.session()) == Some(session)))
}
