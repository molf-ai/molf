//! The window's own strip above the layout, and what fills a window that
//! has no terminal to show while this machine's daemon has something to say.

use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use gpui_kit::{AnyElement, App, SharedString, div, prelude::*};
use molf_keymap::actions::{settings as settings_actions, workspace as ws_actions};
use molf_layout::WindowId;
use molf_settings::gui::Side as SidebarSide;

use super::WindowView;
use crate::gui::scale::rems_from_px;
use crate::gui::shell::{self, Shell};
use crate::t;

/// How high the top bar is: what lies over the window's content — a
/// picture's viewer — begins under it.
pub(super) const HEIGHT: f32 = 28.;

impl WindowView {
    /// The window's own strip above the layout: the Activity button —
    /// everything molf has to say beside the terminals (D342) — and the way
    /// into the settings window (C12, C13).
    pub(super) fn top_bar(&self, shell: &Shell, me: gpui_kit::WeakEntity<Self>, cx: &App) -> AnyElement {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let activity = crate::gui::activity::view::button(shell, self.id, self.activity_open, me, cx);
        let theme = cx.theme();
        // No theme menu beside it: the settings window's Appearance page is
        // the one place for that choice.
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
        // A window with one terminal puts it back where it came from (W8).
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
            .h(rems_from_px(HEIGHT))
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
            .children(activity)
            .child(settings)
            .children(last)
            .into_any_element()
    }

    /// A window with no terminal to show while this machine's daemon has
    /// something to say — it did not come up, it is of another build —
    /// says it large in the
    /// terminals' place: `molf DIR` from a hotkey otherwise opens a window
    /// with nothing in it (DM13–DM20, D342). With the list's edge.
    pub(super) fn empty_area(&self, shell: &Shell, cx: &App) -> Option<(AnyElement, bool)> {
        let window = shell.model().window(self.id)?;
        if window.groups().any(|group| group.tabs().iter().any(|tab| tab.session().is_some())) {
            return None;
        }
        let large = crate::gui::activity::view::large(shell, cx)?;
        Some((large, shell.list_edge() == molf_layout::ListEdge::Right))
    }
}

/// Whether `window` has `session` on screen: the selected tab of one of its
/// groups, not merely one of its tabs.
pub fn shows(model: &molf_layout::Workspace, window: WindowId, session: crate::gui::table::Key) -> bool {
    model
        .window(window)
        .is_some_and(|w| w.groups().any(|group| group.selected().and_then(|tab| tab.session()) == Some(session)))
}
