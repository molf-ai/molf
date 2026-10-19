//! How molf looks beyond what a theme file says. A terminal's look, as one
//! value handed to every terminal view: the font and behaviour from
//! `settings.json`, the colours from the active theme (T12). And the window
//! (D287, D289): the sidebar on the window's material, everything else on
//! one island floating over it, how much of the desktop shows through, the
//! shapes and the type sizes — named here once, so the look can be tuned
//! after it has been seen instead of hunted for across the views.

use std::time::Duration;

use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Theme};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, BoxShadow, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Point, Rgba, SharedString, Styled as _, Transformation, WindowBackgroundAppearance,
    div, percentage, point, px,
};
use molf_proto::{AgentState, CursorShape, SessionInfo};
use molf_settings::gui::{Bell, Cursor, TerminalLook as Settings, WindowLook};

use crate::gui::scale::rems_from_px;

// ── Shapes ──────────────────────────────────────────────────────────────
//
// Sizes are pixels at 100% and go through `rems_from_px`, so they follow the
// zoom with the rest of the interface (D159).

/// The island's distance from the window's edges and from the sidebar.
pub const ISLAND_INSET: f32 = 8.0;
pub const ISLAND_RADIUS: f32 = 12.0;
/// The tab bar at the top of the island, and the sidebar's top row beside
/// it: the window's buttons on macOS are centred on it.
pub const TAB_BAR_HEIGHT: f32 = 38.0;
/// A tab: a pill inside the tab bar.
pub const TAB_HEIGHT: f32 = 28.0;
pub const TAB_RADIUS: f32 = 8.0;
/// The line at the foot of the island: host, folder, agent, round trip.
pub const STATUS_HEIGHT: f32 = 24.0;
/// A row of the session list, and a past conversation's line under its
/// project: one line each, alike (D433). Two lines (D289) made a running
/// terminal twice the height of everything around it.
pub const ROW_HEIGHT: f32 = 24.0;
pub const ROW_RADIUS: f32 = 8.0;
/// Where a past conversation's line under a folder's head puts its icon,
/// and so the column a session's glyph is centred on (D433). A worktree's
/// line starts at the same inset; its 11 px icon and 4 px gap are its own
/// (`project.rs`).
pub const LINE_INSET: f32 = 26.0;
/// A conversation's icon, and the gap from it to its title.
pub const LINE_ICON: f32 = 12.0;
pub const LINE_GAP: f32 = 8.0;
/// The sidebar's content stands this far from its edges.
pub const SIDEBAR_PAD: f32 = 10.0;
/// The search pill at the top of the sidebar.
pub const SEARCH_HEIGHT: f32 = 30.0;
/// A hover or selection mark, and the widget library's own `radius`, which
/// rounds its inputs, buttons and menus alike.
pub const HOVER_RADIUS: f32 = 6.0;
/// Every item of the session list — a row, a folder's head, a worktree's
/// line, a conversation's — is marked with this one radius (D350): two
/// radii side by side read as two kinds of thing.
pub const LIST_RADIUS: f32 = ROW_RADIUS;
/// Between two icon buttons of the list's.
pub const ACTION_GAP: f32 = 2.0;
/// An icon button of the list's: GPUI Kit's extra-small one, 20 px square
/// (`size_5`, gpui-component 0.7.1).
pub const ACTION_BUTTON: f32 = 20.0;
/// Dialogs, sheets, notifications: the library's `radius_lg`.
pub const PANEL_RADIUS: f32 = 12.0;
/// A terminal stands this far inside the island: room to breathe, and
/// GPUI clips only to rectangles, so cells must not reach a rounded corner.
pub const CONTENT_INSET: f32 = 8.0;
/// The grab area of the line between two groups in the island; the line
/// itself is a pixel.
pub const SPLIT_GRAB: f32 = 5.0;

// ── Type ────────────────────────────────────────────────────────────────

