//! Geometry that does not need pixels: the unit square a window's tree is laid
//! out in, the drop zones of a group, and neighbours for keyboard focus.

use serde::{Deserialize, Serialize};

use crate::GroupId;

/// The direction children of a split are laid out in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// Side by side, left to right.
    Horizontal,
    /// One above the other, top to bottom.
    Vertical,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    pub const ALL: [Side; 4] = [Side::Left, Side::Right, Side::Up, Side::Down];

    pub fn axis(self) -> Axis {
        match self {
            Side::Left | Side::Right => Axis::Horizontal,
            Side::Up | Side::Down => Axis::Vertical,
        }
    }

    /// Right and down come after the group they are beside.
    pub fn is_after(self) -> bool {
        matches!(self, Side::Right | Side::Down)
    }
}

/// The edge of a window the session list is shown at. The list is a column
/// the height of the window, so only the two vertical edges are places for it;
/// `Side` would let the caller ask for a list along the top.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListEdge {
    #[default]
    Left,
    Right,
}

impl ListEdge {
    pub fn side(self) -> Side {
        match self {
            ListEdge::Left => Side::Left,
            ListEdge::Right => Side::Right,
        }
    }
}

/// A window's place on the screen, in logical pixels.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Bounds {
    /// Finite and of some size: a place a window can be put back at.
    pub fn is_usable(&self) -> bool {
        [self.x, self.y, self.width, self.height].iter().all(|v| v.is_finite()) && self.width > 0.0 && self.height > 0.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// A rectangle in the unit square of a window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const UNIT: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    pub(crate) fn part(self, axis: Axis, offset: f32, ratio: f32) -> Rect {
        match axis {
            Axis::Horizontal => Rect { x: self.x + self.w * offset, w: self.w * ratio, ..self },
            Axis::Vertical => Rect { y: self.y + self.h * offset, h: self.h * ratio, ..self },
        }
    }

    pub fn center(self) -> Point {
        Point { x: self.x + self.w / 2.0, y: self.y + self.h / 2.0 }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
}

/// A point in the unit square of a window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub fn distance(self, other: Point) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// Where a tab dropped on a group lands (W5).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    /// Into the group's strip.
    Center,
    /// A split on this side.
    Edge(Side),
}

/// The zone of a point inside a group of `width × height`: the outer quarter
/// on any side is that side's edge, the rest is the middle. In a corner, where
/// two quarters overlap, the nearer edge wins, measured as a share of the
/// group's size so that a wide group does not favour its short sides.
pub fn drop_zone(width: f32, height: f32, x: f32, y: f32) -> Zone {
    if !(width > 0.0 && height > 0.0) {
        return Zone::Center;
    }
    let (fx, fy) = (x / width, y / height);
    let candidates = [(Side::Left, fx), (Side::Right, 1.0 - fx), (Side::Up, fy), (Side::Down, 1.0 - fy)];
    candidates
        .into_iter()
        .filter(|(_, d)| *d < 0.25)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(Zone::Center, |(side, _)| Zone::Edge(side))
}

/// Rects share a border when their edges are this close in the unit square.
const TOUCH: f32 = 1e-4;

/// The group beside `from` on `side` (W11). Candidates lie entirely on that
/// side; among them the ones that share a stretch of border with `from` come
/// first, then the nearest, then the one whose centre is closest across the
/// axis. Paneflow scores by centres alone, which lets a tall pane step to a
/// diagonal neighbour; requiring a shared border keeps "right" meaning the
/// pane you see to the right.
pub(crate) fn neighbour(rects: &[(GroupId, Rect)], from: GroupId, side: Side) -> Option<GroupId> {
    let (_, cur) = *rects.iter().find(|(g, _)| *g == from)?;
    let c = cur.center();
    rects
        .iter()
        .filter(|(g, _)| *g != from)
        .filter_map(|&(g, r)| {
            let (gap, overlap, cross) = match side {
                Side::Right => {
                    (r.x - cur.right(), span(cur.y, cur.bottom(), r.y, r.bottom()), (r.center().y - c.y).abs())
                }
                Side::Left => {
                    (cur.x - r.right(), span(cur.y, cur.bottom(), r.y, r.bottom()), (r.center().y - c.y).abs())
                }
                Side::Down => {
                    (r.y - cur.bottom(), span(cur.x, cur.right(), r.x, r.right()), (r.center().x - c.x).abs())
                }
                Side::Up => (cur.y - r.bottom(), span(cur.x, cur.right(), r.x, r.right()), (r.center().x - c.x).abs()),
            };
            (gap > -TOUCH).then_some((g, overlap > TOUCH, gap.max(0.0), cross))
        })
        .min_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)).then(a.3.total_cmp(&b.3)).then(a.0.cmp(&b.0)))
        .map(|(g, ..)| g)
}

fn span(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}
