//! How a terminal looks, as one value handed to every terminal view: the font
//! and behaviour from `settings.json`, the colours from the active theme (T11).

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Hsla, Rgba, SharedString};
use molf_proto::CursorShape;
use molf_settings::gui::{Bell, Cursor, TerminalLook as Settings};

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalColors {
    pub foreground: u32,
    pub background: u32,
    /// Sixteen ANSI colours, `0xRRGGBB`.
    pub palette: [u32; 16],
}

impl TerminalColors {
    /// What screens are painted with here, and what a daemon is told of
    /// this window's theme (T11).
    pub fn theme(&self) -> molf_proto::Theme {
        molf_proto::Theme { fg: self.foreground, bg: self.background, ansi: self.palette }
    }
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
    /// The shape when the program asks for none (T11).
    pub cursor: CursorShape,
    pub colors: TerminalColors,
    /// Pictures are asked for and drawn (`terminal.images.show`, D363).
    pub show_images: bool,
}

fn rgb(color: Hsla) -> u32 {
    let Rgba { r, g, b, .. } = Rgba::from(color);
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

/// The palette comes out of the theme's own fields: background and foreground
/// are black and white, the six base hues are the six colours, and the bright
/// variants are the theme's `*_light` (T11). `terminal.palette` overrides it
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
        if theme.is_dark() { rgb(gpui_kit::white()) } else { background },
    ];
    let palette = settings.palette.map_or(derived, |colors| colors.map(|color| color.rgb()));
    TerminalColors { foreground, background, palette }
}

/// `zoom` is `appearance.zoom`: the terminal grows with the rest of the
/// window, while `font_size` stays the size at 100% (D159).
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
        show_images: settings.images.show,
    }
}