/// The interface's sizes: the system's face, never the terminal's, for
/// labels (D289). The terminal keeps its own font and size.
pub const TEXT_BODY: f32 = 13.0;
pub const TEXT_LABEL: f32 = 12.0;
pub const TEXT_SMALL: f32 = 11.0;

/// How much of a name a tab, a row or a folder's head keeps whatever
/// stands beside it — a badge of changed lines, a host, a count: about ten
/// characters (the Changes panel's badge squeezed "golove-frontend" down
/// to "g…"; a narrow list cut projects to "n…", D333).
const NAME_FLOOR_CHARS: usize = 10;
/// A character of the body text, on the narrow side: the floor must not
/// widen a short name past its own width.
const NAME_FLOOR_CHAR_PX: f32 = 6.5;

/// The least width of `name` on a tab or a row: its first eight characters,
/// or all of it when it is shorter.
pub fn name_floor(name: &str) -> gpui_kit::Rems {
    rems_from_px(NAME_FLOOR_CHAR_PX * name.chars().count().min(NAME_FLOOR_CHARS) as f32)
}

/// The same floor for a name with `beside` after it on its line — a row's
/// "5m" — and the gap between: the floor is the name's, what is beside it
/// comes on top (D425).
pub fn name_floor_beside(name: &str, beside: Option<&str>) -> gpui_kit::Rems {
    let beside = beside.map_or(0.0, |text| NAME_GAP + NAME_FLOOR_CHAR_PX * text.chars().count() as f32);
    rems_from_px(NAME_FLOOR_CHAR_PX * name.chars().count().min(NAME_FLOOR_CHARS) as f32 + beside)
}

/// Between a row's name and what stands beside it on its line.
pub const NAME_GAP: f32 = 8.0;

/// How far the fill under an item's hover buttons fades in before them.
pub const FADE: f32 = 16.0;
/// After the last of an item's hover buttons, inside its end.
const ACTION_PAD: f32 = 4.0;

/// How much of an item's end [`hover_actions`] covers with `buttons`
/// [`ACTION_BUTTON`]s on it: the fade, the buttons and the gaps between
/// them, the pad after. What stands there at rest and takes a click of its
/// own — a row's ports — keeps clear of it (D433).
pub fn hover_actions_width(buttons: usize) -> f32 {
    FADE + buttons as f32 * ACTION_BUTTON + buttons.saturating_sub(1) as f32 * ACTION_GAP + ACTION_PAD
}

/// `top` painted over `under`, as one opaque colour: what an item of the
/// list filled with `top` comes out as over its ground.
pub fn over(top: Hsla, under: Hsla) -> Hsla {
    let (top, under) = (Rgba::from(top), Rgba::from(under));
    let mix = |a: f32, b: f32| a * top.a + b * (1.0 - top.a);
    Hsla::from(Rgba { r: mix(top.r, under.r), g: mix(top.g, under.g), b: mix(top.b, under.b), a: 1.0 })
}

/// The buttons an item of the list shows under the pointer, laid over its
/// end on `fill` — the item as it looks hovered, `over` its ground — that
/// fades in from nothing (D425). They cover what is there instead of
/// taking room from it, so nothing beside them moves or is cut anew when
/// they come, and nothing is kept empty for them while they are away
/// (D350 kept a room, and names lost it at rest). Opaque on purpose: a
/// translucent fill would let the text under it show through; in the
/// see-through window only `settings.json` still offers, that makes the
/// end a shade off the desktop behind.
pub fn hover_actions(fill: Hsla, buttons: Vec<AnyElement>) -> gpui_kit::Div {
    let fade = gpui_kit::linear_gradient(
        90.,
        gpui_kit::linear_color_stop(fill.opacity(0.), 0.),
        gpui_kit::linear_color_stop(fill, 1.),
    );
    div().absolute().top_0().bottom_0().right_0().flex().child(div().w(rems_from_px(FADE)).h_full().bg(fade)).child(
        div()
            .h_full()
            .flex()
            .items_center()
            .gap(rems_from_px(ACTION_GAP))
            .pr(rems_from_px(ACTION_PAD))
            .bg(fill)
            // The item's own corners: the fill is a rectangle and would
            // square them.
            .rounded_r(rems_from_px(LIST_RADIUS))
            .children(buttons),
    )
}

