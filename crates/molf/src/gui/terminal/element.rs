//! The terminal grid as a GPUI `Element` of its own (T1).
//!
//! What it draws is the screen copy: runs of same-coloured cells as text runs,
//! backgrounds as rectangles, the cursor from the delta. There is no parser
//! here and no dirty-row tracking of an engine — what is dirty is what the
//! last delta brought. A tree of `div`s per run was measured at 1.14 s of CPU
//! for output the shell produced in 0.3 s; this paints quads and shaped lines
//! directly.
//!
//! A row is laid out and shaped once and kept while the screen holds the same
//! row: rows are shared allocations ([`Line`]), and one that did not change
//! is the same pointer from one frame to the next, so a frame after one
//! printed line shapes one row, not forty. Everything that moves without the
//! text changing — the cursor, the selection, a hovered link, search marks —
//! is drawn over the rows rather than cut into them, so none of it spoils
//! what is kept.
//!
//! Box drawing, blocks, braille and the Powerline arrows are not shaped:
//! they are pieces of the cell rectangle ([`super::glyphs`], D355), painted
//! on the same device-pixel edges as the backgrounds, so a logo of blocks
//! or a frame of lines joins without seams whatever font the text is in.

use std::{
    borrow::Cow,
    cell::{Cell as SharedCell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    App, Bounds, Element, ElementId, ElementInputHandler, Entity, FocusHandle, Font, FontStyle, FontWeight,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Point,
    ShapedLine, SharedString, StrikethroughStyle, Style, TextAlign, TextRun, TransformationMatrix, UnderlineStyle,
    Window, fill, outline, point, px, relative, rgb, size,
};
use molf_client::{
    grid::RowText,
    links::Found,
    search::Match,
    selection::{Selection, Side},
};
use molf_proto::{Cell, Cells, CursorShape, Line, Span, Theme, attrs};

use super::{
    glyphs::{self, Piece},
    view::TerminalView,
};

/// Line height as a multiple of the font size. The engine thinks in rows, so
/// this is what turns a panel's height into a row count (T3).
const LINE_HEIGHT: f32 = 1.3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub cell_width: Pixels,
    pub line_height: Pixels,
}

/// Where the grid sits in the window and how big a cell is, written during
/// paint and read by mouse handlers: a listener has no bounds of its own.
#[derive(Debug, Clone, Copy, Default)]
pub struct Geometry {
    pub origin: Point<Pixels>,
    pub size: gpui_kit::Size<Pixels>,
    pub cell_width: Pixels,
    pub line_height: Pixels,
}

impl Geometry {
    /// The cell under a window position, clamped to the grid.
    pub fn cell_at(&self, position: Point<Pixels>, cols: u16, rows: u16) -> Cell {
        if self.cell_width <= px(0.) || self.line_height <= px(0.) {
            return Cell::default();
        }
        let x = f32::from(position.x - self.origin.x) / f32::from(self.cell_width);
        let y = f32::from(position.y - self.origin.y) / f32::from(self.line_height);
        let col = (x.max(0.0) as u32).min(cols.saturating_sub(1) as u32) as u16;
        let row = (y.max(0.0) as u32).min(rows.saturating_sub(1) as u32) as u16;
        Cell { col, row }
    }

    /// Which half of its cell a window position is over, for a selection
    /// by cells: left of the grid is the left half of the first column,
    /// right of it the right half of the last.
    pub fn side_at(&self, position: Point<Pixels>, cell: Cell) -> Side {
        if self.cell_width <= px(0.) {
            return Side::Left;
        }
        let x = f32::from(position.x - self.origin.x) / f32::from(self.cell_width);
        if x - cell.col as f32 >= 0.5 { Side::Right } else { Side::Left }
    }

    /// Pixels inside the grid, for mouse reporting (T5).
    pub fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        (f32::from(position.x - self.origin.x).max(0.0), f32::from(position.y - self.origin.y).max(0.0))
    }
}

/// Everything a frame needs, taken out of the view before painting so that
/// paint touches no entity (A7). Cheap to build: rows are shared, matches are
/// the view's cached list.
pub struct Snapshot {
    /// From the row at the top edge on, one more than fits.
    pub rows: Vec<Line>,
    /// The part of the top row scrolled past, `0.0..1.0` (T7): everything
    /// is drawn that much higher.
    pub shift: f32,
    /// Where to draw the cursor and how; `None` when there is none to draw.
    pub cursor: Option<(Cell, CursorShape)>,
    /// What the screen's colours are painted as: this window's theme under
    /// the program's own defaults (T11).
    pub colours: Theme,
    /// The colour the card under the terminal already shows: the theme's
    /// background (D287). A default background of that colour is not
    /// painted, so a translucent window shows through it; one a program set
    /// (OSC 11) is painted at `opacity`.
    pub card: u32,
    pub opacity: f32,
    /// Absolute row of the first row drawn: selection, matches and the
    /// hovered link are held in absolute rows.
    pub offset: u64,
    pub cols: u16,
    /// The size the view last asked the daemon for, and whether it has asked
    /// at all: the element tells the view only when the panel says otherwise.
    pub grid: (u16, u16),
    pub fitted: bool,
    pub selection: Option<Selection>,
    pub matches: Rc<[Match]>,
    pub current_match: Option<Match>,
    /// The link under the pointer while the modifier is held (T8), by
    /// absolute row.
    pub hovered_link: Option<Found>,
    pub font_family: SharedString,
    pub font_size: f32,
    /// This tab has the keyboard: a filled cursor. Otherwise a hollow one.
    pub focused: bool,
    /// The cursor in a colour of its own, rather than the text's.
    pub cursor_color: Option<Hsla>,
    pub selection_color: Hsla,
    pub match_color: Hsla,
    pub current_match_color: Hsla,
}

