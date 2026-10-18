//! Pseudographics the window draws itself instead of asking a font (T1,
//! D355): box drawing U+2500–257F, block elements U+2580–259F, the corner
//! triangles ◢◣◤◥, the Powerline arrows U+E0B0–E0B3 and braille
//! U+2800–28FF.
//!
//! A font draws these inside its own glyph box, which is neither our cell
//! width (a fallback face's advance is not the forced one) nor our line
//! height (1.3 × the size), so a logo of blocks falls apart into stripes.
//! Here a character is pieces of the cell rectangle itself, and neighbours
//! join.
//!
//! Everything is in device pixels, the origin at the cell's top-left, and
//! the cell is whole device pixels. The geometry is Ghostty's
//! (`vendor/ghostty/src/font/sprite/draw/`): line thickness, how a half is
//! rounded, dash spacing, the braille dot plan are whole-pixel rules there,
//! and they carry over unchanged because we work in whole pixels too. There
//! is no GPUI in here: the painter paints a character that is one rectangle
//! as a quad, and anything else as one sprite rasterised from [`svg`].

/// A point inside the cell, in device pixels.
pub type At = (f32, f32);

/// One part of a drawn character.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Piece {
    /// `x0..x1` × `y0..y1` in whole device pixels, never empty and never
    /// outside the cell: the text colour at `alpha`.
    Rect { x0: i32, y0: i32, x1: i32, y1: i32, alpha: f32 },
    /// A filled triangle; may touch the cell's edges, never crosses them.
    Triangle([At; 3]),
    /// An open line, stroked with butt ends. Its ends may lie past the
    /// cell's edge (a diagonal keeps its slope to the corner); what is drawn
    /// stops at the edge.
    Stroke(Stroke),
}

/// One segment of a [`Stroke`] from wherever the previous one ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    Line(At),
    /// Two control points and the end.
    Cubic(At, At, At),
}

/// A path of at most three segments: no character here needs more, and a
/// fixed array keeps a screen of rounded corners off the heap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    pub from: At,
    pub width: f32,
    segments: [Segment; 3],
    len: u8,
}

impl Stroke {
    fn new(from: At, width: i32) -> Self {
        Self { from, width: width as f32, segments: [Segment::Line(from); 3], len: 0 }
    }

    fn then(mut self, segment: Segment) -> Self {
        self.segments[self.len as usize] = segment;
        self.len += 1;
        self
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments[..self.len as usize]
    }
}

/// Whether `c` is drawn here rather than by the font.
pub fn drawn(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F | 0x25E2..=0x25E5 | 0x2800..=0x28FF | 0xE0B0..=0xE0B3)
}

/// The pieces of `c` in a cell of `w` × `h` device pixels, with light lines
/// `light` pixels thick (heavy ones twice that). Appends to `out`; a
/// character outside [`drawn`] or a cell under a pixel adds nothing.
pub fn draw(c: char, w: i32, h: i32, light: i32, out: &mut Vec<Piece>) {
    if w < 1 || h < 1 {
        return;
    }
    let light = light.max(1);
    let start = out.len();
    let mut canvas = Canvas { w, h, out, start };
    let cp = c as u32;
    match cp {
        0x2500..=0x257F => box_drawing(&mut canvas, cp, light),
        0x2580..=0x259F => block(&mut canvas, cp),
        0x25E2..=0x25E5 => corner_triangle(&mut canvas, cp),
        0x2800..=0x28FF => braille(&mut canvas, cp),
        0xE0B0..=0xE0B3 => powerline(&mut canvas, cp, light),
        _ => {}
    }
    coalesce(out, start);
}

/// Rectangles of one character that together make one rectangle become it:
/// `─` is two arms meeting at the centre, and as one rectangle it is a quad
/// that the painter runs on into its neighbour's — a row of them is one
/// quad, not two a cell.
fn coalesce(out: &mut Vec<Piece>, start: usize) {
    let mut i = start;
    while i < out.len() {
        let joined = match out[i] {
            Piece::Rect { x0, y0, x1, y1, alpha } => (start..out.len()).filter(|&j| j != i).find_map(|j| {
                let Piece::Rect { x0: a0, y0: b0, x1: a1, y1: b1, alpha: other } = out[j] else { return None };
                let rect = if other.to_bits() != alpha.to_bits() {
                    None
                } else if (y0, y1) == (b0, b1) && (x1 == a0 || a1 == x0) {
                    Some((x0.min(a0), y0, x1.max(a1), y1))
                } else if (x0, x1) == (a0, a1) && (y1 == b0 || b1 == y0) {
                    Some((x0, y0.min(b0), x1, y1.max(b1)))
                } else {
                    None
                };
                rect.map(|(x0, y0, x1, y1)| (j, Piece::Rect { x0, y0, x1, y1, alpha }))
            }),
            _ => None,
        };
        match joined {
            Some((j, rect)) => {
                out[i] = rect;
                out.remove(j);
                // A merge can make a rectangle another one now fits.
                i = start;
            }
            None => i += 1,
        }
    }
}