// ── Fills ───────────────────────────────────────────────────────────────

/// The window's material over the blurred desktop: its tint at this share
/// of `window.opacity` (flof). A share rather than a fixed alpha, so every
/// opacity the setting allows stays reachable for the island over it with
/// its shadow; 0.78 keeps the sidebar dark enough to read over a light
/// window behind (0.55 alone left it grey).
pub const MATERIAL_SHARE: f32 = 0.78;
/// A hovered row or tab: the raised colour at this alpha.
pub const HOVER_ALPHA: f32 = 0.5;
/// What an item of the list says when it is not this window's — a session
/// open elsewhere or nowhere, a worktree nobody works in, a conversation
/// nothing runs (D433): at this opacity. Its content, never the item: the
/// item's fill under the pointer stays every item's (D350, D425).
pub const DIMMED: f32 = 0.6;

/// `content` at [`DIMMED`], named `selector` for the tests: the one way an
/// item of the list dims what it says, so a test that finds the name has
/// found the dimming (D433).
pub fn dimmed(content: gpui_kit::Div, selector: String) -> gpui_kit::Div {
    content.opacity(DIMMED).debug_selector(move || selector)
}

/// A session of a host that is away: dimmer still.
pub const AWAY: f32 = 0.45;
/// Where the keyboard is: a ring of the focus colour at this alpha.
pub const FOCUS_ALPHA: f32 = 0.6;
/// The island's edge on a dark theme: white at this alpha; on a light one,
/// black at `EDGE_ALPHA_LIGHT`.
pub const EDGE_ALPHA: f32 = 0.06;
pub const EDGE_ALPHA_LIGHT: f32 = 0.08;
/// The island's one shadow: it is the only thing that floats.
pub const SHADOW_ALPHA: f32 = 0.28;
pub const SHADOW_BLUR: f32 = 24.0;
pub const SHADOW_OFFSET: f32 = 8.0;
/// Round trips above these are said in the needs-you and the error colour.
pub const RTT_SLOW: Duration = Duration::from_millis(150);
pub const RTT_BAD: Duration = Duration::from_millis(400);
/// One turn of the working ring: slow, the one motion in the window.
pub const WORKING_TURN: Duration = Duration::from_millis(1600);

/// The window's colours, named for what they do (D289). One set, read from
/// the theme, so a theme file decides them; Tokyo Night's give the values
/// the design was drawn in, noted beside each.
#[derive(Debug, Clone, Copy)]
pub struct Chrome {
    /// The material's tint (title bar, #16161e).
    pub material: Hsla,
    /// The island (background, #1a1b26).
    pub island: Hsla,
    /// Raised: hover, selection, the search pill (secondary, #24283b).
    pub raised: Hsla,
    /// Text (#c0caf5), secondary text (#a9b1d6), muted (#565f89).
    pub text: Hsla,
    pub secondary: Hsla,
    pub muted: Hsla,
    /// Focus and selection (primary, #7aa2f7).
    pub focus: Hsla,
    /// Agent states: working (cyan, #7dcfff), needs you (warning,
    /// #e0af68), done (success, #9ece6a), error (danger, #f7768e).
    pub working: Hsla,
    pub needs_you: Hsla,
    pub done: Hsla,
    pub error: Hsla,
    /// The island's edge and the lines inside it.
    pub edge: Hsla,
}

impl Chrome {
    pub fn of(theme: &Theme) -> Self {
        let edge = if theme.is_dark() {
            gpui_kit::white().opacity(EDGE_ALPHA)
        } else {
            gpui_kit::black().opacity(EDGE_ALPHA_LIGHT)
        };
        Self {
            material: theme.title_bar,
            island: theme.background,
            raised: theme.secondary,
            text: theme.foreground,
            secondary: theme.secondary_foreground,
            muted: theme.muted_foreground,
            focus: theme.primary,
            working: theme.cyan,
            needs_you: theme.warning,
            done: theme.success,
            error: theme.danger,
            edge,
        }
    }

