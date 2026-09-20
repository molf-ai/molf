//! A tab as the dock sees it (W20, W21): one panel type for every kind of
//! content, holding a view and knowing which tab it is.
//!
//! The panel is created once per tab and lives with the tab, not with the
//! dock: moving between groups, docks and windows is taking the panel out of
//! one place and putting it into another. The dock says the same "removed" in
//! three different situations, so the panel is told beforehand which one it
//! is (D15, D23).

use gpui::{AnyView, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window, div, prelude::*};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};

use super::{
    state::{TabId, WindowId},
    workspace::Workspace,
};

/// The name the dock persists panels under. Never changes.
pub const TAB_PANEL: &str = "Tab";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// The person closed the tab: a terminal's session runs on (D23).
    Hide,
    /// The panel is being carried to another place; nothing ends.
    Move,
    /// The tab is going away together with what it showed.
    Drop,
}

pub struct TabPanel {
    pub tab: TabId,
    pub window: WindowId,
    content: AnyView,
    focus: FocusHandle,
    workspace: Entity<Workspace>,
    /// What the next "removed" from the dock means.
    pub removal: Removal,
    focus_window: Option<gpui::WindowId>,
    focus_subscription: Option<Subscription>,
}

impl TabPanel {
    pub fn new(tab: TabId, window: WindowId, content: AnyView, focus: FocusHandle, workspace: Entity<Workspace>) -> Self {
        Self { tab, window, content, focus, workspace, removal: Removal::Hide, focus_window: None, focus_subscription: None }
    }

    pub fn requires_live_paint(&self, cx: &App) -> bool {
        self.content.clone().downcast::<super::viewer::DocumentView>().ok().is_some_and(|view| view.read(cx).is_preview())
    }

    fn report_active(&self, cx: &mut Context<Self>) {
        let (workspace, window, tab) = (self.workspace.clone(), self.window, self.tab);
        cx.defer(move |cx| workspace.update(cx, |ws, cx| ws.tab_activated(window, tab, cx)));
    }
}

impl EventEmitter<PanelEvent> for TabPanel {}

impl Focusable for TabPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for TabPanel {
    fn panel_name(&self) -> &'static str {
        TAB_PANEL
    }

    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(TAB_PANEL);
        state.info = PanelInfo::panel(serde_json::json!({ "tab": self.tab.0 }));
        state
    }

    /// The dock is mid-update when it says so; the workspace hears it a tick
    /// later, when nothing is leased.
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Each split has a selected tab. Selecting a replacement in the
        // source split must not overwrite the window's keyboard-active tab.
        // Focus-in (including the initial render) reports the destination.
        if !active || !self.focus.contains_focused(window, cx) {
            return;
        }
        self.report_active(cx);
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let removal = std::mem::replace(&mut self.removal, Removal::Hide);
        if removal == Removal::Move {
            return;
        }
        let (workspace, tab) = (self.workspace.clone(), self.tab);
        cx.defer(move |cx| workspace.update(cx, |ws, cx| ws.tab_removed_from_dock(tab, removal, cx)));
    }
}

impl Panel for TabPanel {
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for TabPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_window != Some(window.window_handle().window_id()) {
            self.focus_window = Some(window.window_handle().window_id());
            // Each split has an active tab, but the workspace needs the one
            // receiving input. The dock emits no activation when focus moves
            // between already-active tabs in different splits.
            self.focus_subscription = Some(cx.on_focus_in(&self.focus, window, |this, _, cx| this.report_active(cx)));
            if self.focus.contains_focused(window, cx) {
                self.report_active(cx);
            }
        }
        div().size_full().child(self.content.clone())
    }
}

/// Panels made for tabs of a saved layout that have nothing left to show. The
/// window that loaded the layout takes them out again once the dock is done.
#[derive(Default)]
pub struct GonePanels(pub Vec<Entity<GonePanel>>);

impl gpui::Global for GonePanels {}

/// What a saved layout's tab becomes when there is nothing left to show in it:
/// invisible, and gone from the dock as soon as the dock is done loading.
pub struct GonePanel {
    focus: FocusHandle,
}

impl GonePanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { focus: cx.focus_handle() }
    }
}

impl EventEmitter<PanelEvent> for GonePanel {}

impl Focusable for GonePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for GonePanel {
    fn panel_name(&self) -> &'static str {
        "Gone"
    }

    fn visible(&self, _: &App) -> bool {
        false
    }
}

impl Panel for GonePanel {}

impl Render for GonePanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
