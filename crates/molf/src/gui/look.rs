//! How molf looks beyond what a theme file says. A terminal's look, as one
//! value handed to every terminal view: the font and behaviour from
//! `settings.json`, the colours from the active theme (T12). And the window's
//! surfaces (D287): how much of the desktop shows through, and the shapes the
//! layout is drawn in — named here once, so the look can be tuned after it
//! has been seen instead of hunted for across the views.

use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{App, Hsla, Pixels, Point, Rgba, SharedString, WindowBackgroundAppearance, point, px};
use molf_proto::CursorShape;
use molf_settings::gui::{Bell, Cursor, TerminalLook as Settings, WindowLook};

// ── Shapes ──────────────────────────────────────────────────────────────
//
// Sizes are pixels at 100% and go through `rems_from_px`, so they follow the
// zoom with the rest of the interface (D159).

/// The gap between two cards, and between a card and the window's edge.
pub const GAP: f32 = 6.0;
/// A card: a group of tabs, the session list, the status line.
pub const CARD_RADIUS: f32 = 12.0;
/// A control inside a card: a tab, a strip's button, a chip.
pub const CONTROL_RADIUS: f32 = 8.0;
/// A hover or selection mark, and the widget library's own `radius`, which
/// rounds its inputs, buttons and menus alike.
pub const HOVER_RADIUS: f32 = 6.0;
/// Dialogs, sheets, notifications: the library's `radius_lg`.
pub const PANEL_RADIUS: f32 = 12.0;
/// A group's strip of tabs: a pill bar inside the top of its card.
pub const STRIP_HEIGHT: f32 = 32.0;
pub const STRIP_RADIUS: f32 = 10.0;
/// The strip's distance from the card's edges.
pub const STRIP_INSET: f32 = 4.0;
/// A tab is this much lower than its strip, half above and half below.
pub const TAB_INSET: f32 = 6.0;
/// What is shown in a card stays this far from its edges. GPUI clips only to
/// rectangles: content that reached the rounded corners would square them.
pub const CONTENT_INSET: f32 = 6.0;

// ── Fills ───────────────────────────────────────────────────────────────

/// The hairline round a card: the theme's text colour at this alpha.
pub const HAIRLINE_ALPHA: f32 = 0.08;
/// The strip's own fill over its card: the theme's text colour at this
/// alpha, enough to read as a bar without hiding the card under it.
pub const STRIP_ALPHA: f32 = 0.035;
/// A hovered tab or button inside a strip: the text colour at this alpha.
pub const HOVER_ALPHA: f32 = 0.07;
/// Where the keyboard is — the active card of a split, the tab in front of
/// it — an edge of the accent at this alpha.
pub const ACCENT_EDGE_ALPHA: f32 = 0.4;
/// How much of a card is its own paint rather than the window's frame under
/// it. GPUI cannot cut a hole in what is already painted, so a card over the
/// translucent frame is a second layer; the frame is made as much clearer as
/// this layer adds (see [`Surfaces`]). Lower, and the gaps between the cards
/// are nearly as opaque as the cards; higher, and they clear up.
pub const CARD_LAYER: f32 = 0.5;

// ── macOS window buttons ────────────────────────────────────────────────

/// From the left edge of the top-left card's strip to the first button, in
/// window pixels: the buttons do not follow the zoom.
pub const TRAFFIC_LIGHTS_X: f32 = 12.0;
/// The room the three buttons take in that strip, margins included.
pub const TRAFFIC_LIGHTS_SPACE: f32 = 78.0;
/// Half the height AppKit gives a button's frame: what centres it.
const TRAFFIC_LIGHT_HALF: f32 = 8.0;

/// Where the window's buttons go at `zoom`: centred on the strip of the card
/// in the top left corner, so that strip is the titlebar.
pub fn traffic_lights(zoom: f32) -> Point<Pixels> {
    let zoom = crate::gui::scale::clamp(zoom);
    // The card's border is a pixel whatever the zoom.
    let (left, top) = (GAP * zoom + 1.0 + STRIP_INSET * zoom, GAP * zoom + 1.0 + STRIP_INSET * zoom);
    point(px(left + TRAFFIC_LIGHTS_X), px(top + STRIP_HEIGHT * zoom / 2.0 - TRAFFIC_LIGHT_HALF))
}

/// How see-through the window is, from `window` in `settings.json` (D287).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surfaces {
    /// Of a card, and so of a terminal's default background: what the
    /// setting names. 1 is opaque.
    pub opacity: f32,
    pub blur: bool,
}

impl Surfaces {
    pub fn new(window: &WindowLook) -> Self {
        Self { opacity: window.opacity.get().clamp(0.0, 1.0), blur: window.blur }
    }

    /// What the window asks the desktop for. Opaque costs nothing, and only
    /// an opaque window gets the desktop's own text rendering.
    pub fn backdrop(self) -> WindowBackgroundAppearance {
        match (self.opacity >= 1.0, self.blur) {
            (true, _) => WindowBackgroundAppearance::Opaque,
            (false, true) => WindowBackgroundAppearance::Blurred,
            (false, false) => WindowBackgroundAppearance::Transparent,
        }
    }

    /// The alpha of the frame — the window under and between the cards —
    /// chosen so that a card over it comes out at exactly `opacity`:
    /// `1 - (1 - frame) * (1 - CARD_LAYER) = opacity`.
    fn frame_alpha(self) -> f32 {
        (1.0 - (1.0 - self.opacity) / (1.0 - CARD_LAYER)).clamp(0.0, 1.0)
    }

