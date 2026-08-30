//! Form — the part a plugin describes entirely as data.
//!
//! There is not a single colour and not a single pixel here, and that is not
//! asceticism but two separate invariants.
//!
//! **There is no colour, there is a role.** The plugin says "dangerous",
//! "dimmed", "selected surface"; the host turns that into a colour, in one
//! place. Changing the theme therefore does not require walking the installed
//! plugins, and a plugin cannot draw an interface that differs from the rest
//! of the application.
//!
//! **There is no pixel, there is a step.** `Length::Steps(3)` is three steps
//! of the base rhythm, not 12 dots: at a different scale or a different screen
//! density the host recomputes it itself. Steps were taken instead of a free
//! number for the same reason roles were taken instead of colours — so that a
//! plugin's panel cannot be laid out "unlike the rest of the application".
//!
//! Everything else in layout is handed over to the plugin in full: direction,
//! gap, padding, growth and shrinking, alignment on both axes, wrapping,
//! scrolling. That is exactly the subset of flexbox the host can hand to
//! `taffy` with a single translation function.

use serde::{Deserialize, Serialize};

/// The layout direction of a container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    /// Left to right.
    Row,
    /// Top to bottom.
    #[default]
    Col,
}

/// A rhythm step. One step is the host's base grid step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    #[default]
    None,
    /// Half a step — the only place where the rhythm is subdivided:
    /// otherwise dense lists are indistinguishable from sparse ones.
    Hair,
    Xs,
    Sm,
    Md,
    Lg,
}

/// A size along an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Length {
    /// Fit the content.
    #[default]
    Auto,
    /// Take everything available.
    Fill,
    /// Steps of the base rhythm, not pixels.
    Steps(u16),
}

/// Alignment on the cross axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Start,
    #[default]
    Stretch,
    Center,
    End,
    /// On the text baseline — needed so that an icon does not "float" next to
    /// text of a different size.
    Baseline,
}

/// Distribution along the main axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    Between,
}

/// The role of a surface. Not a colour — a role; the colour is supplied by the
/// host's theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// The panel background.
    Base,
    /// Raised: a card, an input field, a header.
    Raised,
    /// Sunken: a code block, a search field.
    Sunken,
    /// A selected row. The host owns it — the plugin sets it only where the
    /// selection has nothing to do with the cursor (the current branch, for
    /// instance).
    Selected,
}

/// Where to draw a border.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Border {
    #[default]
    None,
    All,
    Top,
    Bottom,
}

/// Corner rounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Radius {
    #[default]
    None,
    Sm,
    Md,
    Full,
}

/// Padding per side. Separate fields instead of a single number, because in
/// real panels the horizontal and the vertical padding almost never coincide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Edges {
    #[serde(default, skip_serializing_if = "is_none")]
    pub top: Space,
    #[serde(default, skip_serializing_if = "is_none")]
    pub bottom: Space,
    #[serde(default, skip_serializing_if = "is_none")]
    pub left: Space,
    #[serde(default, skip_serializing_if = "is_none")]
    pub right: Space,
}

fn is_none(s: &Space) -> bool {
    matches!(s, Space::None)
}

impl Edges {
    pub fn all(s: Space) -> Self {
        Self { top: s, bottom: s, left: s, right: s }
    }

    pub fn xy(x: Space, y: Space) -> Self {
        Self { top: y, bottom: y, left: x, right: x }
    }
}