/// The pieces as an SVG document of the cell's size, one shape over
/// another painting coverage once. The painter has GPUI rasterise it into
/// its sprite atlas once per character and size, and then a cell costs what
/// a glyph of text costs; as quads and paths it cost a primitive a piece
/// (eight a braille cell) and a tessellation a path, every frame.
pub fn svg(pieces: &[Piece], w: i32, h: i32) -> String {
    use std::fmt::Write;
    let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#);
    let mut filled = String::new();
    for piece in pieces {
        match piece {
            Piece::Rect { x0, y0, x1, y1, alpha } if *alpha >= 1.0 => {
                let _ = write!(filled, "M{x0} {y0}H{x1}V{y1}H{x0}Z");
            }
            Piece::Rect { x0, y0, x1, y1, alpha } => {
                let _ = write!(svg, r#"<path fill-opacity="{alpha}" d="M{x0} {y0}H{x1}V{y1}H{x0}Z"/>"#);
            }
            Piece::Triangle([(ax, ay), (bx, by), (cx, cy)]) => {
                let _ = write!(filled, "M{ax} {ay}L{bx} {by}L{cx} {cy}Z");
            }
            Piece::Stroke(stroke) => {
                let (x, y) = stroke.from;
                let _ = write!(svg, r#"<path fill="none" stroke="black" stroke-width="{}" d="M{x} {y}"#, stroke.width);
                for segment in stroke.segments() {
                    let _ = match *segment {
                        Segment::Line((x, y)) => write!(svg, "L{x} {y}"),
                        Segment::Cubic((ax, ay), (bx, by), (x, y)) => write!(svg, "C{ax} {ay} {bx} {by} {x} {y}"),
                    };
                }
                svg.push_str(r#""/>"#);
            }
        }
    }
    if !filled.is_empty() {
        let _ = write!(svg, r#"<path d="{filled}"/>"#);
    }
    svg.push_str("</svg>");
    svg
}

/// Shades are the text colour at a flat alpha, as Ghostty draws them, not a
/// dither: a dither pattern at 2× is a moiré, not a grey.
const LIGHT_SHADE: f32 = 0x40 as f32 / 255.0;
const MEDIUM_SHADE: f32 = 0x80 as f32 / 255.0;
const DARK_SHADE: f32 = 0xC0 as f32 / 255.0;

struct Canvas<'a> {
    w: i32,
    h: i32,
    out: &'a mut Vec<Piece>,
    /// Where this character's pieces begin in `out`.
    start: usize,
}

impl Canvas<'_> {
    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.shade(x0, y0, x1, y1, 1.0);
    }

    /// Clamped to the cell where Ghostty asserts: a cell a few pixels wide
    /// (a tiny font at 1×) must draw less, not panic.
    fn shade(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, alpha: f32) {
        let (x0, x1) = (x0.clamp(0, self.w), x1.clamp(0, self.w));
        let (y0, y1) = (y0.clamp(0, self.h), y1.clamp(0, self.h));
        let end = self.out.len();
        self.uncovered((x0, y0, x1, y1), self.start, end, alpha);
    }

    /// A rectangle known to miss every other one of the character — a
    /// braille dot: a screen of braille (a `btop` graph) is eight of these a
    /// cell, and the overlap test would be most of its cost.
    fn apart(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let (x0, x1) = (x0.clamp(0, self.w), x1.clamp(0, self.w));
        let (y0, y1) = (y0.clamp(0, self.h), y1.clamp(0, self.h));
        if x0 < x1 && y0 < y1 {
            self.out.push(Piece::Rect { x0, y0, x1, y1, alpha: 1.0 });
        }
    }

    /// Pushes what of the rectangle the character's earlier rectangles
    /// (`from..end` of `out`) leave uncovered. Ghostty fills one coverage
    /// mask; quads painted one over another are blended twice, and faint
    /// text (60 %) would show a brighter knot wherever two arms of a
    /// junction, or the two halves of an odd cell, overlap.
    fn uncovered(&mut self, (x0, y0, x1, y1): (i32, i32, i32, i32), from: usize, end: usize, alpha: f32) {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for i in from..end {
            if let Piece::Rect { x0: a0, y0: b0, x1: a1, y1: b1, .. } = self.out[i]
                && a0 < x1
                && x0 < a1
                && b0 < y1
                && y0 < b1
            {
                // The bands above and below the one already there, then
                // what is left and right of it between them.
                let (top, bottom) = (y0.max(b0), y1.min(b1));
                self.uncovered((x0, y0, x1, b0), i + 1, end, alpha);
                self.uncovered((x0, b1, x1, y1), i + 1, end, alpha);
                self.uncovered((x0, top, a0, bottom), i + 1, end, alpha);
                self.uncovered((a1, top, x1, bottom), i + 1, end, alpha);
                return;
            }
        }
        self.out.push(Piece::Rect { x0, y0, x1, y1, alpha });
    }

    fn triangle(&mut self, points: [At; 3]) {
        self.out.push(Piece::Triangle(points));
    }

    fn stroke(&mut self, stroke: Stroke) {
        self.out.push(Piece::Stroke(stroke));
    }
}

/// `a - b`, never below zero: Ghostty's `-|` on unsigned sizes.
fn sub(a: i32, b: i32) -> i32 {
    (a - b).max(0)
}

/// Where a fraction of `size` lands as the far edge of a piece.
fn frac_max(fraction: f64, size: i32) -> i32 {
    (fraction * size as f64).round() as i32
}

/// Where it lands as the near edge: counted from the other end, so that on
/// an odd size the two halves overlap by a pixel instead of leaving one
/// unlit (7 px: `0..4` and `3..7`). `f64::round` rounds half away from zero,
/// as Zig's `@round` does.
fn frac_min(fraction: f64, size: i32) -> i32 {
    size - ((1.0 - fraction) * size as f64).round() as i32
}

// Block elements, U+2580–259F (block.zig).

fn block(c: &mut Canvas, cp: u32) {
    let (w, h) = (c.w, c.h);
    let upper = |c: &mut Canvas, f: f64| c.rect(0, 0, w, frac_max(f, h));
    let lower = |c: &mut Canvas, f: f64| c.rect(0, h - frac_max(f, h), w, h);
    let left = |c: &mut Canvas, f: f64| c.rect(0, 0, frac_max(f, w), h);
    let right = |c: &mut Canvas, f: f64| c.rect(w - frac_max(f, w), 0, w, h);
    match cp {
        0x2580 => upper(c, 0.5),
        0x2581..=0x2587 => lower(c, (cp - 0x2580) as f64 / 8.0),
        0x2588 => c.rect(0, 0, w, h),
        0x2589..=0x258F => left(c, (0x2590 - cp) as f64 / 8.0),
        0x2590 => right(c, 0.5),
        0x2591 => c.shade(0, 0, w, h, LIGHT_SHADE),
        0x2592 => c.shade(0, 0, w, h, MEDIUM_SHADE),
        0x2593 => c.shade(0, 0, w, h, DARK_SHADE),
        0x2594 => upper(c, 0.125),
        0x2595 => right(c, 0.125),
        // Quadrants: the bits of each are top-left, top-right, bottom-left,
        // bottom-right.
        0x2596 => quadrants(c, [false, false, true, false]),
        0x2597 => quadrants(c, [false, false, false, true]),
        0x2598 => quadrants(c, [true, false, false, false]),
        0x2599 => quadrants(c, [true, false, true, true]),
        0x259A => quadrants(c, [true, false, false, true]),
        0x259B => quadrants(c, [true, true, true, false]),
        0x259C => quadrants(c, [true, true, false, true]),
        0x259D => quadrants(c, [false, true, false, false]),
        0x259E => quadrants(c, [false, true, true, false]),
        0x259F => quadrants(c, [false, true, true, true]),
        _ => {}
    }
}

fn quadrants(c: &mut Canvas, [tl, tr, bl, br]: [bool; 4]) {
    let (w, h) = (c.w, c.h);
    // The near edge of a right or lower half and the far edge of a left or
    // upper one, each rounded its own way (`frac_min`).
    let (left_end, right_start) = (frac_max(0.5, w), frac_min(0.5, w));
    let (top_end, bottom_start) = (frac_max(0.5, h), frac_min(0.5, h));
    if tl {
        c.rect(0, 0, left_end, top_end);
    }
    if tr {
        c.rect(right_start, 0, w, top_end);
    }
    if bl {
        c.rect(0, bottom_start, left_end, h);
    }
    if br {
        c.rect(right_start, bottom_start, w, h);
    }
}

// Box drawing, U+2500–257F (box.zig).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    None,
    Light,
    Heavy,
    Double,
}