    /// The window's frame: the theme's title bar colour, which every theme
    /// sets a shade apart from its background.
    pub fn frame(self, theme: &Theme) -> Hsla {
        theme.title_bar.opacity(self.frame_alpha())
    }

    /// The paint that makes a card over [`Self::frame`] look like `color` at
    /// the window's opacity: the layer is `CARD_LAYER` of the result, and its
    /// colour makes up for the frame showing through the rest. Over a frame
    /// lighter than the card the sum can leave 0..1 and is clamped: a light
    /// theme's card then comes out a shade off.
    pub fn card(self, color: Hsla, theme: &Theme) -> Hsla {
        let (want, under) = (Rgba::from(color), Rgba::from(theme.title_bar));
        let lift = (1.0 - CARD_LAYER) * self.frame_alpha() / CARD_LAYER;
        let channel = |want: f32, under: f32| (want + lift * (want - under)).clamp(0.0, 1.0);
        Hsla::from(Rgba {
            r: channel(want.r, under.r),
            g: channel(want.g, under.g),
            b: channel(want.b, under.b),
            a: CARD_LAYER,
        })
    }

    /// A card's hairline edge.
    pub fn hairline(theme: &Theme) -> Hsla {
        theme.foreground.opacity(HAIRLINE_ALPHA)
    }
}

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
    /// The shape when the program asks for none (T13).
    pub cursor: CursorShape,
    pub colors: TerminalColors,
    /// `window.opacity`: what a background a program set for itself is
    /// painted at; the theme's own is the card's (D287).
    pub opacity: f32,
}

fn rgb(color: Hsla) -> u32 {
    let Rgba { r, g, b, .. } = Rgba::from(color);
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

/// The palette comes out of the theme's own fields: background and foreground
/// are black and white, the six base hues are the six colours, and the bright
/// variants are the theme's `*_light` (T12) — unless the theme ships a
/// terminal palette of its own ([`THEME_PALETTES`]). `terminal.palette`
/// overrides either whole; a program's own OSC 4 stays the engine's business.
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
    let named = if theme.is_dark() { &theme.dark_theme.name } else { &theme.light_theme.name };
    let shipped = THEME_PALETTES.iter().find(|(name, _)| *name == named.as_ref()).map(|(_, palette)| *palette);
    let palette = settings.palette.map(|colors| colors.map(|color| color.rgb())).or(shipped).unwrap_or(derived);
    TerminalColors { foreground, background, palette }
}

/// Terminal palettes that come with a theme instead of out of its interface
/// colours. Tokyo Night's sixteen are its own — what its iTerm2, Ghostty and
/// kitty files carry — and its black, white and greys are none of the
/// interface's: derived, `ls` and prompts come out a shade off what the
/// theme's users know.
const THEME_PALETTES: &[(&str, [u32; 16])] = &[(
    "Tokyo Night",
    [
        0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6, //
        0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
    ],
)];

/// `zoom` is `appearance.zoom`: the terminal grows with the rest of the
/// window, while `font_size` stays the size at 100% (D159).
pub fn terminal_look(settings: &Settings, zoom: f32, surfaces: Surfaces, cx: &App) -> TerminalLook {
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
        opacity: surfaces.opacity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the desktop `desktop` looks like through the frame and a card
    /// painted `card` over it.
    fn seen(desktop: f32, surfaces: Surfaces, card: Hsla, theme: &Theme) -> [f32; 3] {
        let (frame, card) = (Rgba::from(surfaces.frame(theme)), Rgba::from(card));
        let over = |top: f32, alpha: f32, under: f32| top * alpha + under * (1.0 - alpha);
        let channel = |frame_c: f32, card_c: f32| over(card_c, card.a, over(frame_c, frame.a, desktop));
        [channel(frame.r, card.r), channel(frame.g, card.g), channel(frame.b, card.b)]
    }

    /// D287: whatever is behind the window, a card comes out as its colour
    /// at the window's opacity, though it is painted over the frame.
    #[test]
    fn a_card_over_the_frame_comes_out_at_the_opacity() {
        let colors = gpui_kit::component::ThemeColor {
            title_bar: gpui_kit::rgb(0x16161e).into(),
            ..gpui_kit::component::ThemeColor::default()
        };
        let theme = Theme::from(&colors);
        let want = Rgba::from(Hsla::from(gpui_kit::rgb(0x1a1b26)));
        for opacity in [0.5, 0.82, 1.0] {
            let surfaces = Surfaces { opacity, blur: true };
            let card = surfaces.card(want.into(), &theme);
            for desktop in [0.0, 1.0] {
                let got = seen(desktop, surfaces, card, &theme);
                let expected = [want.r, want.g, want.b].map(|c| c * opacity + desktop * (1.0 - opacity));
                for (g, e) in got.iter().zip(expected) {
                    assert!((g - e).abs() < 1e-3, "opacity {opacity}, desktop {desktop}: {got:?} != {expected:?}");
                }
            }
        }
    }

    #[test]
    fn only_a_see_through_window_asks_for_a_backdrop() {
        let at = |opacity, blur| Surfaces { opacity, blur }.backdrop();
        assert_eq!(at(1.0, true), WindowBackgroundAppearance::Opaque);
        assert_eq!(at(0.82, true), WindowBackgroundAppearance::Blurred);
        assert_eq!(at(0.82, false), WindowBackgroundAppearance::Transparent);
    }
}