/// What the element keeps between frames, owned by the view.
#[derive(Default)]
pub struct RowCache {
    /// What every kept row was laid out for: a change of font or of the
    /// colours invalidates all of them — a row names its colours, and the
    /// theme says what they are.
    style: Option<(SharedString, u32, Theme)>,
    metrics: Option<Metrics>,
    /// By the address of the row. The entry holds the row, so the address
    /// cannot be reused by another row while it is here.
    rows: HashMap<usize, Rc<RowLayout>>,
    /// How each drawn character looks in each cell size seen (D355).
    looks: HashMap<LookKey, Look>,
}

/// One row, laid out and shaped.
struct RowLayout {
    _line: Line,
    backgrounds: Vec<Background>,
    batches: Vec<(u16, ShapedLine)>,
    sprites: Vec<Sprite>,
}

/// A character the window draws instead of shaping (D355), in the colour
/// its text has. Pixels come at paint: they depend on where the row is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sprite {
    col: u16,
    /// Columns: two in a run of wide cells.
    width: u16,
    ch: char,
    color: Hsla,
}

/// A stretch of one background colour, in whole columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Background {
    col: u16,
    width: u16,
    color: u32,
}

/// Text that is shaped as one line: runs next to each other whose cells are
/// all one column wide, or all two, or one grapheme cluster.
#[derive(Debug, Clone, PartialEq)]
struct Batch {
    col: u16,
    text: String,
    runs: Vec<TextRun>,
    /// Columns per glyph, which the shaper is told to keep; `None` for a
    /// cluster, which is one cell whatever glyphs it shapes into.
    columns: Option<u16>,
}

fn color(value: u32) -> Hsla {
    rgb(value).into()
}

fn font_of(base: &Font, bits: u8) -> Font {
    Font {
        weight: if bits & attrs::BOLD != 0 { FontWeight::BOLD } else { FontWeight::NORMAL },
        style: if bits & attrs::ITALIC != 0 { FontStyle::Italic } else { FontStyle::Normal },
        ..base.clone()
    }
}

fn foreground(span: &Span, colours: &Theme) -> Hsla {
    let mut fg = color(span.fg.map_or(colours.fg, |fg| colours.rgb(fg)));
    if span.attrs & attrs::FAINT != 0 {
        fg.a *= 0.6;
    }
    fg
}

/// The span's text with every character the window draws itself (D355)
/// taken out into `sprites` and a space left in its place: the columns
/// after it stay where they are, and an underline runs on under it. A
/// cluster stays with the font — a block with a variation selector or a
/// combining mark is no longer just the block.
fn draw_out<'a>(span: &'a Span, col: u16, color: Hsla, sprites: &mut Vec<Sprite>) -> Cow<'a, str> {
    let per = match span.cells {
        Cells::Narrow => 1,
        Cells::Wide => 2,
        Cells::Cluster { .. } => return Cow::Borrowed(&span.text),
    };
    // Most text is ASCII, and none of it is drawn.
    if span.text.is_ascii() || !span.text.chars().any(glyphs::drawn) {
        return Cow::Borrowed(&span.text);
    }
    let mut text = String::with_capacity(span.text.len());
    for (i, ch) in span.text.chars().enumerate() {
        if glyphs::drawn(ch) {
            let at = col.saturating_add((i as u16).saturating_mul(per));
            sprites.push(Sprite { col: at, width: per, ch, color });
            text.push(' ');
        } else {
            text.push(ch);
        }
    }
    Cow::Owned(text)
}

/// Backgrounds, text batches and drawn characters of one row, in columns —
/// no pixels and no window, so it is the same for every frame the row is
/// on screen.
fn layout_row(row: &[Span], colours: &Theme, base: &Font) -> (Vec<Background>, Vec<Batch>, Vec<Sprite>) {
    let mut backgrounds: Vec<Background> = Vec::new();
    let mut batches: Vec<Batch> = Vec::new();
    let mut sprites: Vec<Sprite> = Vec::new();
    let mut open: Option<Batch> = None;
    let mut col = 0u16;
    for span in row {
        let width = span.width();
        if width == 0 {
            continue;
        }
        // The default background stands under every row already: painted
        // again it would be opaque on a translucent window (D287).
        if let Some(bg) = span.bg.map(|bg| colours.rgb(bg)).filter(|bg| *bg != colours.bg) {
            // Neighbouring runs of one colour become one rectangle.
            match backgrounds.last_mut() {
                Some(last) if last.color == bg && last.col + last.width == col => last.width += width,
                _ => backgrounds.push(Background { col, width, color: bg }),
            }
        }
        let fg = foreground(span, colours);
        let text = draw_out(span, col, fg, &mut sprites);
        let underlined = span.attrs & attrs::UNDERLINE != 0;
        let struck = span.attrs & attrs::STRIKETHROUGH != 0;
        // Blank runs carry only a background; shaping spaces is work nobody
        // sees, and most of a shell's screen is spaces — and a logo drawn
        // of blocks is nothing but spaces left to shape.
        if !underlined && !struck && text.bytes().all(|b| b == b' ') {
            batches.extend(open.take());
            col += width;
            continue;
        }
        let run = TextRun {
            len: text.len(),
            font: font_of(base, span.attrs),
            color: fg,
            background_color: None,
            underline: underlined.then_some(UnderlineStyle { thickness: px(1.), color: Some(fg), wavy: false }),
            strikethrough: struck.then_some(StrikethroughStyle { thickness: px(1.), color: Some(fg) }),
        };
        let columns = match span.cells {
            Cells::Narrow => Some(1),
            Cells::Wide => Some(2),
            Cells::Cluster { .. } => None,
        };
        match open.as_mut() {
            Some(batch) if columns.is_some() && batch.columns == columns => {
                batch.text.push_str(&text);
                match batch.runs.last_mut() {
                    Some(last) if TextRun { len: last.len, ..run.clone() } == *last => last.len += run.len,
                    _ => batch.runs.push(run),
                }
            }
            _ => {
                batches.extend(open.take());
                open = Some(Batch { col, text: text.into_owned(), runs: vec![run], columns });
            }
        }
        col += width;
    }
    batches.extend(open);
    (backgrounds, batches, sprites)
}