use Style::{Double as D, Heavy as H, Light as L, None as N};

/// What leaves the centre towards each edge.
#[derive(Debug, Clone, Copy)]
struct Lines {
    up: Style,
    right: Style,
    down: Style,
    left: Style,
}

const fn lines(up: Style, right: Style, down: Style, left: Style) -> Lines {
    Lines { up, right, down, left }
}

#[derive(Clone, Copy)]
enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

fn box_drawing(c: &mut Canvas, cp: u32, light: i32) {
    let heavy = 2 * light;
    // The gap the three- and four-dash forms would like; the cell may give
    // them less.
    let gap = 4.max(light);
    let shape = match cp {
        0x2500 => lines(N, L, N, L),                               // ─
        0x2501 => lines(N, H, N, H),                               // ━
        0x2502 => lines(L, N, L, N),                               // │
        0x2503 => lines(H, N, H, N),                               // ┃
        0x2504 => return dashes_across(c, 3, light, gap, light),   // ┄
        0x2505 => return dashes_across(c, 3, heavy, gap, light),   // ┅
        0x2506 => return dashes_down(c, 3, light, gap, light),     // ┆
        0x2507 => return dashes_down(c, 3, heavy, gap, light),     // ┇
        0x2508 => return dashes_across(c, 4, light, gap, light),   // ┈
        0x2509 => return dashes_across(c, 4, heavy, gap, light),   // ┉
        0x250A => return dashes_down(c, 4, light, gap, light),     // ┊
        0x250B => return dashes_down(c, 4, heavy, gap, light),     // ┋
        0x250C => lines(N, L, L, N),                               // ┌
        0x250D => lines(N, H, L, N),                               // ┍
        0x250E => lines(N, L, H, N),                               // ┎
        0x250F => lines(N, H, H, N),                               // ┏
        0x2510 => lines(N, N, L, L),                               // ┐
        0x2511 => lines(N, N, L, H),                               // ┑
        0x2512 => lines(N, N, H, L),                               // ┒
        0x2513 => lines(N, N, H, H),                               // ┓
        0x2514 => lines(L, L, N, N),                               // └
        0x2515 => lines(L, H, N, N),                               // ┕
        0x2516 => lines(H, L, N, N),                               // ┖
        0x2517 => lines(H, H, N, N),                               // ┗
        0x2518 => lines(L, N, N, L),                               // ┘
        0x2519 => lines(L, N, N, H),                               // ┙
        0x251A => lines(H, N, N, L),                               // ┚
        0x251B => lines(H, N, N, H),                               // ┛
        0x251C => lines(L, L, L, N),                               // ├
        0x251D => lines(L, H, L, N),                               // ┝
        0x251E => lines(H, L, L, N),                               // ┞
        0x251F => lines(L, L, H, N),                               // ┟
        0x2520 => lines(H, L, H, N),                               // ┠
        0x2521 => lines(H, H, L, N),                               // ┡
        0x2522 => lines(L, H, H, N),                               // ┢
        0x2523 => lines(H, H, H, N),                               // ┣
        0x2524 => lines(L, N, L, L),                               // ┤
        0x2525 => lines(L, N, L, H),                               // ┥
        0x2526 => lines(H, N, L, L),                               // ┦
        0x2527 => lines(L, N, H, L),                               // ┧
        0x2528 => lines(H, N, H, L),                               // ┨
        0x2529 => lines(H, N, L, H),                               // ┩
        0x252A => lines(L, N, H, H),                               // ┪
        0x252B => lines(H, N, H, H),                               // ┫
        0x252C => lines(N, L, L, L),                               // ┬
        0x252D => lines(N, L, L, H),                               // ┭
        0x252E => lines(N, H, L, L),                               // ┮
        0x252F => lines(N, H, L, H),                               // ┯
        0x2530 => lines(N, L, H, L),                               // ┰
        0x2531 => lines(N, L, H, H),                               // ┱
        0x2532 => lines(N, H, H, L),                               // ┲
        0x2533 => lines(N, H, H, H),                               // ┳
        0x2534 => lines(L, L, N, L),                               // ┴
        0x2535 => lines(L, L, N, H),                               // ┵
        0x2536 => lines(L, H, N, L),                               // ┶
        0x2537 => lines(L, H, N, H),                               // ┷
        0x2538 => lines(H, L, N, L),                               // ┸
        0x2539 => lines(H, L, N, H),                               // ┹
        0x253A => lines(H, H, N, L),                               // ┺
        0x253B => lines(H, H, N, H),                               // ┻
        0x253C => lines(L, L, L, L),                               // ┼
        0x253D => lines(L, L, L, H),                               // ┽
        0x253E => lines(L, H, L, L),                               // ┾
        0x253F => lines(L, H, L, H),                               // ┿
        0x2540 => lines(H, L, L, L),                               // ╀
        0x2541 => lines(L, L, H, L),                               // ╁
        0x2542 => lines(H, L, H, L),                               // ╂
        0x2543 => lines(H, L, L, H),                               // ╃
        0x2544 => lines(H, H, L, L),                               // ╄
        0x2545 => lines(L, L, H, H),                               // ╅
        0x2546 => lines(L, H, H, L),                               // ╆
        0x2547 => lines(H, H, L, H),                               // ╇
        0x2548 => lines(L, H, H, H),                               // ╈
        0x2549 => lines(H, L, H, H),                               // ╉
        0x254A => lines(H, H, H, L),                               // ╊
        0x254B => lines(H, H, H, H),                               // ╋
        0x254C => return dashes_across(c, 2, light, light, light), // ╌
        0x254D => return dashes_across(c, 2, heavy, heavy, light), // ╍
        0x254E => return dashes_down(c, 2, light, heavy, light),   // ╎
        0x254F => return dashes_down(c, 2, heavy, heavy, light),   // ╏
        0x2550 => lines(N, D, N, D),                               // ═
        0x2551 => lines(D, N, D, N),                               // ║
        0x2552 => lines(N, D, L, N),                               // ╒
        0x2553 => lines(N, L, D, N),                               // ╓
        0x2554 => lines(N, D, D, N),                               // ╔
        0x2555 => lines(N, N, L, D),                               // ╕
        0x2556 => lines(N, N, D, L),                               // ╖
        0x2557 => lines(N, N, D, D),                               // ╗
        0x2558 => lines(L, D, N, N),                               // ╘
        0x2559 => lines(D, L, N, N),                               // ╙
        0x255A => lines(D, D, N, N),                               // ╚
        0x255B => lines(L, N, N, D),                               // ╛
        0x255C => lines(D, N, N, L),                               // ╜
        0x255D => lines(D, N, N, D),                               // ╝
        0x255E => lines(L, D, L, N),                               // ╞
        0x255F => lines(D, L, D, N),                               // ╟
        0x2560 => lines(D, D, D, N),                               // ╠
        0x2561 => lines(L, N, L, D),                               // ╡
        0x2562 => lines(D, N, D, L),                               // ╢
        0x2563 => lines(D, N, D, D),                               // ╣
        0x2564 => lines(N, D, L, D),                               // ╤
        0x2565 => lines(N, L, D, L),                               // ╥
        0x2566 => lines(N, D, D, D),                               // ╦
        0x2567 => lines(L, D, N, D),                               // ╧
        0x2568 => lines(D, L, N, L),                               // ╨
        0x2569 => lines(D, D, N, D),                               // ╩
        0x256A => lines(L, D, L, D),                               // ╪
        0x256B => lines(D, L, D, L),                               // ╫
        0x256C => lines(D, D, D, D),                               // ╬
        0x256D => return arc(c, Corner::BottomRight, light),       // ╭
        0x256E => return arc(c, Corner::BottomLeft, light),        // ╮
        0x256F => return arc(c, Corner::TopLeft, light),           // ╯
        0x2570 => return arc(c, Corner::TopRight, light),          // ╰
        0x2571 => return diagonal(c, true, light),                 // ╱
        0x2572 => return diagonal(c, false, light),                // ╲
        0x2573 => {
            // ╳
            diagonal(c, true, light);
            return diagonal(c, false, light);
        }
        0x2574 => lines(N, N, N, L), // ╴
        0x2575 => lines(L, N, N, N), // ╵
        0x2576 => lines(N, L, N, N), // ╶
        0x2577 => lines(N, N, L, N), // ╷
        0x2578 => lines(N, N, N, H), // ╸
        0x2579 => lines(H, N, N, N), // ╹
        0x257A => lines(N, H, N, N), // ╺
        0x257B => lines(N, N, H, N), // ╻
        0x257C => lines(N, H, N, L), // ╼
        0x257D => lines(L, N, H, N), // ╽
        0x257E => lines(N, L, N, H), // ╾
        0x257F => lines(H, N, L, N), // ╿
        _ => return,
    };
    draw_lines(c, shape, light);
}