    pub fn hover(&self) -> Hsla {
        self.raised.opacity(HOVER_ALPHA)
    }

    pub fn focus_ring(&self) -> Hsla {
        self.focus.opacity(FOCUS_ALPHA)
    }

    /// The colour a round trip is said in.
    pub fn rtt(&self, rtt: Duration) -> Hsla {
        if rtt > RTT_BAD {
            self.error
        } else if rtt > RTT_SLOW {
            self.needs_you
        } else {
            self.muted
        }
    }
}

/// The island's one shadow.
pub fn island_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: gpui_kit::black().opacity(SHADOW_ALPHA),
        offset: point(px(0.), px(SHADOW_OFFSET)),
        blur_radius: px(SHADOW_BLUR),
        spread_radius: px(0.),
        inset: false,
    }]
}

// ── macOS window buttons ────────────────────────────────────────────────

/// From the window's left edge to the first button, in window pixels: the
/// buttons do not follow the zoom.
pub const TRAFFIC_LIGHTS_X: f32 = 18.0;
/// The room the three buttons take, from the window's left edge.
pub const TRAFFIC_LIGHTS_SPACE: f32 = 86.0;
/// Half the height AppKit gives a button's frame: what centres it.
const TRAFFIC_LIGHT_HALF: f32 = 8.0;

/// Where the window's buttons go at `zoom`: centred on the island's tab
/// bar, which the sidebar's top row lines up with.
pub fn traffic_lights(zoom: f32) -> Point<Pixels> {
    let zoom = crate::gui::scale::clamp(zoom);
    // The island's edge is a pixel whatever the zoom.
    let centre = ISLAND_INSET * zoom + 1.0 + TAB_BAR_HEIGHT * zoom / 2.0;
    point(px(TRAFFIC_LIGHTS_X), px(centre - TRAFFIC_LIGHT_HALF))
}

/// How see-through the window is, from `window` in `settings.json` (D287).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surfaces {
    /// Of the island, and so of a terminal's default background: what the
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

    /// The material's alpha: never above the island's, and whole in an
    /// opaque window.
    fn material_alpha(self) -> f32 {
        if self.opacity >= 1.0 { 1.0 } else { MATERIAL_SHARE * self.opacity }
    }

    /// The window's material: the theme's title bar colour, which every
    /// theme sets a shade apart from its background.
    pub fn frame(self, chrome: &Chrome) -> Hsla {
        chrome.material.opacity(self.material_alpha())
    }

    /// The paint that makes a surface over [`Self::frame`] — and over the
    /// island's shadow, when `shadowed` — look like `color` at the window's
    /// opacity. GPUI cannot cut a hole in what is already painted, so the
    /// surface is a further layer: its alpha is what is left to reach the
    /// opacity, and its colour makes up for the material showing through.
    /// Over a material lighter than the surface the sum can leave 0..1 and is
    /// clamped: a light theme's island then comes out a shade off. Below
    /// about 0.68 material and shadow alone are more opaque than asked, and
    /// the island is what they make.
    pub fn card(self, color: Hsla, chrome: &Chrome, shadowed: bool) -> Hsla {
        let material = self.material_alpha();
        let shadow = if shadowed { SHADOW_ALPHA } else { 0.0 };
        // What of the desktop is left under material and shadow; the layer
        // leaves `1 - opacity` of it.
        let through = (1.0 - material) * (1.0 - shadow);
        let layer = if through <= 0.0 { 1.0 } else { (1.0 - (1.0 - self.opacity) / through).clamp(0.0, 1.0) };
        if layer <= 0.0 {
            return gpui_kit::transparent_black();
        }
        let (want, under) = (Rgba::from(color), Rgba::from(chrome.material));
        // Under the layer: the material's colour, darkened by the shadow.
        let beneath = (1.0 - layer) * (1.0 - shadow) * material;
        let channel = |want: f32, under: f32| ((self.opacity * want - beneath * under) / layer).clamp(0.0, 1.0);
        Hsla::from(Rgba {
            r: channel(want.r, under.r),
            g: channel(want.g, under.g),
            b: channel(want.b, under.b),
            a: layer,
        })
    }

    /// The island's fill.
    pub fn island(self, chrome: &Chrome) -> Hsla {
        self.card(chrome.island, chrome, true)
    }
}

