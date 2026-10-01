//! How a terminal looks, as one value handed to every terminal view: the font
//! and behaviour from `settings.json`, the colours from the active theme (T12).

use gpui::{App, Hsla, Rgba, SharedString};
use gpui_component::ActiveTheme as _;
use molf_proto::CursorShape;
use molf_settings::gui::{Bell, Cursor, TerminalLook as Settings};

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalColors {
    pub foreground: u32,
    pub background: u32,
    /// Sixteen ANSI colours, `0xRRGGBB`.
    pub palette: [u32; 16],
}

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalLook {
    /// Shared: every frame of every terminal names it.
    pub font_family: SharedString,
    pub font_size: f32,
    pub confirm_multiline_paste: bool,
    /// A finished selection goes to the clipboard as `Copy` would put it.
    pub copy_on_select: bool,
    pub primary_selection: bool,
    pub visual_bell: bool,
    /// The shape when the program asks for none (T13).
    pub cursor: CursorShape,
    pub colors: TerminalColors,
}

fn rgb(color: Hsla) -> u32 {
    let Rgba { r, g, b, .. } = Rgba::from(color);
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

/// The theme's colours for the terminal, taken before the window's own greys
/// replace the theme's in the widget library (D170).
struct ThemeColors(TerminalColors);

impl gpui::Global for ThemeColors {}

pub fn keep_theme_colors(cx: &mut App) {
    let colors = from_theme(cx);
    cx.set_global(ThemeColors(colors));
}

/// `terminal.palette` overrides the theme's sixteen whole; a program's own
/// OSC 4 stays the engine's business.
pub fn colors(settings: &Settings, cx: &App) -> TerminalColors {
    let theme = cx.try_global::<ThemeColors>().map(|kept| kept.0.clone()).unwrap_or_else(|| from_theme(cx));
    match settings.palette {
        Some(palette) => TerminalColors { palette: palette.map(|color| color.rgb()), ..theme },
        None => theme,
    }
}

/// The palette comes out of the theme's own fields: background and foreground
/// are black and white, the six base hues are the six colours, and the bright
/// variants are the theme's `*_light` (T12).
fn from_theme(cx: &App) -> TerminalColors {
    let theme = cx.theme();
    let (foreground, background) = (rgb(theme.foreground), rgb(theme.background));
    let derived = [
        // A dark theme's "black" is its background; a light theme's is its
        // text — either way the darker of the two, so `ls --color` stays
        // readable on white as well.
        if theme.is_dark() { background } else { foreground },
        rgb(theme.red),
        rgb(theme.green),
        rgb(theme.yellow),
        rgb(theme.blue),
        rgb(theme.magenta),
        rgb(theme.cyan),
        if theme.is_dark() { foreground } else { rgb(theme.muted) },
        rgb(theme.muted_foreground),
        rgb(theme.red_light),
        rgb(theme.green_light),
        rgb(theme.yellow_light),
        rgb(theme.blue_light),
        rgb(theme.magenta_light),
        rgb(theme.cyan_light),
        if theme.is_dark() { rgb(gpui::white()) } else { background },
    ];
    TerminalColors { foreground, background, palette: derived }
}

/// `zoom` is `appearance.zoom`: the terminal grows with the rest of the
/// window, while `font_size` stays the size at 100% (D192).
pub fn terminal_look(settings: &Settings, zoom: f32, cx: &App) -> TerminalLook {
    TerminalLook {
        font_family: SharedString::from(settings.font_family.clone()),
        font_size: settings.font_size.get() * crate::gui::scale::clamp(zoom),
        confirm_multiline_paste: settings.confirm_multiline_paste,
        copy_on_select: settings.copy_on_select,
        primary_selection: settings.primary_selection,
        visual_bell: settings.bell == Bell::Visual,
        cursor: match settings.cursor {
            Cursor::Block => CursorShape::Block,
            Cursor::Bar => CursorShape::Bar,
            Cursor::Underline => CursorShape::Underline,
        },
        colors: colors(settings, cx),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, WindowAppearance};
    use gpui_component::ThemeMode;
    use molf_settings::gui::{Appearance, Mode};

    /// The Mac window has no theme library (D174): it reads each theme's
    /// terminal colours from a table this derives, so both windows paint a
    /// theme alike. `MOLF_WRITE_THEMES=1` rewrites the table.
    #[gpui::test]
    fn the_mac_window_carries_every_theme_s_terminal_colours(cx: &mut TestAppContext) {
        let table = cx.update(|cx| {
            gpui_component::init(cx);
            crate::themes::init(cx);
            let mut table = serde_json::Map::new();
            for (name, mode) in crate::themes::available(cx) {
                let dark = mode == ThemeMode::Dark;
                let appearance = Appearance {
                    mode: if dark { Mode::Dark } else { Mode::Light },
                    language: "system".into(),
                    light: name.to_string(),
                    dark: name.to_string(),
                    custom: None,
                    zoom: molf_settings::values::PositiveF32::try_from(1.0).unwrap(),
                };
                crate::themes::apply(&appearance, WindowAppearance::Dark, cx);
                let colors = cx.global::<super::ThemeColors>().0.clone();
                table.insert(
                    name.to_string(),
                    serde_json::json!({ "dark": dark, "fg": colors.foreground, "bg": colors.background, "palette": colors.palette }),
                );
            }
            serde_json::to_string_pretty(&table).unwrap() + "\n"
        });
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apple/Mac/Themes.json");
        if std::env::var_os("MOLF_WRITE_THEMES").is_some() {
            std::fs::write(&path, &table).unwrap();
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(committed == table, "apple/Mac/Themes.json is stale: run with MOLF_WRITE_THEMES=1");
    }
}
