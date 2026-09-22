//! The terminal grid as a GPUI `Element` of its own (T1).
//!
//! What it draws is the screen copy: runs of same-coloured cells as text runs,
//! backgrounds as rectangles, the cursor from the delta. There is no parser
//! here and no dirty-row tracking of an engine — what is dirty is what the
//! last delta brought. A tree of `div`s per run was measured at 1.14 s of CPU
//! for output the shell produced in 0.3 s; this paints quads and shaped lines
//! directly, and leans on GPUI's line-layout cache for rows that did not
//! change between frames.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Element, ElementId, ElementInputHandler, Entity, FocusHandle, Font, FontStyle, FontWeight,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Point,
    SharedString, StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window, fill, outline, point, px,
    relative, rgb, size,
};
use molf_proto::{Span, attrs};
use unicode_width::UnicodeWidthChar;

use super::{links::Link, selection::Selection, view::TerminalView};

/// Line height as a multiple of the font size. The engine thinks in rows, so
/// this is what turns a panel's height into a row count (T3).
const LINE_HEIGHT: f32 = 1.3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub cell_width: Pixels,
    pub line_height: Pixels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

impl CursorShape {
    /// The program's DECSCUSR wins; without one, the person's setting (T13).
    pub fn resolve(from_program: u8, setting: CursorShape) -> Self {
        match from_program {
            1 => CursorShape::Block,
            2 => CursorShape::Bar,
            3 => CursorShape::Underline,
            _ => setting,
        }
    }
}

/// Where the grid sits in the window and how big a cell is, written during
/// paint and read by mouse handlers: a listener has no bounds of its own.
#[derive(Debug, Clone, Copy, Default)]
pub struct Geometry {
    pub origin: Point<Pixels>,
    pub size: gpui::Size<Pixels>,
    pub cell_width: Pixels,
    pub line_height: Pixels,
}

impl Geometry {
    /// The cell under a window position, clamped to the grid.
    pub fn cell_at(&self, position: Point<Pixels>, cols: u16, rows: u16) -> (u16, u16) {
        if self.cell_width <= px(0.) || self.line_height <= px(0.) {
            return (0, 0);
        }
        let x = f32::from(position.x - self.origin.x) / f32::from(self.cell_width);
        let y = f32::from(position.y - self.origin.y) / f32::from(self.line_height);
        let col = (x.max(0.0) as u32).min(cols.saturating_sub(1) as u32) as u16;
        let row = (y.max(0.0) as u32).min(rows.saturating_sub(1) as u32) as u16;
        (col, row)
    }

    /// Pixels inside the grid, for mouse reporting (T5).
    pub fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        (f32::from(position.x - self.origin.x).max(0.0), f32::from(position.y - self.origin.y).max(0.0))
    }
}

/// Everything a frame needs, taken out of the view before painting so that
/// paint touches no entity (A7).
pub struct Snapshot {
    pub rows: Vec<Vec<Span>>,
    pub cursor: Option<(u16, u16)>,
    pub cursor_shape: CursorShape,
    pub fg: u32,
    pub bg: u32,
    /// Absolute row of the first visible row, for the selection.
    pub offset: u64,
    pub cols: u16,
    pub selection: Option<Selection>,
    /// Matches of the search query in the visible rows: `(row, col, len)`.
    pub matches: Vec<(u16, u16, u16)>,
    pub current_match: Option<(u16, u16, u16)>,
    /// The link under the pointer while the modifier is held (T9).
    pub hovered_link: Option<(u16, Link)>,
    pub font_family: SharedString,
    pub font_size: f32,
    /// This tab has the keyboard: a filled cursor. Otherwise a hollow one.
    pub focused: bool,
    pub selection_color: Hsla,
    pub match_color: Hsla,
    pub current_match_color: Hsla,
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
    focus: FocusHandle,
    snapshot: Snapshot,
    geometry: Rc<Cell<Geometry>>,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>, focus: FocusHandle, snapshot: Snapshot, geometry: Rc<Cell<Geometry>>) -> Self {
        Self { view, focus, snapshot, geometry }
    }
}

impl IntoElement for TerminalElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

struct Batch {
    row: u16,
    col: u16,
    text: String,
    run: TextRun,
}

pub struct Layout {
    metrics: Metrics,
    hitbox: Hitbox,
    backgrounds: Vec<(Bounds<Pixels>, Hsla)>,
    overlays: Vec<(Bounds<Pixels>, Hsla)>,
    batches: Vec<Batch>,
    cursor: Option<(Bounds<Pixels>, Hsla, bool)>,
    font_size: Pixels,
}

fn color(value: u32) -> Hsla {
    rgb(value).into()
}