/// A junction: each arm from the centre to its edge, the arms of a heavy
/// or a double line meeting the others where Ghostty's `linesChar` has them
/// meet — copied rule by rule, because a mismatch shows as a notch where
/// two characters join.
fn draw_lines(c: &mut Canvas, l: Lines, light: i32) {
    let (w, h) = (c.w, c.h);
    let heavy = 2 * light;

    let h_light_top = sub(h, light) / 2;
    let h_light_bottom = h_light_top + light;
    let h_heavy_top = sub(h, heavy) / 2;
    let h_heavy_bottom = h_heavy_top + heavy;
    // The outer edges of the two strokes of a double line; the inner ones
    // are the light line's.
    let h_double_top = sub(h_light_top, light);
    let h_double_bottom = h_light_bottom + light;

    let v_light_left = sub(w, light) / 2;
    let v_light_right = v_light_left + light;
    let v_heavy_left = sub(w, heavy) / 2;
    let v_heavy_right = v_heavy_left + heavy;
    let v_double_left = sub(v_light_left, light);
    let v_double_right = v_light_right + light;

    let up_bottom = if l.left == H || l.right == H {
        h_heavy_bottom
    } else if l.left != l.right || l.down == l.up {
        if l.left == D || l.right == D { h_double_bottom } else { h_light_bottom }
    } else if l.left == N && l.right == N {
        h_light_bottom
    } else {
        h_light_top
    };

    let down_top = if l.left == H || l.right == H {
        h_heavy_top
    } else if l.left != l.right || l.up == l.down {
        if l.left == D || l.right == D { h_double_top } else { h_light_top }
    } else if l.left == N && l.right == N {
        h_light_top
    } else {
        h_light_bottom
    };

    let left_right = if l.up == H || l.down == H {
        v_heavy_right
    } else if l.up != l.down || l.left == l.right {
        if l.up == D || l.down == D { v_double_right } else { v_light_right }
    } else if l.up == N && l.down == N {
        v_light_right
    } else {
        v_light_left
    };

    let right_left = if l.up == H || l.down == H {
        v_heavy_left
    } else if l.up != l.down || l.right == l.left {
        if l.up == D || l.down == D { v_double_left } else { v_light_left }
    } else if l.up == N && l.down == N {
        v_light_left
    } else {
        v_light_right
    };

    match l.up {
        N => {}
        L => c.rect(v_light_left, 0, v_light_right, up_bottom),
        H => c.rect(v_heavy_left, 0, v_heavy_right, up_bottom),
        D => {
            let left_bottom = if l.left == D { h_light_top } else { up_bottom };
            let right_bottom = if l.right == D { h_light_top } else { up_bottom };
            c.rect(v_double_left, 0, v_light_left, left_bottom);
            c.rect(v_light_right, 0, v_double_right, right_bottom);
        }
    }

    match l.right {
        N => {}
        L => c.rect(right_left, h_light_top, w, h_light_bottom),
        H => c.rect(right_left, h_heavy_top, w, h_heavy_bottom),
        D => {
            let top_left = if l.up == D { v_light_right } else { right_left };
            let bottom_left = if l.down == D { v_light_right } else { right_left };
            c.rect(top_left, h_double_top, w, h_light_top);
            c.rect(bottom_left, h_light_bottom, w, h_double_bottom);
        }
    }

    match l.down {
        N => {}
        L => c.rect(v_light_left, down_top, v_light_right, h),
        H => c.rect(v_heavy_left, down_top, v_heavy_right, h),
        D => {
            let left_top = if l.left == D { h_light_bottom } else { down_top };
            let right_top = if l.right == D { h_light_bottom } else { down_top };
            c.rect(v_double_left, left_top, v_light_left, h);
            c.rect(v_light_right, right_top, v_double_right, h);
        }
    }

    match l.left {
        N => {}
        L => c.rect(0, h_light_top, left_right, h_light_bottom),
        H => c.rect(0, h_heavy_top, left_right, h_heavy_bottom),
        D => {
            let top_right = if l.up == D { v_light_left } else { left_right };
            let bottom_right = if l.down == D { v_light_left } else { left_right };
            c.rect(0, h_double_top, top_right, h_light_top);
            c.rect(0, h_light_bottom, bottom_right, h_double_bottom);
        }
    }
}

