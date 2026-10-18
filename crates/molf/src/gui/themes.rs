//! Themes: the widget library's registry, fed with its own theme files,
//! which ship inside the binary — no file on disk decides what the window
//! looks like (the same reasoning as D12 for strings).
//!
//! The library's model is one light theme, one dark theme and a mode. The
//! desktop's light/dark choice comes from GPUI (the portal on Linux); the
//! palettes come from the JSON files here. Nothing is read from GTK or Qt.

use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{App, SharedString, WindowAppearance, px};

use molf_settings::gui::{Appearance, Mode};

use crate::gui::scale;

/// Every theme file from GPUI Kit — verbatim but for Tokyo Night, which
/// carries its palette's whole token set (see `themes/NOTICE`).
const EMBEDDED: &[(&str, &str)] = &[
    ("adventure", include_str!("../../themes/adventure.json")),
    ("alduin", include_str!("../../themes/alduin.json")),
    ("asciinema", include_str!("../../themes/asciinema.json")),
    ("aurora", include_str!("../../themes/aurora.json")),
    ("ayu", include_str!("../../themes/ayu.json")),
    ("catppuccin", include_str!("../../themes/catppuccin.json")),
    ("everforest", include_str!("../../themes/everforest.json")),
    ("fahrenheit", include_str!("../../themes/fahrenheit.json")),
    ("flexoki", include_str!("../../themes/flexoki.json")),
    ("gruvbox", include_str!("../../themes/gruvbox.json")),
    ("harper", include_str!("../../themes/harper.json")),
    ("hybrid", include_str!("../../themes/hybrid.json")),
    ("jellybeans", include_str!("../../themes/jellybeans.json")),
    ("kibble", include_str!("../../themes/kibble.json")),
    ("macos-classic", include_str!("../../themes/macos-classic.json")),
    ("mellifluous", include_str!("../../themes/mellifluous.json")),
    ("molokai", include_str!("../../themes/molokai.json")),
    ("solarized", include_str!("../../themes/solarized.json")),
    ("spaceduck", include_str!("../../themes/spaceduck.json")),
    ("tokyonight", include_str!("../../themes/tokyonight.json")),
    ("twilight", include_str!("../../themes/twilight.json")),
];

pub fn init(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for (name, json) in EMBEDDED {
        if let Err(error) = registry.load_themes_from_str(json) {
            tracing::warn!("theme file {name} did not load: {error}");
        }
    }
}

/// Names and modes of everything the registry knows, sorted the way the
/// library sorts them: defaults first, then by name.
pub fn available(cx: &App) -> Vec<(SharedString, ThemeMode)> {
    ThemeRegistry::global(cx).sorted_themes().iter().map(|t| (t.name.clone(), t.mode)).collect()
}

/// Install the two named themes and pick the mode. Fonts are ours on top of
/// any theme: the families travel inside the binary (D2).
pub fn apply(settings: &Appearance, appearance: WindowAppearance, cx: &mut App) {
    let (light, dark) = {
        let registry = ThemeRegistry::global(cx);
        let light = registry
            .themes()
            .get(settings.light.as_str())
            .cloned()
            .unwrap_or_else(|| registry.default_light_theme().clone());
        let dark = registry
            .themes()
            .get(settings.dark.as_str())
            .cloned()
            .unwrap_or_else(|| registry.default_dark_theme().clone());
        (light, dark)
    };
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    let mode = match settings.mode {
        Mode::System => ThemeMode::from(appearance),
        Mode::Light => ThemeMode::Light,
        Mode::Dark => ThemeMode::Dark,
    };
    // `change`, not a mode set inside `update`: the files of a mode that did
    // not change may have been swapped above, and only `change` reloads them.
    Theme::change(mode, None, cx);
    // `update` keeps the Base layer's copy of the theme in step and redraws
    // every window; a bare `global_mut` edit would reach neither.
    let zoom = scale::clamp(settings.zoom.get());
    Theme::update(cx, |theme| {
        theme.font_family = SharedString::from(crate::gui::fonts::ui_family());
        theme.mono_font_family = SharedString::from(crate::gui::fonts::MONO_FAMILY);
        // The Kit's `Root` makes this the window's rem, so the zoom reaches
        // every size given in rems (D159). Set outright each time: no theme
        // file carries a font size, so nothing else would put it back.
        theme.font_size = px(scale::BASE_REM * zoom);
        theme.mono_font_size = px(scale::BASE_MONO * zoom);
        // The shapes are ours on top of any theme as well (D287): the
        // library rounds its inputs, buttons, menus and dialogs with these,
        // and they are pixels, so the zoom is applied here.
        theme.radius = px(crate::gui::look::HOVER_RADIUS * zoom);
        theme.radius_lg = px(crate::gui::look::PANEL_RADIUS * zoom);
    });
}