fn shape(batch: Batch, metrics: Metrics, font_size: Pixels, window: &Window) -> (u16, ShapedLine) {
    let force = batch.columns.map(|columns| metrics.cell_width * columns as f32);
    let shaped = window.text_system().shape_line(SharedString::from(batch.text), font_size, &batch.runs, force);
    (batch.col, shaped)
}

pub fn metrics(window: &Window, family: &SharedString, font_size: f32) -> Metrics {
    let font = gpui_kit::font(family.clone());
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(&font);
    let size = px(font_size);
    // `ch_advance` is the advance of `0`: for a monospace face, the cell.
    let cell_width = text_system.ch_advance(font_id, size).unwrap_or(size * 0.6);
    Metrics { cell_width, line_height: (size * LINE_HEIGHT).round() }
}

/// How thick a light line of the drawn characters is, in device pixels: an
/// eighth of a cell's width, at least one — Alacritty's rule. Ghostty takes
/// the font's underline thickness, which GPUI's text system keeps to itself;
/// for Monaco 12 and Lilex 13 both give 1 px at 1× and 2 px at 2×. One value
/// for the whole grid: cells differ in width by a device pixel, lines must
/// not differ in weight.
fn line_thickness(metrics: Metrics, scale: f32) -> i32 {
    ((f32::from(metrics.cell_width) * scale / 8.0).round() as i32).max(1)
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
    focus: FocusHandle,
    snapshot: Snapshot,
    geometry: Rc<SharedCell<Geometry>>,
    cache: Rc<RefCell<RowCache>>,
}

impl TerminalElement {
    pub fn new(
        view: Entity<TerminalView>,
        focus: FocusHandle,
        snapshot: Snapshot,
        geometry: Rc<SharedCell<Geometry>>,
        cache: Rc<RefCell<RowCache>>,
    ) -> Self {
        Self { view, focus, snapshot, geometry, cache }
    }
}

impl IntoElement for TerminalElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

pub struct Layout {
    metrics: Metrics,
    grid: Grid,
    /// Light line thickness of the drawn characters, device pixels.
    light: i32,
    hitbox: Hitbox,
    rows: Vec<(u16, Rc<RowLayout>)>,
    overlays: Vec<(Bounds<Pixels>, Hsla)>,
    cursor: Option<Cursor>,
    /// Drawn over the text: the hovered link's underline, a piece per row.
    underline: Vec<Bounds<Pixels>>,
}

struct Cursor {
    bounds: Bounds<Pixels>,
    /// What stands in the cell, in the background colour, drawn over a
    /// filled block so that the character stays readable under it.
    glyph: Option<CursorGlyph>,
}

enum CursorGlyph {
    /// Boxed: a shaped line is many times the size of the other variant.
    Text(Box<ShapedLine>),
    /// A character the window draws (D355), with the cells it covers.
    Drawn { ch: char, col: u16, row: u16, width: u16 },
}

/// Where the cells of the picture are drawn: from the panel's origin, the
/// picture shifted up by the fraction of a row scrolled past.
#[derive(Debug, Clone, Copy)]
struct Grid {
    origin: Point<Pixels>,
    metrics: Metrics,
    shift: Pixels,
    /// Device pixels to a logical one: the window's scale factor.
    scale: f32,
}

impl Grid {
    /// The device pixel column the left edge of column `col` is on. Every
    /// edge a cell is painted with comes from here or from [`Self::y_edge`]
    /// — backgrounds, marks, the cursor, drawn characters — so neighbours
    /// share one edge exactly, and nothing between them is left unlit or lit
    /// twice at any zoom, display scale or fraction of a row scrolled (D355).
    /// The cell is a fractional advance wide, so columns differ by a device
    /// pixel; the text is placed by the advance, unrounded.
    fn x_edge(&self, col: u32) -> i32 {
        let x = f32::from(self.origin.x) + f32::from(self.metrics.cell_width) * col as f32;
        (x * self.scale).round() as i32
    }

    fn y_edge(&self, row: u32) -> i32 {
        let y = f32::from(self.origin.y) + f32::from(self.metrics.line_height) * row as f32 - f32::from(self.shift);
        (y * self.scale).round() as i32
    }

    /// `width` cells from `col` on row `row`, in device pixels: left, top,
    /// right, bottom.
    fn device_cell(&self, col: u16, row: u16, width: u16) -> (i32, i32, i32, i32) {
        let (col, row) = (col as u32, row as u32);
        (self.x_edge(col), self.y_edge(row), self.x_edge(col + width as u32), self.y_edge(row + 1))
    }

    /// A device position as GPUI takes it. GPUI snaps every quad edge to
    /// the device grid itself (`round_to_device_pixel` in `paint_quad`),
    /// and `k / scale` comes back from that as exactly `k`.
    fn logical(&self, x: f32, y: f32) -> Point<Pixels> {
        point(px(x / self.scale), px(y / self.scale))
    }

    /// `width` cells from `col` on row `row` of the picture.
    fn cell(&self, col: u16, row: u16, width: u16) -> Bounds<Pixels> {
        let (x0, y0, x1, y1) = self.device_cell(col, row, width);
        Bounds::from_corners(self.logical(x0 as f32, y0 as f32), self.logical(x1 as f32, y1 as f32))
    }