pub fn metrics(window: &Window, family: &SharedString, font_size: f32) -> Metrics {
    let font = Font { family: family.clone(), ..gpui::font(family.clone()) };
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(&font);
    let size = px(font_size);
    // `ch_advance` is the advance of `0`: for a monospace face, the cell.
    let cell_width = text_system.ch_advance(font_id, size).unwrap_or(size * 0.6);
    Metrics { cell_width, line_height: (size * LINE_HEIGHT).round() }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Layout;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Layout {
        let snapshot = &self.snapshot;
        let metrics = metrics(window, &snapshot.font_family, snapshot.font_size);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        // The size of the panel decides the size of the grid (T3). Told to the
        // view after this frame: nothing is updated from inside a paint pass.
        let cols = (f32::from(bounds.size.width) / f32::from(metrics.cell_width)).floor().max(2.0) as u16;
        let rows = (f32::from(bounds.size.height) / f32::from(metrics.line_height)).floor().max(1.0) as u16;
        let view = self.view.clone();
        window.defer(cx, move |_, cx| {
            view.update(cx, |view, cx| view.fit(cols, rows, cx));
        });

        let cell = |col: u16, row: u16, width: u16| {
            Bounds::new(
                point(
                    bounds.origin.x + metrics.cell_width * col as f32,
                    bounds.origin.y + metrics.line_height * row as f32,
                ),
                size(metrics.cell_width * width as f32, metrics.line_height),
            )
        };

        let default_fg = color(snapshot.fg);
        let base = gpui::font(snapshot.font_family.clone());
        let mut backgrounds: Vec<(Bounds<Pixels>, Hsla)> = Vec::new();
        let mut batches: Vec<Batch> = Vec::new();

        // A frame that arrived with another geometry than the panel has is
        // drawn as it came: what does not fit is clipped, what is missing is
        // background (T3).
        for (row_index, row) in snapshot.rows.iter().enumerate().take(rows as usize) {
            let row_index = row_index as u16;
            let mut col = 0u16;
            let hovered = snapshot.hovered_link.as_ref().filter(|(r, _)| *r == row_index).map(|(_, link)| link);
            for span in row {
                let width: u16 = span.text().chars().map(|c| c.width().unwrap_or(0) as u16).sum();
                if width == 0 {
                    continue;
                }
                if let Some(bg) = span.2 {
                    // Neighbouring runs of one colour become one rectangle.
                    match backgrounds.last_mut() {
                        Some((last, last_color))
                            if *last_color == color(bg)
                                && last.origin.y == cell(col, row_index, 1).origin.y
                                && last.origin.x + last.size.width == cell(col, row_index, 1).origin.x =>
                        {
                            last.size.width += metrics.cell_width * width as f32;
                        }
                        _ => backgrounds.push((cell(col, row_index, width), color(bg))),
                    }
                }
                let bits = span.3;
                let mut fg = span.1.map(color).unwrap_or(default_fg);
                if bits & attrs::FAINT != 0 {
                    fg.a *= 0.6;
                }
                let font = Font {
                    weight: if bits & attrs::BOLD != 0 { FontWeight::BOLD } else { FontWeight::NORMAL },
                    style: if bits & attrs::ITALIC != 0 { FontStyle::Italic } else { FontStyle::Normal },
                    ..base.clone()
                };
                let underlined = bits & attrs::UNDERLINE != 0;
                let strikethrough = (bits & attrs::STRIKETHROUGH != 0)
                    .then(|| StrikethroughStyle { thickness: px(1.), color: Some(fg) });

                // Blank runs carry only a background; shaping spaces is work
                // nobody sees, and most of a shell's screen is spaces.
                let mut start = col;
                let mut text = String::new();
                let mut flush = |text: &mut String, start: u16, end: u16| {
                    if text.trim().is_empty() && !underlined && strikethrough.is_none() {
                        text.clear();
                        return;
                    }
                    let link_here = hovered.is_some_and(|l| l.from <= end.saturating_sub(1) && start <= l.to);
                    let underline = (underlined || link_here)
                        .then(|| UnderlineStyle { thickness: px(1.), color: Some(fg), wavy: false });
                    batches.push(Batch {
                        row: row_index,
                        col: start,
                        text: std::mem::take(text),
                        run: TextRun {
                            len: 0,
                            font: font.clone(),
                            color: fg,
                            background_color: None,
                            underline,
                            strikethrough,
                        },
                    });
                };
                for ch in span.text().chars() {
                    let w = ch.width().unwrap_or(0) as u16;
                    if w == 0 {
                        text.push(ch);
                        continue;
                    }
                    // A hovered link is underlined over its own columns only,
                    // so the run is cut at the link's edges.
                    // And at the cursor cell, whose character is painted in
                    // the background colour when the block covers it.
                    let edge = hovered.is_some_and(|l| col == l.from || col == l.to + 1)
                        || snapshot.cursor.is_some_and(|(x, y)| y == row_index && (col == x || col == x + 1));
                    if edge && !text.is_empty() {
                        flush(&mut text, start, col);
                    }
                    if text.is_empty() {
                        start = col;
                    }
                    text.push(ch);
                    col += w;
                    // Forced advance places one glyph per cell; a wide glyph
                    // takes two, so the run ends with it and the next one
                    // starts at the right column.
                    if w > 1 {
                        flush(&mut text, start, col);
                    }
                }
                if !text.is_empty() {
                    flush(&mut text, start, col);
                }
            }
        }

        // Selection and search marks go over the backgrounds, under the text.
        let mut overlays = Vec::new();
        for row in 0..rows.min(snapshot.rows.len() as u16) {
            if let Some(selection) = &snapshot.selection
                && let Some((from, to)) = selection.columns_on(snapshot.offset + row as u64, snapshot.cols.max(cols))
            {
                overlays.push((cell(from, row, to - from + 1), snapshot.selection_color));
            }
        }
        for (row, col, len) in &snapshot.matches {
            let current = snapshot.current_match == Some((*row, *col, *len));
            overlays.push((cell(*col, *row, *len), if current { snapshot.current_match_color } else { snapshot.match_color }));
        }

        let cursor = snapshot.cursor.filter(|(_, y)| *y < rows).map(|(x, y)| {
            let cell_bounds = cell(x, y, 1);
            let shape = match snapshot.cursor_shape {
                CursorShape::Block => cell_bounds,
                CursorShape::Bar => Bounds::new(cell_bounds.origin, size(px(2.), metrics.line_height)),
                CursorShape::Underline => Bounds::new(
                    point(cell_bounds.origin.x, cell_bounds.origin.y + metrics.line_height - px(2.)),
                    size(metrics.cell_width, px(2.)),
                ),
            };
            (shape, default_fg, snapshot.focused)
        });

        Layout { metrics, hitbox, backgrounds, overlays, batches, cursor, font_size: px(snapshot.font_size) }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        layout: &mut Layout,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.geometry.set(Geometry {
            origin: bounds.origin,
            size: bounds.size,
            cell_width: layout.metrics.cell_width,
            line_height: layout.metrics.line_height,
        });
        window.set_cursor_style(
            if self.snapshot.hovered_link.is_some() { gpui::CursorStyle::PointingHand } else { gpui::CursorStyle::IBeam },
            &layout.hitbox,
        );

        // Committed IME text arrives through this handler (T4), and only
        // while this terminal has the keyboard.
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, self.view.clone()), cx);

        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, color(self.snapshot.bg)));
            for (rect, background) in &layout.backgrounds {
                window.paint_quad(fill(*rect, *background));
            }
            for (rect, overlay) in &layout.overlays {
                window.paint_quad(fill(*rect, *overlay));
            }
            let block_cursor = layout.cursor.filter(|(_, _, focused)| *focused && self.snapshot.cursor_shape == CursorShape::Block);
            if let Some((rect, cursor_color, _)) = block_cursor {
                window.paint_quad(fill(rect, cursor_color));
            }
            for batch in &mut layout.batches {
                let origin = point(
                    bounds.origin.x + layout.metrics.cell_width * batch.col as f32,
                    bounds.origin.y + layout.metrics.line_height * batch.row as f32,
                );
                // The character under a filled block cursor is drawn in the
                // background colour, or it would vanish into the block.
                let under_cursor = block_cursor.is_some()
                    && self.snapshot.cursor.is_some_and(|(x, y)| y == batch.row && x == batch.col && batch.text.chars().count() == 1);
                let mut run = batch.run.clone();
                run.len = batch.text.len();
                if under_cursor {
                    run.color = color(self.snapshot.bg);
                }
                let shaped = window.text_system().shape_line(
                    SharedString::from(std::mem::take(&mut batch.text)),
                    layout.font_size,
                    std::slice::from_ref(&run),
                    Some(layout.metrics.cell_width),
                );
                let _ = shaped.paint(origin, layout.metrics.line_height, TextAlign::Left, None, window, cx);
            }
            match layout.cursor {
                Some((rect, cursor_color, true)) if self.snapshot.cursor_shape != CursorShape::Block => {
                    window.paint_quad(fill(rect, cursor_color));
                }
                // Without the keyboard the cursor is hollow (T13).
                Some((rect, cursor_color, false)) => {
                    window.paint_quad(outline(rect, cursor_color, gpui::BorderStyle::Solid));
                }
                _ => {}
            }
        });
    }
}