/// What an agent's row and tab say of it (S8), strongest first: the one
/// place the window spends colour (D289).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLook {
    /// The process could not start.
    Failed,
    /// Waiting for the person.
    NeedsYou,
    Working,
    /// A turn finished that nobody has looked at yet.
    Done,
    /// A turn finished and seen, or an agent with nothing to say.
    Quiet,
    /// A plain shell.
    Shell,
}

impl AgentLook {
    pub fn of(info: &SessionInfo) -> Self {
        if !info.lifecycle.is_running() {
            return AgentLook::Failed;
        }
        match info.agent.as_ref().map(|agent| (agent.state, agent.seen)) {
            None => AgentLook::Shell,
            Some((AgentState::Waiting, _)) => AgentLook::NeedsYou,
            Some((AgentState::Working, _)) => AgentLook::Working,
            Some((AgentState::Done, false)) => AgentLook::Done,
            Some((AgentState::Done, true) | (AgentState::Present | AgentState::Unknown, _)) => AgentLook::Quiet,
        }
    }

    /// The glyph, `size` pixels at 100%. Colour is never the only signal:
    /// each state has its own shape — a turning ring, a filled dot, a check,
    /// a cross, a terminal.
    pub fn glyph(self, chrome: &Chrome, size: f32, id: impl Into<SharedString>) -> AnyElement {
        let icon =
            |name: IconName, color: Hsla| Icon::new(name).size(rems_from_px(size)).text_color(color).into_any_element();
        let slot = div().flex_none().size(rems_from_px(size)).flex().items_center().justify_center();
        match self {
            AgentLook::Working => slot
                .child(
                    Icon::new(IconName::LoaderCircle)
                        .size(rems_from_px(size))
                        .text_color(chrome.working)
                        .with_animation(
                            gpui_kit::ElementId::Name(id.into()),
                            Animation::new(WORKING_TURN).repeat(),
                            |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
                        ),
                )
                .into_any_element(),
            AgentLook::NeedsYou => {
                slot.child(div().size(rems_from_px(size * 0.6)).rounded_full().bg(chrome.needs_you)).into_any_element()
            }
            AgentLook::Done => slot.child(icon(IconName::Check, chrome.done)).into_any_element(),
            AgentLook::Quiet => slot.child(icon(IconName::Check, chrome.muted)).into_any_element(),
            AgentLook::Failed => slot.child(icon(IconName::CircleX, chrome.error)).into_any_element(),
            AgentLook::Shell => slot.child(icon(IconName::SquareTerminal, chrome.muted)).into_any_element(),
        }
    }
}

/// What the agents of a folder are doing, counted (D390): the three states
/// that want the person's eye, the order [`AgentLook`] ranks them in.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub needs_you: usize,
    pub working: usize,
    pub done: usize,
}

impl Activity {
    pub fn of(looks: impl IntoIterator<Item = AgentLook>) -> Self {
        looks.into_iter().fold(Self::default(), |mut activity, look| {
            match look {
                AgentLook::NeedsYou => activity.needs_you += 1,
                AgentLook::Working => activity.working += 1,
                AgentLook::Done => activity.done += 1,
                AgentLook::Failed | AgentLook::Quiet | AgentLook::Shell => {}
            }
            activity
        })
    }

    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    /// Each state there is, strongest first, with how many.
    pub fn parts(self) -> impl Iterator<Item = (AgentLook, usize)> {
        [(AgentLook::NeedsYou, self.needs_you), (AgentLook::Working, self.working), (AgentLook::Done, self.done)]
            .into_iter()
            .filter(|(_, count)| *count > 0)
    }
}