    /// The picture's row of an absolute row, when it is among the `drawn`.
    fn visible(&self, snapshot: &Snapshot, absolute: u64, drawn: u16) -> Option<u64> {
        absolute.checked_sub(snapshot.offset).filter(|&row| row < drawn.min(snapshot.rows.len() as u16) as u64)
    }
}

/// The selection and the search's matches, as tinted cells.
fn overlays(snapshot: &Snapshot, grid: Grid, drawn: u16, width: u16) -> Vec<(Bounds<Pixels>, Hsla)> {
    let mut overlays = Vec::new();
    if let Some(selection) = &snapshot.selection {
        for row in 0..drawn.min(snapshot.rows.len() as u16) {
            if let Some((from, to)) = selection.columns_on(snapshot.offset + row as u64, width) {
                overlays.push((grid.cell(from, row, to - from + 1), snapshot.selection_color));
            }
        }
    }
    let mut mark = |found: &Match, color: Hsla| {
        // A match that runs over a soft wrap goes on at column zero of
        // the next row.
        let (mut row, mut col, mut left) = (found.row, found.col, found.len);
        while left > 0 && col < width {
            let take = left.min(width - col);
            if let Some(on_screen) = grid.visible(snapshot, row, drawn) {
                overlays.push((grid.cell(col, on_screen as u16, take), color));
            }
            left -= take;
            row += 1;
            col = 0;
        }
    };
    for found in snapshot.matches.iter().filter(|m| Some(**m) != snapshot.current_match) {
        mark(found, snapshot.match_color);
    }
    if let Some(current) = &snapshot.current_match {
        mark(current, snapshot.current_match_color);
    }
    overlays
}

