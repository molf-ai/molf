//! How a terminal looks, as one value handed to every terminal view: the font
//! and behaviour from `settings.json`, the colours from the active theme (T12).

use gpui::{App, Hsla, Rgba};
use gpui_component::ActiveTheme as _;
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
    pub font_family: String,
    pub font_size: f32,
    pub confirm_multiline_paste: bool,
    pub primary_selection: bool,
    pub visual_bell: bool,
    pub cursor: String,
    pub colors: TerminalColors,
}

fn rgb(color: Hsla) -> u32 {
    let Rgba { r, g, b, .. } = Rgba::from(color);
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

fn parse_hex(text: &str) -> Option<u32> {
    u32::from_str_radix(text.strip_prefix('#')?, 16).ok().filter(|_| text.len() == 7)
}

/// The palette comes out of the theme's own fields: background and foreground
/// are black and white, the six base hues are the six colours, and the bright
/// variants are the theme's `*_light` (T12). `terminal.palette` overrides it
/// whole; a program's own OSC 4 stays the engine's business.
pub fn colors(settings: &Settings, cx: &App) -> TerminalColors {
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
    let palette = settings
        .palette
        .as_ref()
        .and_then(|colors| colors.iter().map(|c| parse_hex(c)).collect::<Option<Vec<u32>>>())
        .and_then(|colors| <[u32; 16]>::try_from(colors).ok())
        .unwrap_or(derived);
    TerminalColors { foreground, background, palette }
}

pub fn terminal_look(settings: &Settings, cx: &App) -> TerminalLook {
    TerminalLook {
        font_family: settings.font_family.clone(),
        font_size: settings.font_size,
        confirm_multiline_paste: settings.confirm_multiline_paste,
        primary_selection: settings.primary_selection,
        visual_bell: settings.bell == Bell::Visual,
        cursor: match settings.cursor {
            Cursor::Block => "block",
            Cursor::Bar => "bar",
            Cursor::Underline => "underline",
        }
        .to_string(),
        colors: colors(settings, cx),
    }
}