/// `count` dashes across the middle, with half a gap at each end so that a
/// row of them tiles into even dashes and gaps. Pixels left over go into
/// the dashes, where they show least; a cell too narrow for a pixel of
/// each is a solid light line.
fn dashes_across(c: &mut Canvas, count: i32, thick: i32, desired_gap: i32, light: i32) {
    let (w, h) = (c.w, c.h);
    if w < 2 * count {
        let y = sub(h, light) / 2;
        return c.rect(0, y, w, y + light);
    }
    // Gaps never take more than half the cell: smaller dashes read as dots.
    let gap = desired_gap.min(w / (2 * count));
    let dashes = w - count * gap;
    let (dash, mut extra) = (dashes / count, dashes % count);
    let y = sub(h, thick) / 2;
    let mut x = gap / 2;
    for _ in 0..count {
        let mut x1 = x + dash;
        if extra > 0 {
            extra -= 1;
            x1 += 1;
        }
        c.rect(x, y, x1, y + thick);
        x = x1 + gap;
    }
}

/// `count` dashes down the middle, a whole gap at the bottom rather than a
/// half at each end: a vertical dash then meets a solid line above it
/// without a notch, and centring matters less up and down.
fn dashes_down(c: &mut Canvas, count: i32, thick: i32, desired_gap: i32, light: i32) {
    let (w, h) = (c.w, c.h);
    if h < 2 * count {
        let x = sub(w, light) / 2;
        return c.rect(x, 0, x + light, h);
    }
    let gap = desired_gap.min(h / (2 * count));
    let dashes = h - count * gap;
    let (dash, mut extra) = (dashes / count, dashes % count);
    let x = sub(w, thick) / 2;
    let mut y = 0;
    for _ in 0..count {
        let mut y1 = y + dash;
        if extra > 0 {
            extra -= 1;
            y1 += 1;
        }
        c.rect(x, y, x + thick, y1);
        y = y1 + gap;
    }
}

/// A rounded corner: a straight arm from one edge, a quarter curve, an arm
/// to the other edge. The stroke's centre is the centre of the straight
/// line of the same thickness, so `╭─` and `│` meet edge to edge.
fn arc(c: &mut Canvas, corner: Corner, t: i32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let cx = (sub(c.w, t) / 2) as f32 + t as f32 / 2.0;
    let cy = (sub(c.h, t) / 2) as f32 + t as f32 / 2.0;
    let r = w.min(h) / 2.0;
    // How far from the centre the middle control points sit.
    let s = 0.25 * r;
    // Which way the vertical arm runs from the centre, and the horizontal.
    let (vy, edge_y) = match corner {
        Corner::TopLeft | Corner::TopRight => (-1.0, 0.0),
        Corner::BottomLeft | Corner::BottomRight => (1.0, h),
    };
    let (hx, edge_x) = match corner {
        Corner::TopLeft | Corner::BottomLeft => (-1.0, 0.0),
        Corner::TopRight | Corner::BottomRight => (1.0, w),
    };
    let start = (cx, cy + vy * r);
    let end = (cx + hx * r, cy);
    // An arm runs only outwards: where the curve already reaches the edge
    // (r rounds past it on an odd cell) a line back would fold the stroke.
    let mut stroke = if (edge_y - start.1) * vy > 0.01 {
        Stroke::new((cx, edge_y), t).then(Segment::Line(start))
    } else {
        Stroke::new(start, t)
    };
    stroke = stroke.then(Segment::Cubic((cx, cy + vy * s), (cx + hx * s, cy), end));
    if (edge_x - end.0) * hx > 0.01 {
        stroke = stroke.then(Segment::Line((edge_x, cy)));
    }
    c.stroke(stroke);
}