/// The cursor at `at` in `shape`; a block carries the cell's text in the
/// background colour.
fn cursor(snapshot: &Snapshot, grid: Grid, at: Cell, shape: CursorShape, base: &Font, window: &mut Window) -> Cursor {
    let line = snapshot.rows.get(at.row as usize);
    let text = line.map(|line| RowText::new(line));
    let index = text.as_ref().and_then(|text| text.index_at_col(at.col));
    // The whole cell under it: a cursor on the second column of a wide
    // character covers the character, not the column after it.
    let (col, wide) =
        index.and_then(|i| text.as_ref().map(|t| (t.cells[i].col, t.cells[i].width))).unwrap_or((at.col, 1));
    let cell_bounds = grid.cell(col, at.row, wide);
    let bounds = match shape {
        CursorShape::Block => cell_bounds,
        CursorShape::Bar => Bounds::new(cell_bounds.origin, size(px(2.), grid.metrics.line_height)),
        CursorShape::Underline => Bounds::new(
            point(cell_bounds.origin.x, cell_bounds.origin.y + grid.metrics.line_height - px(2.)),
            size(cell_bounds.size.width, px(2.)),
        ),
    };
    // The whole cell's text, a cluster with its marks included: the
    // cell is what the block covers.
    let glyph = (shape == CursorShape::Block && snapshot.focused)
        .then(|| {
            let (text, index, line) = (text?, index?, line?);
            let content = text.cell_text(index);
            if content.trim().is_empty() {
                return None;
            }
            let span = &line[text.cells[index].span];
            let mut chars = content.chars();
            if let (Some(ch), None) = (chars.next(), chars.next())
                && glyphs::drawn(ch)
                && matches!(span.cells, Cells::Narrow | Cells::Wide)
            {
                return Some(CursorGlyph::Drawn { ch, col, row: at.row, width: wide });
            }
            let run = TextRun {
                len: content.len(),
                font: font_of(base, span.attrs),
                color: color(snapshot.colours.bg),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            Some(CursorGlyph::Text(Box::new(window.text_system().shape_line(
                SharedString::from(content.to_string()),
                px(snapshot.font_size),
                &[run],
                None,
            ))))
        })
        .flatten();
    Cursor { bounds, glyph }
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
        let mut cache = self.cache.borrow_mut();
        let style = (snapshot.font_family.clone(), snapshot.font_size.to_bits(), snapshot.colours);
        if cache.style.as_ref() != Some(&style) {
            cache.rows.clear();
            cache.metrics = Some(metrics(window, &snapshot.font_family, snapshot.font_size));
            cache.style = Some(style);
        }
        let metrics = cache.metrics.expect("set above");
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        // The size of the panel decides the size of the grid (T3). Told to the
        // view after this frame, and only when it differs: nothing is updated
        // from inside a paint pass, and a frame that changes nothing must not
        // schedule another.
        let cols = (f32::from(bounds.size.width) / f32::from(metrics.cell_width)).floor().max(2.0) as u16;
        let rows = (f32::from(bounds.size.height) / f32::from(metrics.line_height)).floor().max(1.0) as u16;
        if (cols, rows) != snapshot.grid || !snapshot.fitted {
            let view = self.view.clone();
            window.defer(cx, move |_, cx| {
                view.update(cx, |view, cx| view.fit(cols, rows, cx));
            });
        }

        let scale = window.scale_factor();
        let grid = Grid { origin: bounds.origin, metrics, shift: metrics.line_height * snapshot.shift, scale };
        let light = line_thickness(metrics, scale);

        // A frame that arrived with another geometry than the panel has is
        // drawn as it came: what does not fit is clipped, what is missing is
        // background (T3).
        let base = gpui_kit::font(snapshot.font_family.clone());
        let font_size = px(snapshot.font_size);
        let mut kept: HashMap<usize, Rc<RowLayout>> = HashMap::with_capacity(snapshot.rows.len());
        let mut laid_out = Vec::with_capacity(snapshot.rows.len());
        // A row more than fits: shifted by a fraction, the picture shows
        // part of it at the bottom.
        let drawn = rows + 1;
        for (index, line) in snapshot.rows.iter().enumerate().take(drawn as usize) {
            let key = Arc::as_ptr(line) as *const Span as usize;
            let layout = match kept.get(&key).cloned().or_else(|| cache.rows.remove(&key)) {
                Some(layout) => layout,
                None => {
                    let (backgrounds, batches, sprites) = layout_row(line, &snapshot.colours, &base);
                    let batches = batches.into_iter().map(|batch| shape(batch, metrics, font_size, window)).collect();
                    Rc::new(RowLayout { _line: line.clone(), backgrounds, batches, sprites })
                }
            };
            kept.insert(key, layout.clone());
            laid_out.push((index as u16, layout));
        }
        // What is not on screen now goes: a row scrolled away comes back as
        // the same allocation only if the window kept it, and it does not.
        cache.rows = kept;

        // Selection and search marks go over the backgrounds, under the text.
        let width = snapshot.cols.max(cols);
        let overlays = overlays(snapshot, grid, drawn, width);
        // A link wrapped over rows is underlined on each of them.
        let pieces = snapshot.hovered_link.as_ref().map_or(&[][..], |found| &found.pieces[..]);
        let underline = pieces
            .iter()
            .filter_map(|piece| {
                let row = grid.visible(snapshot, piece.row, drawn)? as u16;
                let under = grid.cell(piece.from, row, piece.to - piece.from + 1);
                Some(Bounds::new(
                    point(under.origin.x, under.origin.y + metrics.line_height - px(2.)),
                    size(under.size.width, px(1.)),
                ))
            })
            .collect();

        let cursor = snapshot
            .cursor
            .filter(|(at, _)| at.row < drawn)
            .map(|(at, shape)| cursor(snapshot, grid, at, shape, &base, window));
        Layout { metrics, grid, light, hitbox, rows: laid_out, overlays, cursor, underline }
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
        let metrics = layout.metrics;
        self.geometry.set(Geometry {
            origin: bounds.origin,
            size: bounds.size,
            cell_width: metrics.cell_width,
            line_height: metrics.line_height,
        });
        window.set_cursor_style(
            if self.snapshot.hovered_link.is_some() {
                gpui_kit::CursorStyle::PointingHand
            } else {
                gpui_kit::CursorStyle::IBeam
            },
            &layout.hitbox,
        );

        // Committed IME text arrives through this handler (T4), and only
        // while this terminal has the keyboard.
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, self.view.clone()), cx);

        let (grid, light) = (layout.grid, layout.light);
        // Text goes where the advance puts it, unrounded; GPUI places glyphs
        // on subpixels. Edges of cells are the grid's.
        let at = |col: u16, row: u16| {
            point(
                bounds.origin.x + metrics.cell_width * col as f32,
                bounds.origin.y + metrics.line_height * row as f32 - grid.shift,
            )
        };
        let fg = color(self.snapshot.colours.fg);
        let mut cache = self.cache.borrow_mut();
        let mut drawer = Drawer { grid, light, looks: &mut cache.looks, run: None };
        window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
            if self.snapshot.colours.bg != self.snapshot.card {
                window.paint_quad(fill(bounds, color(self.snapshot.colours.bg).opacity(self.snapshot.opacity)));
            }
            for (row, laid_out) in &layout.rows {
                for background in &laid_out.backgrounds {
                    let cells = grid.cell(background.col, *row, background.width);
                    window.paint_quad(fill(cells, color(background.color)));
                }
            }
            for (rect, overlay) in &layout.overlays {
                window.paint_quad(fill(*rect, *overlay));
            }
            // Drawn characters are text: over the marks, as a shaped `█`
            // would be.
            for (row, laid_out) in &layout.rows {
                for sprite in &laid_out.sprites {
                    drawer.draw(window, cx, (sprite.col, *row, sprite.width), sprite.ch, sprite.color);
                }
                drawer.finish(window);
            }
            for (row, laid_out) in &layout.rows {
                for (col, shaped) in &laid_out.batches {
                    let _ = shaped.paint(at(*col, *row), metrics.line_height, TextAlign::Left, None, window, cx);
                }
            }
            for underline in &layout.underline {
                window.paint_quad(fill(*underline, fg));
            }
            let Some(cursor) = &layout.cursor else { return };
            let paint = self.snapshot.cursor_color.unwrap_or(fg);
            if !self.snapshot.focused {
                // Without the keyboard the cursor is hollow (T13).
                window.paint_quad(outline(cursor.bounds, paint, gpui_kit::BorderStyle::Solid));
                return;
            }
            window.paint_quad(fill(cursor.bounds, paint));
            match &cursor.glyph {
                Some(CursorGlyph::Text(glyph)) => {
                    let _ = glyph.paint(cursor.bounds.origin, metrics.line_height, TextAlign::Left, None, window, cx);
                }
                Some(CursorGlyph::Drawn { ch, col, row, width }) => {
                    let under = color(self.snapshot.colours.bg);
                    drawer.draw(window, cx, (*col, *row, *width), *ch, under);
                    drawer.finish(window);
                }
                None => {}
            }
        });
    }
}

/// A drawn character in a cell of `w` × `h` device pixels with light lines
/// `light` thick: what its [`Look`] is kept by.
type LookKey = (char, i32, i32, i32);

/// More looks than any screen holds — a few characters in two or three cell
/// sizes. Past it the kept looks are dropped and made again: zoom after zoom
/// must not grow them for ever.
const LOOKS: usize = 4096;

/// How a drawn character is painted in a cell of one size, worked out once.
/// Every GPUI primitive costs about a microsecond a frame (measured: a
/// screen of `⣿` as eight quads a cell took 25 ms a frame, text 4.9), so a
/// character is one primitive: a lone rectangle a quad, anything else one
/// sprite GPUI rasterises from SVG into its atlas once — a glyph of our own,
/// as Ghostty's sprite face is.
#[derive(Debug)]
enum Look {
    Nothing,
    Rect {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        alpha: f32,
    },
    /// `key` names the atlas tile; GPUI keeps it by name and size.
    Sprite {
        key: SharedString,
        svg: Arc<[u8]>,
    },
}