/// The style of a container. Twenty fields, not a single colour, not a single
/// pixel.
///
/// This is that "narrow type of our own" for whose sake the fork was taken:
/// the host translates it into its own style type with a single function
/// instead of mirroring the renderer's style layer across the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
///
/// Every field is skipped at its default — and not for the sake of pretty
/// output. A panel of a hundred-odd rows is hundreds of containers, and twenty
/// fields on each gave a 125 KiB snapshot against a 128 KiB cap on the very
/// first real trial. Defaults that are not written shrank it fourfold.
pub struct Style {
    #[serde(default, skip_serializing_if = "Dir::is_default")]
    pub dir: Dir,
    #[serde(default, skip_serializing_if = "Space::is_default")]
    pub gap: Space,
    #[serde(default, skip_serializing_if = "Edges::is_default")]
    pub pad: Edges,
    /// Stretch, taking up the free space.
    #[serde(default, skip_serializing_if = "is_false")]
    pub grow: bool,
    /// Shrink when there is not enough room. On by default, otherwise a long
    /// file name pushes the buttons past the edge of the panel.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub shrink: bool,
    #[serde(default, skip_serializing_if = "Align::is_default")]
    pub align: Align,
    #[serde(default, skip_serializing_if = "Justify::is_default")]
    pub justify: Justify,
    #[serde(default, skip_serializing_if = "is_false")]
    pub wrap: bool,
    #[serde(default, skip_serializing_if = "Length::is_default")]
    pub width: Length,
    #[serde(default, skip_serializing_if = "Length::is_default")]
    pub height: Length,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<Surface>,
    #[serde(default, skip_serializing_if = "Border::is_default")]
    pub border: Border,
    #[serde(default, skip_serializing_if = "Radius::is_default")]
    pub radius: Radius,
    /// Scrolling inside the container. The scrolling itself is driven by the
    /// host: the scrollbar position does not belong to the plugin and does not
    /// arrive in the snapshot.
    #[serde(default, skip_serializing_if = "is_false")]
    pub scroll: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_true(b: &bool) -> bool {
    *b
}

impl Dir {
    fn is_default(&self) -> bool {
        matches!(self, Dir::Col)
    }
}

impl Space {
    fn is_default(&self) -> bool {
        matches!(self, Space::None)
    }
}

impl Align {
    fn is_default(&self) -> bool {
        matches!(self, Align::Stretch)
    }
}

impl Justify {
    fn is_default(&self) -> bool {
        matches!(self, Justify::Start)
    }
}

impl Length {
    fn is_default(&self) -> bool {
        matches!(self, Length::Auto)
    }
}

impl Border {
    fn is_default(&self) -> bool {
        matches!(self, Border::None)
    }
}

impl Radius {
    fn is_default(&self) -> bool {
        matches!(self, Radius::None)
    }
}

impl Edges {
    fn is_default(&self) -> bool {
        *self == Edges::default()
    }
}

fn yes() -> bool {
    true
}

/// The default is written by hand rather than derived: `shrink` defaults to
/// `true`, and a derived `Default` would quietly drift apart from what parsing
/// an empty object gives. Such drift is invisible in form tests and only shows
/// up on a live panel, where rows suddenly stop shrinking.
impl Default for Style {
    fn default() -> Self {
        Self {
            dir: Dir::Col,
            gap: Space::None,
            pad: Edges::default(),
            grow: false,
            shrink: true,
            align: Align::Stretch,
            justify: Justify::Start,
            wrap: false,
            width: Length::Auto,
            height: Length::Auto,
            surface: None,
            border: Border::None,
            radius: Radius::None,
            scroll: false,
        }
    }
}

impl Style {
    /// A fully default style is not needed in the snapshot: on a panel of
    /// hundreds of rows that is hundreds of repetitions of one and the same
    /// thing.
    pub fn is_default(&self) -> bool {
        *self == Style::default()
    }

    pub fn row() -> Self {
        Self { dir: Dir::Row, align: Align::Center, ..Default::default() }
    }

    pub fn col() -> Self {
        Self { dir: Dir::Col, ..Default::default() }
    }

    pub fn gap(mut self, s: Space) -> Self {
        self.gap = s;
        self
    }

    pub fn pad(mut self, e: Edges) -> Self {
        self.pad = e;
        self
    }

    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    pub fn width(mut self, l: Length) -> Self {
        self.width = l;
        self
    }

    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }

    pub fn justify(mut self, j: Justify) -> Self {
        self.justify = j;
        self
    }

    pub fn surface(mut self, s: Surface) -> Self {
        self.surface = Some(s);
        self
    }

    pub fn border(mut self, b: Border) -> Self {
        self.border = b;
        self
    }

    pub fn radius(mut self, r: Radius) -> Self {
        self.radius = r;
        self
    }

    pub fn scroll(mut self) -> Self {
        self.scroll = true;
        self
    }
}
