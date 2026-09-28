//! The window's own colours: the system greys of the macOS design
//! (2026-09-28), light and dark. The theme colours the terminal; the window
//! around it follows the appearance, as a Mac app does (D170).

use std::sync::LazyLock;

use gpui::{App, Hsla, rgb, rgba};
use gpui_component::{ActiveTheme as _, Theme};

pub struct Chrome {
    pub window: Hsla,
    pub window_edge: Hsla,
    pub sidebar: Hsla,
    pub sidebar_edge: Hsla,
    pub text: Hsla,
    pub secondary: Hsla,
    pub capsule: Hsla,
    pub capsule_edge: Hsla,
    pub strip: Hsla,
    pub tab_selected: Hsla,
    pub divider: Hsla,
    pub pane_header: Hsla,
    pub pane_header_focused: Hsla,
    pub selection: Hsla,
    pub on_selection: Hsla,
    pub on_selection_secondary: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub glass: Hsla,
    pub glass_edge: Hsla,
    pub dot: Hsla,
    pub control: Hsla,
    pub hover: Hsla,
    pub recording: Hsla,
    pub border: Hsla,
    pub scrim: Hsla,
    pub card: Hsla,
    pub card_edge: Hsla,
    pub segment: Hsla,
    pub field: Hsla,
}

fn dark() -> Chrome {
    Chrome {
        window: rgb(0x29292D).into(),
        window_edge: rgb(0x444448).into(),
        sidebar: rgb(0x29292D).into(),
        sidebar_edge: rgb(0x444448).into(),
        text: rgb(0xE5E5E6).into(),
        secondary: rgb(0x98989D).into(),
        capsule: rgb(0x323236).into(),
        capsule_edge: rgba(0xFFFFFF1A).into(),
        strip: rgb(0x1E1E1F).into(),
        tab_selected: rgb(0x3C3C3F).into(),
        divider: rgb(0x444448).into(),
        pane_header: rgb(0x232326).into(),
        pane_header_focused: rgb(0x2E2E32).into(),
        selection: rgb(0x585858).into(),
        on_selection: rgb(0xFFFFFF).into(),
        on_selection_secondary: rgb(0xB4B4B8).into(),
        accent: rgb(0x0B63CE).into(),
        on_accent: rgb(0xFFFFFF).into(),
        glass: rgb(0x3C3C3F).into(),
        glass_edge: rgba(0xFFFFFF26).into(),
        dot: rgb(0x0A84FF).into(),
        control: rgb(0x3A3A3C).into(),
        hover: rgba(0xFFFFFF0F).into(),
        recording: rgb(0xFF453A).into(),
        border: rgb(0x3A3A3C).into(),
        scrim: rgba(0x00000040).into(),
        card: rgb(0x262628).into(),
        card_edge: rgba(0xFFFFFF14).into(),
        segment: rgb(0x636366).into(),
        field: rgb(0x1E1E20).into(),
    }
}

fn light() -> Chrome {
    Chrome {
        window: rgb(0xF6F6F7).into(),
        window_edge: rgb(0xD8D8DA).into(),
        sidebar: rgb(0xF6F6F7).into(),
        sidebar_edge: rgb(0xD8D8DA).into(),
        text: rgb(0x1D1D1F).into(),
        secondary: rgb(0x6E6E73).into(),
        capsule: rgb(0xFFFFFF).into(),
        capsule_edge: rgba(0x0000001F).into(),
        strip: rgb(0xE8E8EA).into(),
        tab_selected: rgb(0xFFFFFF).into(),
        divider: rgb(0xD8D8DA).into(),
        pane_header: rgb(0xEFEFF1).into(),
        pane_header_focused: rgb(0xE4E4E7).into(),
        selection: rgb(0xDCDCDE).into(),
        on_selection: rgb(0x1D1D1F).into(),
        on_selection_secondary: rgb(0x5E5E63).into(),
        accent: rgb(0x0B63CE).into(),
        on_accent: rgb(0xFFFFFF).into(),
        glass: rgb(0xFFFFFF).into(),
        glass_edge: rgba(0x0000001A).into(),
        dot: rgb(0x007AFF).into(),
        control: rgb(0xE5E5EA).into(),
        hover: rgba(0x0000000D).into(),
        recording: rgb(0xFF3B30).into(),
        border: rgb(0xD1D1D6).into(),
        scrim: rgba(0x00000026).into(),
        card: rgb(0xFFFFFF).into(),
        card_edge: rgba(0x00000014).into(),
        segment: rgb(0xFFFFFF).into(),
        field: rgb(0xFFFFFF).into(),
    }
}

static DARK: LazyLock<Chrome> = LazyLock::new(dark);
static LIGHT: LazyLock<Chrome> = LazyLock::new(light);

/// The palette of the appearance on screen now.
pub fn chrome(cx: &App) -> &'static Chrome {
    if cx.theme().is_dark() { &DARK } else { &LIGHT }
}

/// The widget library's colours from the same palette, so a dialog, a menu
/// or a field looks like the window it opens in.
pub fn dress(theme: &mut Theme) {
    let c: &Chrome = if theme.is_dark() { &DARK } else { &LIGHT };
    let colors = &mut theme.colors;
    colors.background = c.window;
    colors.foreground = c.text;
    colors.muted = c.control;
    colors.muted_foreground = c.secondary;
    colors.border = c.border;
    colors.input = c.border;
    colors.ring = c.dot;
    colors.popover = c.capsule;
    colors.popover_foreground = c.text;
    colors.accent = c.accent;
    colors.accent_foreground = c.on_accent;
    colors.primary = c.dot;
    colors.primary_hover = c.accent;
    colors.primary_active = c.accent;
    colors.primary_foreground = c.on_accent;
    colors.secondary = c.control;
    colors.secondary_hover = c.hover;
    colors.secondary_active = c.control;
    colors.secondary_foreground = c.text;
    colors.list = c.sidebar;
    colors.list_hover = c.hover;
    colors.list_active = c.accent;
    colors.list_active_border = c.accent;
    colors.sidebar = c.sidebar;
    colors.sidebar_border = c.sidebar_edge;
    colors.sidebar_foreground = c.text;
    colors.sidebar_accent = c.selection;
    colors.sidebar_accent_foreground = c.on_selection;
    colors.tab_bar = c.strip;
    colors.tab = c.strip;
    colors.tab_active = c.tab_selected;
    colors.tab_foreground = c.secondary;
    colors.tab_active_foreground = c.text;
    colors.title_bar = c.window;
    colors.title_bar_border = c.window_edge;
    colors.overlay = c.scrim;
    colors.window_border = c.window_edge;
    colors.drop_target = c.dot.opacity(0.18);
    colors.selection = c.dot.opacity(0.35);
    colors.caret = c.dot;
    colors.link = c.dot;
    colors.button = c.control;
    colors.button_hover = c.control;
    colors.button_active = c.control;
    colors.button_foreground = c.text;
    colors.button_primary = c.dot;
    colors.button_primary_hover = c.accent;
    colors.button_primary_active = c.accent;
    colors.button_primary_foreground = c.on_accent;
    colors.button_secondary = c.control;
    colors.button_secondary_hover = c.control;
    colors.button_secondary_active = c.control;
    colors.button_secondary_foreground = c.text;
    theme.radius = gpui::px(8.);
    theme.radius_lg = gpui::px(22.);
    // The library draws from tokens it resolved when the theme changed; they
    // are taken again from the colours as dressed.
    theme.tokens = gpui_component::ThemeTokens::from(theme.colors);
}