fn look((ch, w, h, light): LookKey) -> Look {
    let mut pieces = Vec::new();
    glyphs::draw(ch, w, h, light, &mut pieces);
    match pieces[..] {
        [] => Look::Nothing,
        [Piece::Rect { x0, y0, x1, y1, alpha }] => Look::Rect { x0, y0, x1, y1, alpha },
        _ => Look::Sprite {
            key: format!("molf/drawn/{:x}/{w}x{h}/{light}", ch as u32).into(),
            svg: glyphs::svg(&pieces, w, h).into_bytes().into(),
        },
    }
}

/// Paints drawn characters left to right along a row. A rectangle that
/// starts where the last one ended, as high and in its colour, extends it:
/// a run of `─` or `█` is one quad.
struct Drawer<'a> {
    grid: Grid,
    light: i32,
    looks: &'a mut HashMap<LookKey, Look>,
    run: Option<(i32, i32, i32, i32, Hsla)>,
}

impl Drawer<'_> {
    /// `ch` over `width` cells from `col` on `row`, on the cells' own device
    /// edges.
    fn draw(&mut self, window: &mut Window, cx: &App, (col, row, width): (u16, u16, u16), ch: char, color: Hsla) {
        let (x0, y0, x1, y1) = self.grid.device_cell(col, row, width);
        if self.looks.len() >= LOOKS {
            self.looks.clear();
        }
        let key = (ch, x1 - x0, y1 - y0, self.light);
        match self.looks.entry(key).or_insert_with(|| look(key)) {
            Look::Nothing => {}
            Look::Rect { x0: left, y0: top, x1: right, y1: bottom, alpha } => {
                let rect = (x0 + *left, y0 + *top, x0 + *right, y0 + *bottom, color.opacity(*alpha));
                match &mut self.run {
                    Some(run) if run.2 == rect.0 && (run.1, run.3, run.4) == (rect.1, rect.3, rect.4) => run.2 = rect.2,
                    _ => Self::quad(window, &self.grid, self.run.replace(rect)),
                }
            }
            Look::Sprite { key, svg } => {
                let cell = Bounds::from_corners(
                    self.grid.logical(x0 as f32, y0 as f32),
                    self.grid.logical(x1 as f32, y1 as f32),
                );
                let unit = TransformationMatrix::unit();
                if let Err(error) = window.paint_svg(cell, key.clone(), Some(svg), unit, color, cx) {
                    tracing::debug!("drawn character {ch:?} not rasterised: {error}");
                }
            }
        }
    }

    /// Paints the run in hand: at the end of a row, before another one.
    fn finish(&mut self, window: &mut Window) {
        Self::quad(window, &self.grid, self.run.take());
    }

    fn quad(window: &mut Window, grid: &Grid, rect: Option<(i32, i32, i32, i32, Hsla)>) {
        if let Some((x0, y0, x1, y1, color)) = rect {
            let bounds = Bounds::from_corners(grid.logical(x0 as f32, y0 as f32), grid.logical(x1 as f32, y1 as f32));
            window.paint_quad(fill(bounds, color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::Colour;

    const THEME: Theme = Theme { fg: 0xffffff, bg: 0, ansi: [0x30; 16] };

    fn span(text: &str, bg: Option<u32>, cells: Cells) -> Span {
        Span { text: text.into(), bg: bg.map(Colour::Rgb), cells, ..Span::default() }
    }

    #[test]
    fn backgrounds_merge_in_whole_columns_and_blanks_are_not_shaped() {
        let base = gpui_kit::font("Lilex");
        let row = [
            span("ab", Some(1), Cells::Narrow),
            span("  ", Some(1), Cells::Narrow),
            span("日本", Some(2), Cells::Wide),
        ];
        let (backgrounds, batches, _) = layout_row(&row, &THEME, &base);
        assert_eq!(
            backgrounds,
            vec![Background { col: 0, width: 4, color: 1 }, Background { col: 4, width: 4, color: 2 }]
        );
        let placed: Vec<(u16, &str, Option<u16>)> =
            batches.iter().map(|b| (b.col, b.text.as_str(), b.columns)).collect();
        assert_eq!(placed, vec![(0, "ab", Some(1)), (4, "日本", Some(2))], "a run of wide text is one line to shape");
    }

    /// A row names its colours; this window's theme says what they are
    /// (T11), and the same row is painted otherwise under another.
    #[test]
    fn named_colours_are_painted_in_the_windows_theme() {
        let base = gpui_kit::font("Lilex");
        let row = [
            Span { text: "a".into(), bg: Some(Colour::Ansi(3)), ..Span::default() },
            Span { text: "b".into(), bg: Some(Colour::Foreground), ..Span::default() },
        ];
        let mut theme = THEME;
        theme.ansi[3] = 0x123456;
        let (backgrounds, _, _) = layout_row(&row, &theme, &base);
        let colours: Vec<u32> = backgrounds.iter().map(|b| b.color).collect();
        assert_eq!(colours, vec![0x123456, 0xffffff]);
        let light = Theme { fg: 0x101010, ..theme };
        let (backgrounds, _, _) = layout_row(&row, &light, &base);
        assert_eq!(backgrounds[1].color, 0x101010, "inverse stands on this theme's text colour");
    }

    /// D287: the default background is the card's, under every row; a cell
    /// of that colour, named or not, is not painted again, so it stays as
    /// see-through as the window. Any other colour is painted.
    #[test]
    fn the_default_background_is_left_to_the_card() {
        let base = gpui_kit::font("Lilex");
        let row = [
            Span { text: "a".into(), bg: Some(Colour::Background), ..Span::default() },
            Span { text: "b".into(), bg: Some(Colour::Rgb(THEME.bg)), ..Span::default() },
            Span { text: "c".into(), bg: Some(Colour::Ansi(0)), ..Span::default() },
            Span { text: "d".into(), bg: None, ..Span::default() },
        ];
        let (backgrounds, _, _) = layout_row(&row, &THEME, &base);
        assert_eq!(backgrounds, vec![Background { col: 2, width: 1, color: 0x30 }]);
    }

    #[test]
    fn runs_of_one_width_share_a_batch_and_a_cluster_has_its_own() {
        let base = gpui_kit::font("Lilex");
        let bold = Span { text: "b".into(), attrs: attrs::BOLD, ..Span::default() };
        let row = [
            span("a", None, Cells::Narrow),
            bold,
            span("e\u{301}", None, Cells::Cluster { wide: false }),
            span("c", None, Cells::Narrow),
        ];
        let (_, batches, _) = layout_row(&row, &THEME, &base);
        let placed: Vec<(u16, &str, usize)> = batches.iter().map(|b| (b.col, b.text.as_str(), b.runs.len())).collect();
        assert_eq!(placed, vec![(0, "ab", 2), (2, "e\u{301}", 1), (3, "c", 1)]);
    }

    fn drawn(sprites: &[Sprite]) -> Vec<(u16, u16, char)> {
        sprites.iter().map(|s| (s.col, s.width, s.ch)).collect()
    }

    /// D355: Claude Code's logo is drawn, not shaped — nothing of it is left
    /// for the font, so a fallback face's metrics cannot open gaps in it.
    #[test]
    fn pseudographics_are_drawn_and_leave_spaces_behind() {
        let base = gpui_kit::font("Lilex");
        let (_, batches, sprites) = layout_row(&[span("▐▛███▜▌", None, Cells::Narrow)], &THEME, &base);
        assert!(batches.is_empty(), "a logo of blocks leaves nothing to shape: {batches:?}");
        let cols: Vec<u16> = sprites.iter().map(|s| s.col).collect();
        assert_eq!(cols, (0..7).collect::<Vec<_>>());
        assert_eq!(sprites[1].ch, '▛');

        // Text around a frame keeps its columns: the frame becomes spaces.
        let (_, batches, sprites) = layout_row(&[span("│ab│", None, Cells::Narrow)], &THEME, &base);
        let placed: Vec<(u16, &str)> = batches.iter().map(|b| (b.col, b.text.as_str())).collect();
        assert_eq!(placed, vec![(0, " ab ")]);
        assert_eq!(batches[0].runs[0].len, 4, "the run measures the text it is shaped with");
        assert_eq!(drawn(&sprites), vec![(0, 1, '│'), (3, 1, '│')]);

        // An underline runs on under drawn blocks.
        let underlined = Span { text: "███".into(), attrs: attrs::UNDERLINE, ..Span::default() };
        let (_, batches, sprites) = layout_row(&[underlined], &THEME, &base);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].text, "   ");
        assert_eq!(sprites.len(), 3);

        // Wide cells: a sprite covers both columns.
        let (_, batches, sprites) = layout_row(&[span("██", None, Cells::Wide)], &THEME, &base);
        assert!(batches.is_empty());
        assert_eq!(drawn(&sprites), vec![(0, 2, '█'), (2, 2, '█')]);

        // A block with a variation selector is a cluster: the font's.
        let (_, batches, sprites) =
            layout_row(&[span("█\u{FE0F}", None, Cells::Cluster { wide: false })], &THEME, &base);
        assert!(sprites.is_empty());
        assert_eq!(batches[0].text, "█\u{FE0F}");

        // A sprite after other spans starts where they end.
        let row = [span("ab", None, Cells::Narrow), span("日", None, Cells::Wide), span("x╭", None, Cells::Narrow)];
        let (_, _, sprites) = layout_row(&row, &THEME, &base);
        assert_eq!(drawn(&sprites), vec![(5, 1, '╭')]);
    }

    #[test]
    fn a_drawn_character_takes_its_texts_colour() {
        let base = gpui_kit::font("Lilex");
        let faint =
            Span { text: "█".into(), fg: Some(Colour::Rgb(0x123456)), attrs: attrs::FAINT, ..Span::default() };
        let (_, _, sprites) = layout_row(&[faint], &THEME, &base);
        let expected: Hsla = rgb(0x123456).into();
        assert_eq!(sprites[0].color, expected.opacity(0.6), "faint is faint here too");
        let bold = Span { text: "─".into(), attrs: attrs::BOLD, ..Span::default() };
        let (_, _, sprites) = layout_row(&[bold], &THEME, &base);
        assert_eq!(sprites[0].color, color(THEME.fg));
    }

    /// GPUI's own rounding of a quad edge: half toward zero
    /// (`round_to_device_pixel`, private to it).
    fn gpui_snap(logical: f32, scale: f32) -> f32 {
        let value = logical * scale;
        (value.abs() - 0.5).ceil().copysign(value)
    }

    /// D355's "no seams" rests on this: a cell's edges are device pixels
    /// `k`, handed to GPUI as `k / scale`, and GPUI's own snapping gives `k`
    /// back — also for a right edge it computes as origin plus size.
    #[test]
    fn device_edges_survive_gpuis_snapping() {
        for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            for k in 0..20_000 {
                let logical = k as f32 / scale;
                assert_eq!(gpui_snap(logical, scale) as i32, k, "{k} at {scale}×");
                let from = (k / 3) as f32 / scale;
                let right = from + (logical - from);
                assert_eq!(gpui_snap(right, scale) as i32, k, "right edge {k} at {scale}×");
            }
        }
    }

    #[test]
    fn neighbouring_cells_share_their_edges() {
        let metrics = Metrics { cell_width: px(7.2246), line_height: px(16.) };
        for scale in [1.0f32, 1.25, 1.5, 2.0, 3.0] {
            let grid = Grid { origin: point(px(203.37), px(51.6)), metrics, shift: px(0.37 * 16.), scale };
            for row in 0..40u16 {
                for col in 0..120u16 {
                    let here = grid.device_cell(col, row, 1);
                    let right = grid.device_cell(col + 1, row, 1);
                    let below = grid.device_cell(col, row + 1, 1);
                    assert!(here.0 < here.2 && here.1 < here.3, "{here:?} at {scale}×");
                    assert_eq!(here.2, right.0);
                    assert_eq!(here.3, below.1);
                    let wide = grid.device_cell(col, row, 2);
                    assert_eq!((wide.0, wide.2), (here.0, right.2), "a wide cell is its two columns");
                    // What GPUI paints for `grid.cell` is exactly the device cell.
                    let bounds = grid.cell(col, row, 1);
                    let snapped = (
                        gpui_snap(f32::from(bounds.left()), scale) as i32,
                        gpui_snap(f32::from(bounds.top()), scale) as i32,
                        gpui_snap(f32::from(bounds.right()), scale) as i32,
                        gpui_snap(f32::from(bounds.bottom()), scale) as i32,
                    );
                    assert_eq!(snapped, here, "col {col} row {row} at {scale}×");
                }
            }
        }
    }

    #[test]
    fn line_thickness_follows_the_cell_in_device_pixels() {
        let monaco = Metrics { cell_width: px(7.2246), line_height: px(16.) };
        assert_eq!(line_thickness(monaco, 1.0), 1);
        assert_eq!(line_thickness(monaco, 2.0), 2);
        let lilex = Metrics { cell_width: px(7.8), line_height: px(17.) };
        assert_eq!(line_thickness(lilex, 2.0), 2);
        let tiny = Metrics { cell_width: px(3.0), line_height: px(6.) };
        assert_eq!(line_thickness(tiny, 1.0), 1, "never under a pixel");
        let big = Metrics { cell_width: px(10.8), line_height: px(23.) };
        assert_eq!(line_thickness(big, 2.0), 3);
    }

    /// A6 asks for a 120×40 frame in 2 ms on the GPUI thread. Shaping needs a
    /// window and is not measured here; this is everything else a frame of
    /// changed rows costs, and a frame of kept rows costs nothing of it.
    /// `cargo test -p molf --release -- --ignored --nocapture bench_layout`
    #[test]
    #[ignore]
    fn bench_layout_of_a_busy_screen() {
        let base = gpui_kit::font("Lilex");
        let rows: Vec<Vec<Span>> = (0..40)
            .map(|n| {
                (0..12)
                    .map(|w| Span {
                        text: format!("w{n:05}x{w:03} "),
                        fg: Some(Colour::Ansi(w as u8)),
                        bg: (w % 3 == 0).then_some(Colour::Ansi(7)),
                        ..Span::default()
                    })
                    .collect()
            })
            .collect();
        let runs = 500;
        let started = std::time::Instant::now();
        for _ in 0..runs {
            for row in &rows {
                std::hint::black_box(layout_row(row, &THEME, &base));
            }
        }
        eprintln!("layout of 40 changed rows of 120 columns: {:?}", started.elapsed() / runs);

        // A screen of frames: a TUI's boxes, every row of them drawn.
        let frame: Vec<Vec<Span>> = (0..40)
            .map(|n| {
                (0..6)
                    .map(|w| Span {
                        text: format!("│ {n:03} ─┼─ {w} ╭──╮ ┄┄ ░▒▓ │ ab "),
                        fg: Some(Colour::Ansi(w as u8)),
                        ..Span::default()
                    })
                    .collect()
            })
            .collect();
        let started = std::time::Instant::now();
        for _ in 0..runs {
            for row in &frame {
                std::hint::black_box(layout_row(row, &THEME, &base));
            }
        }
        eprintln!("layout of 40 changed rows of box drawing: {:?}", started.elapsed() / runs);
    }

    /// What a screen of drawn characters costs before GPUI sees it: 120×40
    /// of `⣿`, the worst a braille graph (btop) can do — its pieces once
    /// (a look per cell size), then a frame of looking them up.
    /// `cargo test -p molf --release -- --ignored --nocapture bench_looks`
    #[test]
    #[ignore]
    fn bench_looks_of_a_braille_screen() {
        let metrics = Metrics { cell_width: px(7.2246), line_height: px(16.) };
        let grid = Grid { origin: point(px(203.37), px(51.6)), metrics, shift: px(0.), scale: 2.0 };
        let light = line_thickness(metrics, 2.0);
        let mut looks: HashMap<LookKey, Look> = HashMap::new();
        let frame = |looks: &mut HashMap<LookKey, Look>| {
            let mut sprites = 0;
            for row in 0..40 {
                for col in 0..120 {
                    let (x0, y0, x1, y1) = grid.device_cell(col, row, 1);
                    let key = ('⣿', x1 - x0, y1 - y0, light);
                    if let Look::Sprite { .. } = looks.entry(key).or_insert_with(|| look(key)) {
                        sprites += 1;
                    }
                }
            }
            sprites
        };
        let started = std::time::Instant::now();
        let sprites = frame(&mut looks);
        eprintln!("looks of 120×40 ⣿, first frame: {:?}, {} looks, {sprites} sprites", started.elapsed(), looks.len());
        let runs = 200;
        let started = std::time::Instant::now();
        for _ in 0..runs {
            std::hint::black_box(frame(&mut looks));
        }
        eprintln!("looks of 120×40 ⣿, a frame after: {:?}", started.elapsed() / runs);
    }
}