/// A head's glyph of a state, smaller than a row's: it sits beside a name
/// of the label size.
pub const ACTIVITY_GLYPH: f32 = 10.0;
/// Between two of a head's glyphs.
pub const ACTIVITY_GAP: f32 = 5.0;

/// A relative time, short: "now", "4m", "2h", "3d".
pub fn ago(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    let (hours, days) = (minutes / 60, minutes / 1440);
    match minutes {
        0 => crate::t!("time-now"),
        1..60 => crate::t!("time-minutes", n = minutes),
        60..1440 => crate::t!("time-hours", n = hours),
        _ => crate::t!("time-days", n = days),
    }
}

/// A folder's last two names, the rest an ellipsis: what tells two
/// checkouts apart in a narrow row.
pub fn folder_tail(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 || (parts.len() == 3 && parts[0] == "~") {
        return path.to_string();
    }
    format!("…/{}", parts[parts.len() - 2..].join("/"))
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

// ── Chat ────────────────────────────────────────────────────────────────
//
// The chat's composer and the CLI's notices in it (D363): a surface raised
// off the island, the theme's edge, the focus ring when the keyboard is in.

/// The composer's corners: rounder than a panel, it is the one box on the
/// chat that takes typing.
pub const COMPOSER_RADIUS: f32 = 16.0;
/// Lines the composer grows to before it scrolls.
pub const COMPOSER_LINES: usize = 8;
/// The send button, a circle of this size.
pub const SEND_SIZE: f32 = 28.0;
/// A radius larger than anything it rounds: a pill, a circle.
pub const ROUND: f32 = 999.0;
/// The pill of a command the person ran.
pub const COMMAND_RADIUS: f32 = 8.0;

/// The composer's fill: the popover surface (Tokyo Night #1f2335), a step
/// off the island it sits on.
pub fn composer_fill(theme: &Theme) -> Hsla {
    theme.popover
}

/// The composer's edge: the theme's, or the focus ring with the keyboard in.
pub fn composer_edge(theme: &Theme, focused: bool) -> Hsla {
    if focused { Chrome::of(theme).focus_ring() } else { theme.border }
}

/// What the CLI said rather than the person or the agent: muted.
pub fn notice_fg(theme: &Theme) -> Hsla {
    theme.muted_foreground
}

/// A picture's tile above the composer's text (D361): big enough to tell
/// one screenshot from another.
pub const PICTURE_SIZE: f32 = 64.0;
/// Its corners, and a sent picture's in its bubble.
pub const PICTURE_RADIUS: f32 = 10.0;
/// A sent picture in the person's bubble, on its longer side.
pub const SENT_PICTURE: f32 = 120.0;

/// Over a picture: under its label and its ✕, and over it while it is on
/// its way — the background, mostly opaque, so white text reads on any
/// picture.
pub fn picture_scrim(theme: &Theme) -> Hsla {
    theme.background.opacity(0.72)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the desktop `desktop` looks like through the material, the
    /// island's shadow when `shadowed`, and a surface painted `card` over
    /// them.
    fn seen(desktop: f32, surfaces: Surfaces, card: Hsla, shadowed: bool, theme: &Theme) -> [f32; 3] {
        let (frame, card) = (Rgba::from(surfaces.frame(&Chrome::of(theme))), Rgba::from(card));
        let shadow = if shadowed { SHADOW_ALPHA } else { 0.0 };
        let over = |top: f32, alpha: f32, under: f32| top * alpha + under * (1.0 - alpha);
        let channel =
            |frame_c: f32, card_c: f32| over(card_c, card.a, over(0.0, shadow, over(frame_c, frame.a, desktop)));
        [channel(frame.r, card.r), channel(frame.g, card.g), channel(frame.b, card.b)]
    }

    /// D287, D289: whatever is behind the window, the island comes out as
    /// its colour at the window's opacity, though it is painted over the
    /// material and its own shadow.
    #[test]
    fn the_island_over_the_material_comes_out_at_the_opacity() {
        let colors = gpui_kit::component::ThemeColor {
            title_bar: gpui_kit::rgb(0x16161e).into(),
            ..gpui_kit::component::ThemeColor::default()
        };
        let theme = Theme::from(&colors);
        let want = Rgba::from(Hsla::from(gpui_kit::rgb(0x1a1b26)));
        for opacity in [0.7, 0.82, 0.92, 1.0] {
            let surfaces = Surfaces { opacity, blur: true };
            for shadowed in [false, true] {
                let card = surfaces.card(want.into(), &Chrome::of(&theme), shadowed);
                for desktop in [0.0, 1.0] {
                    let got = seen(desktop, surfaces, card, shadowed, &theme);
                    let expected = [want.r, want.g, want.b].map(|c| c * opacity + desktop * (1.0 - opacity));
                    for (g, e) in got.iter().zip(expected) {
                        assert!(
                            (g - e).abs() < 2e-3,
                            "opacity {opacity}, shadow {shadowed}, desktop {desktop}: {got:?} != {expected:?}"
                        );
                    }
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

    /// D425: the fill under a hover's buttons is what the hovered item
    /// looks like — Tokyo Night's raised at half over the material is the
    /// (29, 31, 44) measured on screen — and opaque, so no text shows
    /// through it.
    #[test]
    fn the_fill_under_hover_buttons_is_the_hovered_item_s_own() {
        let raised = Hsla::from(gpui_kit::rgb(0x24283b)).opacity(HOVER_ALPHA);
        let material = Hsla::from(gpui_kit::rgb(0x16161e));
        let fill = Rgba::from(over(raised, material));
        let measured = [(fill.r, 29.0), (fill.g, 31.0), (fill.b, 44.0)];
        assert!(measured.iter().all(|(got, want)| (got * 255.0 - want).abs() <= 1.0), "{fill:?}");
        assert_eq!(fill.a, 1.0);
        let floor = |name, beside| name_floor_beside(name, beside).0;
        assert!(floor("agent-run-task", Some("5m")) > name_floor("agent-run-task").0, "the age on top of the floor");
        assert_eq!(floor("agent-run-task", None), name_floor("agent-run-task").0);
    }

    /// D425, D433: what the hover's buttons cover — Stop alone, Bring here
    /// and Stop — and what dims an item of the list.
    #[test]
    fn hover_buttons_cover_their_width_and_dimmed_is_dimmed() {
        let width = |buttons| hover_actions_width(buttons).round() as u32;
        assert_eq!((width(1), width(2)), (40, 62));
        let mut line = dimmed(div(), "line".into());
        assert_eq!(gpui_kit::Styled::style(&mut line).opacity, Some(DIMMED));
    }

    /// D390: a folder counts the agents that want the person's eye — those
    /// waiting first — and nothing else.
    #[test]
    fn a_folder_counts_what_its_agents_are_doing() {
        use AgentLook::*;
        let activity = Activity::of([Working, Shell, Done, Working, Quiet, NeedsYou, Failed]);
        assert_eq!(activity, Activity { needs_you: 1, working: 2, done: 1 });
        assert_eq!(activity.parts().collect::<Vec<_>>(), [(NeedsYou, 1), (Working, 2), (Done, 1)]);
        assert!(Activity::of([Shell, Quiet]).is_empty());
        assert_eq!(Activity::of([Done]).parts().collect::<Vec<_>>(), [(Done, 1)]);
    }

    #[test]
    fn a_folder_keeps_its_last_two_names() {
        assert_eq!(folder_tail("~/src/flof"), "~/src/flof");
        assert_eq!(folder_tail("/srv"), "/srv");
        assert_eq!(folder_tail("~/work/clients/flof"), "…/clients/flof");
        assert_eq!(folder_tail("/home/me/work/flof"), "…/work/flof");
    }
}