/// Corner to corner, overshooting each by half a pixel along the slope so
/// that a run of them is one unbroken line.
fn diagonal(c: &mut Canvas, rising: bool, light: i32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let sx = (w / h).min(1.0) * 0.5;
    let sy = (h / w).min(1.0) * 0.5;
    let stroke = if rising {
        Stroke::new((w + sx, -sy), light).then(Segment::Line((-sx, h + sy)))
    } else {
        Stroke::new((-sx, -sy), light).then(Segment::Line((w + sx, h + sy)))
    };
    c.stroke(stroke);
}

// Geometric shapes ◢◣◤◥ (geometric_shapes.zig).

fn corner_triangle(c: &mut Canvas, cp: u32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let points = match cp {
        0x25E2 => [(0.0, h), (w, h), (w, 0.0)],     // ◢
        0x25E3 => [(0.0, 0.0), (0.0, h), (w, h)],   // ◣
        0x25E4 => [(0.0, 0.0), (0.0, h), (w, 0.0)], // ◤
        0x25E5 => [(0.0, 0.0), (w, h), (w, 0.0)],   // ◥
        _ => return,
    };
    c.triangle(points);
}

// Powerline U+E0B0–E0B3 (powerline.zig).

fn powerline(c: &mut Canvas, cp: u32, light: i32) {
    let (w, h) = (c.w as f32, c.h as f32);
    match cp {
        0xE0B0 => c.triangle([(0.0, 0.0), (w, h / 2.0), (0.0, h)]),
        0xE0B2 => c.triangle([(w, 0.0), (0.0, h / 2.0), (w, h)]),
        0xE0B1 => {
            c.stroke(Stroke::new((0.0, 0.0), light).then(Segment::Line((w, h / 2.0))).then(Segment::Line((0.0, h))))
        }
        0xE0B3 => {
            c.stroke(Stroke::new((w, 0.0), light).then(Segment::Line((0.0, h / 2.0))).then(Segment::Line((w, h))))
        }
        _ => {}
    }
}

// Braille U+2800–28FF (braille.zig).

/// Eight square dots in two columns of four. The plan is Ghostty's: a dot,
/// margins and spacing from a quarter of the width and an eighth of the
/// height, then the pixels left over go — in this order — to a dot of at
/// least one pixel, to a margin of at least one, to spacing, to margins and
/// last to bigger dots, so every cell of one size draws the same pattern.
fn braille(c: &mut Canvas, cp: u32) {
    let (width, height) = (c.w, c.h);
    let mut w = (width / 4).min(height / 8);
    let mut x_spacing = width / 4;
    let mut y_spacing = height / 8;
    let mut x_margin = x_spacing / 2;
    let mut y_margin = y_spacing / 2;
    let mut x_left = width - 2 * x_margin - x_spacing - 2 * w;
    let mut y_left = height - 2 * y_margin - 3 * y_spacing - 4 * w;

    if x_left >= 2 && y_left >= 4 && w == 0 {
        w += 1;
        x_left -= 2;
        y_left -= 4;
    }
    if x_left >= 2 && x_margin == 0 {
        x_margin = 1;
        x_left -= 2;
    }
    if y_left >= 2 && y_margin == 0 {
        y_margin = 1;
        y_left -= 2;
    }
    if x_left >= 1 {
        x_spacing += 1;
        x_left -= 1;
    }
    if y_left >= 3 {
        y_spacing += 1;
        y_left -= 3;
    }
    if x_left >= 2 {
        x_margin += 1;
        x_left -= 2;
    }
    if y_left >= 2 {
        y_margin += 1;
        y_left -= 2;
    }
    if x_left >= 2 && y_left >= 4 {
        w += 1;
    }

    let x = [x_margin, x_margin + w + x_spacing];
    let y = [y_margin, y_margin + w + y_spacing, y_margin + 2 * (w + y_spacing), y_margin + 3 * (w + y_spacing)];
    // The codepoint's low byte is the dots: bits 0–2 the left column's top
    // three, 3–5 the right's, 6 and 7 the bottom row left and right.
    const DOTS: [(usize, usize); 8] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
    let bits = cp & 0xFF;
    for (bit, (column, row)) in DOTS.iter().enumerate() {
        if bits & (1 << bit) != 0 {
            c.apart(x[*column], y[*row], x[*column] + w, y[*row] + w);
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "points and alphas compared are whole pixels or the constants themselves: equality is the claim"
)]
mod tests {
    use super::*;

    fn pieces(c: char, w: i32, h: i32, light: i32) -> Vec<Piece> {
        let mut out = Vec::new();
        draw(c, w, h, light, &mut out);
        out
    }

    fn rects(c: char, w: i32, h: i32, light: i32) -> Vec<(i32, i32, i32, i32)> {
        pieces(c, w, h, light)
            .into_iter()
            .filter_map(|p| match p {
                Piece::Rect { x0, y0, x1, y1, .. } => Some((x0, y0, x1, y1)),
                _ => None,
            })
            .collect()
    }

    fn every_drawn() -> impl Iterator<Item = char> {
        (0x2500..=0x259F)
            .chain(0x25E2..=0x25E5)
            .chain(0x2800..=0x28FF)
            .chain(0xE0B0..=0xE0B3)
            .filter_map(char::from_u32)
    }

    /// Any cell a zoom or a tiny font can produce: nothing panics, and a
    /// rectangle is never inverted, never outside the cell and never over
    /// another of the same character (it would be blended twice). Every
    /// small size, where the rules run out of pixels, and the big ones of
    /// zooms at 2×.
    #[test]
    fn every_character_stays_inside_any_cell() {
        let mut out = Vec::new();
        for c in every_drawn() {
            assert!(drawn(c), "{c}");
            for w in (1..=20).chain([24, 29, 31, 40]) {
                for h in (1..=36).chain([41, 47, 52, 64, 80]) {
                    for light in 1..=3 {
                        out.clear();
                        draw(c, w, h, light, &mut out);
                        let mut seen: Vec<(i32, i32, i32, i32)> = Vec::new();
                        for piece in &out {
                            if let Piece::Rect { x0, y0, x1, y1, alpha } = *piece {
                                assert!(0 <= x0 && x0 < x1 && x1 <= w, "{c} {w}×{h}/{light}: {piece:?}");
                                assert!(0 <= y0 && y0 < y1 && y1 <= h, "{c} {w}×{h}/{light}: {piece:?}");
                                assert!(alpha > 0.0 && alpha <= 1.0);
                                let overlap = seen.iter().find(|r| r.0 < x1 && x0 < r.2 && r.1 < y1 && y0 < r.3);
                                assert!(overlap.is_none(), "{c} {w}×{h}/{light}: {piece:?} over {overlap:?}");
                                seen.push((x0, y0, x1, y1));
                            }
                        }
                    }
                }
            }
        }
        out.clear();
        draw('█', 0, 17, 1, &mut out);
        draw('█', 8, 0, 1, &mut out);
        assert!(out.is_empty(), "a cell under a pixel draws nothing");
    }

    #[test]
    fn a_full_block_is_the_whole_cell_and_halves_meet() {
        assert_eq!(pieces('█', 14, 34, 2), vec![Piece::Rect { x0: 0, y0: 0, x1: 14, y1: 34, alpha: 1.0 }]);
        for w in [7, 14, 15] {
            let left = rects('▌', w, 34, 2)[0];
            let right = rects('▐', w, 34, 2)[0];
            assert_eq!(left.0, 0);
            assert_eq!(right.2, w);
            assert!(right.0 <= left.2, "{w}: ▌ ends at {}, ▐ starts at {}", left.2, right.0);
            assert!(left.2 - right.0 <= 1, "they overlap by a pixel at most");
        }
        // The eighths: ▁ is the bottom eighth, ▇ seven of them.
        assert_eq!(rects('▁', 8, 32, 1), vec![(0, 28, 8, 32)]);
        assert_eq!(rects('▇', 8, 32, 1), vec![(0, 4, 8, 32)]);
        assert_eq!(rects('▏', 16, 32, 1), vec![(0, 0, 2, 32)]);
        assert_eq!(rects('▉', 16, 32, 1), vec![(0, 0, 14, 32)]);
        assert_eq!(rects('▔', 8, 32, 1), vec![(0, 0, 8, 4)]);
        assert_eq!(rects('▕', 16, 32, 1), vec![(14, 0, 16, 32)]);
        // A quadrant logo cell: ▛ is three quarters. On 15 × 33 the halves
        // are 0..8 and 7..15 (0..17 and 16..33); what overlaps is painted
        // once, and the two upper quarters are one rectangle.
        assert_eq!(rects('▛', 15, 33, 2), vec![(0, 0, 15, 17), (0, 17, 8, 33)]);
        // A line is one rectangle from edge to edge, whatever its arms.
        assert_eq!(rects('─', 15, 34, 2), vec![(0, 16, 15, 18)]);
        assert_eq!(rects('│', 15, 34, 2), vec![(6, 0, 8, 34)]);
        assert_eq!(rects('┼', 15, 34, 2).len(), 3, "│ whole, ─ in two around it");
    }

    #[test]
    fn shades_are_the_text_colour_at_a_quarter_a_half_and_three_quarters() {
        let alpha = |c| match pieces(c, 8, 16, 1)[..] {
            [Piece::Rect { x0: 0, y0: 0, x1: 8, y1: 16, alpha }] => alpha,
            ref other => panic!("{other:?}"),
        };
        assert_eq!(alpha('░'), 64.0 / 255.0);
        assert_eq!(alpha('▒'), 128.0 / 255.0);
        assert_eq!(alpha('▓'), 192.0 / 255.0);
    }

    /// Lines reach the edges they leave by, and a junction's arms are the
    /// straight lines' own: `┼` is `─` over `│`, `╭` ends where `│` and `─`
    /// are.
    /// The extent of `rects` along x (or y), asserting they leave no hole.
    fn covered(mut spans: Vec<(i32, i32)>) -> (i32, i32) {
        spans.sort();
        let mut reach = spans[0];
        for span in &spans[1..] {
            assert!(span.0 <= reach.1, "a hole between {reach:?} and {span:?}");
            reach.1 = reach.1.max(span.1);
        }
        reach
    }

    #[test]
    fn lines_meet_their_neighbours() {
        let (w, h, t) = (15, 34, 2);
        for (c, ys) in [('─', vec![(16, 18)]), ('━', vec![(15, 19)]), ('═', vec![(14, 16), (18, 20)])] {
            let r = rects(c, w, h, t);
            for (y0, y1) in ys {
                let stroke: Vec<_> = r.iter().filter(|r| (r.1, r.3) == (y0, y1)).map(|r| (r.0, r.2)).collect();
                assert_eq!(covered(stroke), (0, w), "{c} at {y0}..{y1}: {r:?}");
            }
        }
        for (c, xs) in [('│', vec![(6, 8)]), ('┃', vec![(5, 9)]), ('║', vec![(4, 6), (8, 10)])] {
            let r = rects(c, w, h, t);
            for (x0, x1) in xs {
                let stroke: Vec<_> = r.iter().filter(|r| (r.0, r.2) == (x0, x1)).map(|r| (r.1, r.3)).collect();
                assert_eq!(covered(stroke), (0, h), "{c} at {x0}..{x1}: {r:?}");
            }
        }
        let cross = rects('┼', w, h, t);
        assert!(cross.iter().all(|r| (r.1, r.3) == (16, 18) || (r.0, r.2) == (6, 8)), "{cross:?}");
        let area: i32 = cross.iter().map(|r| (r.2 - r.0) * (r.3 - r.1)).sum();
        assert_eq!(area, w * t + h * t - t * t, "┼ is ─ and │, their crossing painted once");

        let Piece::Stroke(corner) = pieces('╭', w, h, t)[0] else { panic!("╭ is a stroke") };
        assert_eq!(corner.width, 2.0);
        assert_eq!(corner.from, (7.0, 34.0), "it starts at the bottom edge, on │'s centre");
        let Some(Segment::Line(end)) = corner.segments().last() else { panic!("{corner:?}") };
        assert_eq!(*end, (15.0, 17.0), "and ends at the right edge, on ─'s centre");
        let Piece::Stroke(corner) = pieces('╯', w, h, t)[0] else { panic!("╯ is a stroke") };
        assert_eq!(corner.from, (7.0, 0.0));
        // The curve overshoots the left edge on an odd cell; no arm runs back.
        let Some(Segment::Cubic(_, _, end)) = corner.segments().last() else { panic!("{corner:?}") };
        assert!(end.0 <= 0.0 && end.1 == 17.0, "{end:?}");
    }

    #[test]
    fn dashes_tile_evenly_and_a_tiny_cell_draws_a_line() {
        // 24 px, three dashes, gaps of 4: half a gap at each end.
        assert_eq!(rects('┄', 24, 34, 2), vec![(2, 16, 6, 18), (10, 16, 14, 18), (18, 16, 22, 18)]);
        // 16 px: the gap shrinks to 2 so that dashes stay longer than gaps,
        // and the pixel left over lengthens the first dash.
        assert_eq!(rects('┄', 16, 34, 2), vec![(1, 16, 5, 18), (7, 16, 10, 18), (12, 16, 15, 18)]);
        let four = rects('┈', 16, 34, 2);
        assert_eq!(four.len(), 4);
        assert_eq!(four[0].0, 1, "half a gap before the first dash");
        assert_eq!(16 - four[3].2, 1, "and after the last");
        let down = rects('┆', 15, 34, 2);
        assert_eq!(down.len(), 3);
        assert_eq!(down[0].1, 0, "a vertical dash starts at the top");
        assert!(down[2].3 < 34, "and leaves its gap at the bottom");
        assert_eq!(rects('┄', 5, 34, 1), vec![(0, 16, 5, 17)], "too narrow for dashes: a line");
        assert_eq!(rects('┊', 8, 7, 1), vec![(3, 0, 4, 7)]);
    }

    #[test]
    fn braille_dots_follow_the_bits() {
        let (w, h) = (15, 34);
        let all = rects('⣿', w, h, 2);
        assert_eq!(all.len(), 8);
        let size = all[0].2 - all[0].0;
        assert!(size >= 1 && all.iter().all(|r| r.2 - r.0 == size && r.3 - r.1 == size), "square dots of one size");
        let one = |c| {
            let r = rects(c, w, h, 2);
            assert_eq!(r.len(), 1, "{c}");
            r[0]
        };
        let (left, right) = (all.iter().map(|r| r.0).min().unwrap(), all.iter().map(|r| r.0).max().unwrap());
        let (top, bottom) = (all.iter().map(|r| r.1).min().unwrap(), all.iter().map(|r| r.1).max().unwrap());
        assert_eq!((one('⠁').0, one('⠁').1), (left, top));
        assert_eq!((one('⡀').0, one('⡀').1), (left, bottom), "bit 6 is the bottom left");
        assert_eq!((one('⢀').0, one('⢀').1), (right, bottom), "bit 7 is the bottom right");
        assert_eq!((one('⠈').0, one('⠈').1), (right, top), "bit 3 is the top right");
        assert!(pieces('⠀', w, h, 2).is_empty());
    }

    #[test]
    fn triangles_and_arrows_fill_the_cell() {
        assert_eq!(pieces('◢', 8, 16, 1), vec![Piece::Triangle([(0.0, 16.0), (8.0, 16.0), (8.0, 0.0)])]);
        assert_eq!(pieces('\u{E0B0}', 8, 16, 1), vec![Piece::Triangle([(0.0, 0.0), (8.0, 8.0), (0.0, 16.0)])]);
        let Piece::Stroke(arrow) = pieces('\u{E0B3}', 8, 16, 1)[0] else { panic!() };
        assert_eq!(arrow.from, (8.0, 0.0));
        assert_eq!(arrow.segments(), &[Segment::Line((0.0, 8.0)), Segment::Line((8.0, 16.0))]);
    }

    /// What GPUI rasterises: the cell's size as the document's, rectangles
    /// and triangles as one filled path, strokes and translucent pieces as
    /// their own.
    #[test]
    fn a_character_becomes_an_svg_of_its_cell() {
        let mut out = Vec::new();
        draw('▚', 8, 16, 1, &mut out);
        assert_eq!(
            svg(&out, 8, 16),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="16" viewBox="0 0 8 16"><path d="M0 0H4V8H0ZM4 8H8V16H4Z"/></svg>"#
        );
        out.clear();
        draw('╭', 8, 16, 1, &mut out);
        let corner = svg(&out, 8, 16);
        // Down the centre of │, a quarter curve, on along the centre of ─.
        let arc =
            r#"<path fill="none" stroke="black" stroke-width="1" d="M3.5 16L3.5 11.5C3.5 8.5 4.5 7.5 7.5 7.5L8 7.5"/>"#;
        assert!(corner.contains(arc), "{corner}");
        out.clear();
        draw('◢', 8, 16, 1, &mut out);
        assert!(svg(&out, 8, 16).contains(r#"<path d="M0 16L8 16L8 0Z"/>"#));
        let shade = [Piece::Rect { x0: 0, y0: 0, x1: 8, y1: 16, alpha: 0.5 }];
        assert!(svg(&shade, 8, 16).contains(r#"<path fill-opacity="0.5" d="M0 0H8V16H0Z"/>"#));
    }

    #[test]
    fn only_pseudographics_are_drawn() {
        for c in ['a', ' ', '~', 'ж', 'Я', '\u{25A0}', '\u{25E1}', '\u{25E6}', '\u{24FF}', '\u{27FF}', '\u{2900}'] {
            assert!(!drawn(c), "{c:?}");
        }
        for c in ['\u{E0AF}', '\u{E0B4}', '日', '😀'] {
            assert!(!drawn(c), "{c:?}");
        }
        assert!(every_drawn().all(drawn));
        assert_eq!(every_drawn().count(), 0x80 + 0x20 + 4 + 0x100 + 4);
    }
}
