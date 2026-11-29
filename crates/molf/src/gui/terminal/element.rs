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

use std::{
    cell::{Cell as SharedCell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    App, Bounds, Element, ElementId, ElementInputHandler, Entity, FocusHandle, Font, FontStyle, FontWeight,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Point,
    ShapedLine, SharedString, StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window, fill, outline,
    point, px, relative, rgb, size,
};
use molf_client::{
    grid::RowText,
    links::Link,
    search::Match,
    selection::{Selection, Side},
};
use molf_proto::{Cell, CellPixels, Cells, CursorShape, Line, Placement, Span, Theme, attrs};

use super::{
    picture::{self, Layer, Painted, What},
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

    /// Pixels inside the grid, for mouse reporting (T9).
    pub fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        (f32::from(position.x - self.origin.x).max(0.0), f32::from(position.y - self.origin.y).max(0.0))
    }
}

/// Everything a frame needs, taken out of the view before painting so that
/// paint touches no entity (A5). Cheap to build: rows are shared, matches are
/// the view's cached list.
pub struct Snapshot {
    /// From the row at the top edge on, one more than fits.
    pub rows: Vec<Line>,
    /// The part of the top row scrolled past, `0.0..1.0` (T6): everything
    /// is drawn that much higher.
    pub shift: f32,
    /// Where to draw the cursor and how; `None` when there is none to draw.
    pub cursor: Option<(Cell, CursorShape)>,
    /// What the screen's colours are painted as: this window's theme under
    /// the program's own defaults (T11).
    pub colours: Theme,
    /// Absolute row of the first row drawn: selection, matches and the
    /// hovered link are held in absolute rows.
    pub offset: u64,
    pub cols: u16,
    /// The size the view last asked the daemon for, and whether it has asked
    /// at all: the element tells the view only when the panel says otherwise.
    pub grid: (u16, u16),
    /// The cell in device pixels the view last had (D363): `None` before
    /// its first frame.
    pub cell: Option<CellPixels>,
    pub fitted: bool,
    pub selection: Option<Selection>,
    pub matches: Rc<[Match]>,
    pub current_match: Option<Match>,
    /// The link under the pointer while the modifier is held (T8), by
    /// absolute row.
    pub hovered_link: Option<(u64, Link)>,
    /// The picture under the pointer while the modifier is held (D365): a
    /// thin outline around what is drawn of it, as a link has its
    /// underline.
    pub hovered_picture: Option<Placement>,
    pub picture_outline: Hsla,
    pub font_family: SharedString,
    pub font_size: f32,
    /// This tab has the keyboard: a filled cursor. Otherwise a hollow one.
    pub focused: bool,
    /// The cursor in a colour of its own, rather than the text's.
    pub cursor_color: Option<Hsla>,
    pub selection_color: Hsla,
    pub match_color: Hsla,
    pub current_match_color: Hsla,
    /// The marks on the rows held, by absolute row, already in words
    /// (D330): a grey caption on its blank row, in the terminal's face.
    pub marks: Vec<(u64, SharedString)>,
    pub mark_color: Hsla,
    /// The pictures standing on the rows held (T16), in the order to draw
    /// them, by absolute row like everything else here.
    pub pictures: Vec<Painted>,
    /// What stands where a picture is still on its way: a frame, a pale
    /// fill, and a bar for how much of it came — the theme's colours.
    pub picture_frame: Hsla,
    pub picture_fill: Hsla,
    pub picture_bar: Hsla,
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
}

/// One row, laid out and shaped.
struct RowLayout {
    _line: Line,
    backgrounds: Vec<Background>,
    batches: Vec<(u16, ShapedLine)>,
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

/// Backgrounds and text batches of one row, in columns — no pixels and no
/// window, so it is the same for every frame the row is on screen.
fn layout_row(row: &[Span], colours: &Theme, base: &Font) -> (Vec<Background>, Vec<Batch>) {
    let mut backgrounds: Vec<Background> = Vec::new();
    let mut batches: Vec<Batch> = Vec::new();
    let mut open: Option<Batch> = None;
    let mut col = 0u16;
    for span in row {
        let width = span.width();
        if width == 0 {
            continue;
        }
        if let Some(bg) = span.bg.map(|bg| colours.rgb(bg)) {
            // Neighbouring runs of one colour become one rectangle.
            match backgrounds.last_mut() {
                Some(last) if last.color == bg && last.col + last.width == col => last.width += width,
                _ => backgrounds.push(Background { col, width, color: bg }),
            }
        }
        let underlined = span.attrs & attrs::UNDERLINE != 0;
        let struck = span.attrs & attrs::STRIKETHROUGH != 0;
        // Blank runs carry only a background; shaping spaces is work nobody
        // sees, and most of a shell's screen is spaces.
        if !underlined && !struck && span.text.bytes().all(|b| b == b' ') {
            batches.extend(open.take());
            col += width;
            continue;
        }
        let fg = foreground(span, colours);
        let run = TextRun {
            len: span.text.len(),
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
                batch.text.push_str(&span.text);
                match batch.runs.last_mut() {
                    Some(last) if TextRun { len: last.len, ..run.clone() } == *last => last.len += run.len,
                    _ => batch.runs.push(run),
                }
            }
            _ => {
                batches.extend(open.take());
                open = Some(Batch { col, text: span.text.clone(), runs: vec![run], columns });
            }
        }
        col += width;
    }
    batches.extend(open);
    (backgrounds, batches)
}

fn shape(batch: Batch, metrics: Metrics, font_size: Pixels, window: &Window) -> (u16, ShapedLine) {
    let force = batch.columns.map(|columns| metrics.cell_width * columns as f32);
    let shaped = window.text_system().shape_line(SharedString::from(batch.text), font_size, &batch.runs, force);
    (batch.col, shaped)
}

/// A cell in the pixels of the display the window is on (D363): what a
/// program is told a cell measures, and what the daemon sizes a picture by.
/// Whole pixels, as every terminal reports them; the grid itself is laid
/// out in the fractions the font gives.
fn cell_pixels(metrics: Metrics, scale: f32) -> CellPixels {
    let device = |logical: Pixels| (f32::from(logical) * scale).round().clamp(1.0, f32::from(u16::MAX)) as u16;
    CellPixels(device(metrics.cell_width), device(metrics.line_height))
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
    hitbox: Hitbox,
    rows: Vec<(u16, Rc<RowLayout>)>,
    overlays: Vec<(Bounds<Pixels>, Hsla)>,
    cursor: Option<Cursor>,
    /// Drawn over the text: the hovered link's underline.
    underline: Option<Bounds<Pixels>>,
    /// The marks' captions, each at the start of its row.
    captions: Vec<(Point<Pixels>, ShapedLine)>,
}

struct Cursor {
    bounds: Bounds<Pixels>,
    /// The cell's text in the background colour, drawn over a filled block
    /// so that the character stays readable under it.
    glyph: Option<ShapedLine>,
}

/// Where the cells of the picture are drawn: from the panel's origin, the
/// picture shifted up by the fraction of a row scrolled past.
#[derive(Clone, Copy)]
struct Grid {
    origin: Point<Pixels>,
    metrics: Metrics,
    shift: Pixels,
}

impl Grid {
    /// `width` cells from `col` on row `row` of the picture.
    fn cell(&self, col: u16, row: u16, width: u16) -> Bounds<Pixels> {
        let Metrics { cell_width, line_height, .. } = self.metrics;
        Bounds::new(
            point(self.origin.x + cell_width * col as f32, self.origin.y + line_height * row as f32 - self.shift),
            size(cell_width * width as f32, line_height),
        )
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
            let run = TextRun {
                len: content.len(),
                font: font_of(base, span.attrs),
                color: color(snapshot.colours.bg),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            Some(window.text_system().shape_line(
                SharedString::from(content.to_string()),
                px(snapshot.font_size),
                &[run],
                None,
            ))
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
        let cell = cell_pixels(metrics, window.scale_factor());
        if (cols, rows) != snapshot.grid || Some(cell) != snapshot.cell || !snapshot.fitted {
            let view = self.view.clone();
            window.defer(cx, move |_, cx| {
                view.update(cx, |view, cx| view.fit(cols, rows, cell, cx));
            });
        }

        let grid = Grid { origin: bounds.origin, metrics, shift: metrics.line_height * snapshot.shift };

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
                    let (backgrounds, batches) = layout_row(line, &snapshot.colours, &base);
                    let batches = batches.into_iter().map(|batch| shape(batch, metrics, font_size, window)).collect();
                    Rc::new(RowLayout { _line: line.clone(), backgrounds, batches })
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
        let underline = snapshot.hovered_link.as_ref().and_then(|(row, link)| {
            let row = grid.visible(snapshot, *row, drawn)? as u16;
            let under = grid.cell(link.from, row, link.to - link.from + 1);
            Some(Bounds::new(
                point(under.origin.x, under.origin.y + metrics.line_height - px(2.)),
                size(under.size.width, px(1.)),
            ))
        });

        let cursor = snapshot
            .cursor
            .filter(|(at, _)| at.row < drawn)
            .map(|(at, shape)| cursor(snapshot, grid, at, shape, &base, window));
        // On the row itself, which the daemon left blank for it: no band,
        // no frame — a terminal's own grey line (D330).
        let captions = snapshot
            .marks
            .iter()
            .filter_map(|(row, text)| {
                let row = grid.visible(snapshot, *row, drawn)? as u16;
                let run = TextRun {
                    len: text.len(),
                    font: base.clone(),
                    color: snapshot.mark_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                Some((
                    grid.cell(0, row, 1).origin,
                    window.text_system().shape_line(text.clone(), font_size, &[run], None),
                ))
            })
            .collect();
        Layout { metrics, hitbox, rows: laid_out, overlays, cursor, underline, captions }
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
            if self.snapshot.hovered_link.is_some() || self.snapshot.hovered_picture.is_some() {
                gpui_kit::CursorStyle::PointingHand
            } else {
                gpui_kit::CursorStyle::IBeam
            },
            &layout.hitbox,
        );

        // Committed IME text arrives through this handler (T4), and only
        // while this terminal has the keyboard.
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, self.view.clone()), cx);

        let shift = metrics.line_height * self.snapshot.shift;
        let at = |col: u16, row: u16| {
            point(
                bounds.origin.x + metrics.cell_width * col as f32,
                bounds.origin.y + metrics.line_height * row as f32 - shift,
            )
        };
        let fg = color(self.snapshot.colours.fg);
        let snapshot = &self.snapshot;
        // A rectangle of the picture's arithmetic, in the window: from the
        // top of the first row drawn, which is `shift` above the panel.
        let on_screen = |rect: picture::Rect| {
            Bounds::new(
                point(bounds.origin.x + px(rect.x), bounds.origin.y + px(rect.y) - shift),
                size(px(rect.width), px(rect.height)),
            )
        };
        // The pictures of one layer, each where its cells are, and where
        // those were — for what must be drawn over them again.
        let pictures = |layer: Layer, window: &mut Window| -> Vec<Bounds<Pixels>> {
            let cell = (f32::from(metrics.cell_width), f32::from(metrics.line_height));
            let mut drawn = Vec::new();
            for painted in snapshot.pictures.iter().filter(|painted| picture::layer(painted.placement.z) == layer) {
                let place = picture::place(&painted.placement, snapshot.offset, cell);
                let cells = on_screen(place.cells);
                if !cells.intersects(&bounds) {
                    continue;
                }
                match &painted.what {
                    What::Picture(image) => {
                        // The texture: the picture and its edge around it.
                        let texture = image.size(0);
                        let whole = picture::whole(
                            place.shown,
                            painted.placement.source,
                            (texture.width.0.max(0) as u32, texture.height.0.max(0) as u32),
                        );
                        let Some(whole) = whole else { continue };
                        // The part shown is what of the whole picture falls
                        // into the rectangle it is shown in.
                        let outcome = window.paint_image(
                            on_screen(place.shown),
                            on_screen(whole),
                            gpui_kit::Corners::default(),
                            image.clone(),
                            0,
                            false,
                        );
                        if let Err(error) = outcome {
                            tracing::debug!("a picture was not painted: {error}");
                        }
                    }
                    What::Coming(part) => {
                        window.paint_quad(fill(cells, snapshot.picture_fill));
                        window.paint_quad(outline(cells, snapshot.picture_frame, gpui_kit::BorderStyle::Solid));
                        if let Some(part) = part {
                            let height = px(2.).min(cells.size.height);
                            let bar = Bounds::new(
                                point(cells.origin.x, cells.origin.y + cells.size.height - height),
                                size(cells.size.width * part.clamp(0.0, 1.0), height),
                            );
                            window.paint_quad(fill(bar, snapshot.picture_bar));
                        }
                    }
                    What::Unusable => {
                        window.paint_quad(outline(cells, snapshot.picture_frame, gpui_kit::BorderStyle::Solid));
                    }
                }
                drawn.push(cells);
            }
            drawn
        };
        window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, color(self.snapshot.colours.bg)));
            pictures(Layer::BelowBackground, window);
            for (row, laid_out) in &layout.rows {
                for background in &laid_out.backgrounds {
                    let origin = at(background.col, *row);
                    let extent = size(metrics.cell_width * background.width as f32, metrics.line_height);
                    window.paint_quad(fill(Bounds::new(origin, extent), color(background.color)));
                }
            }
            pictures(Layer::BelowText, window);
            for (rect, overlay) in &layout.overlays {
                window.paint_quad(fill(*rect, *overlay));
            }
            for (row, laid_out) in &layout.rows {
                for (col, shaped) in &laid_out.batches {
                    let _ = shaped.paint(at(*col, *row), metrics.line_height, TextAlign::Left, None, window, cx);
                }
            }
            // A picture over the text is over the selection's tint too,
            // which was drawn under the text: the tint goes on again, on
            // the picture alone — a selection is seen on whatever it covers.
            for covered in pictures(Layer::OverText, window) {
                let covered = covered.intersect(&bounds);
                window.with_content_mask(Some(gpui_kit::ContentMask { bounds: covered }), |window| {
                    for (rect, overlay) in &layout.overlays {
                        window.paint_quad(fill(*rect, *overlay));
                    }
                });
            }
            if let Some(underline) = layout.underline {
                window.paint_quad(fill(underline, fg));
            }
            if let Some(placement) = &snapshot.hovered_picture {
                let cell = (f32::from(metrics.cell_width), f32::from(metrics.line_height));
                let shown = on_screen(picture::place(placement, snapshot.offset, cell).shown);
                window.paint_quad(outline(shown, snapshot.picture_outline, gpui_kit::BorderStyle::Solid));
            }
            for (origin, caption) in &layout.captions {
                let _ = caption.paint(*origin, metrics.line_height, TextAlign::Left, None, window, cx);
            }
            let Some(cursor) = &layout.cursor else { return };
            let paint = self.snapshot.cursor_color.unwrap_or(fg);
            if !self.snapshot.focused {
                // Without the keyboard the cursor is hollow (T11).
                window.paint_quad(outline(cursor.bounds, paint, gpui_kit::BorderStyle::Solid));
                return;
            }
            window.paint_quad(fill(cursor.bounds, paint));
            if let Some(glyph) = &cursor.glyph {
                let _ = glyph.paint(cursor.bounds.origin, metrics.line_height, TextAlign::Left, None, window, cx);
            }
        });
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

    /// The cell a program hears of is in the display's pixels: the same
    /// font on a display twice as dense is a cell twice as large.
    #[test]
    fn the_cell_is_told_in_device_pixels() {
        let metrics = Metrics { cell_width: px(7.8), line_height: px(17.) };
        assert_eq!(cell_pixels(metrics, 1.0), CellPixels(8, 17));
        assert_eq!(cell_pixels(metrics, 2.0), CellPixels(16, 34));
        assert_eq!(cell_pixels(metrics, 1.25), CellPixels(10, 21));
        let none = Metrics { cell_width: px(0.), line_height: px(0.) };
        assert_eq!(cell_pixels(none, 1.0), CellPixels(1, 1), "never a zero");
    }

    #[test]
    fn backgrounds_merge_in_whole_columns_and_blanks_are_not_shaped() {
        let base = gpui_kit::font("Lilex");
        let row = [
            span("ab", Some(1), Cells::Narrow),
            span("  ", Some(1), Cells::Narrow),
            span("日本", Some(2), Cells::Wide),
        ];
        let (backgrounds, batches) = layout_row(&row, &THEME, &base);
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
        let (backgrounds, _) = layout_row(&row, &theme, &base);
        let colours: Vec<u32> = backgrounds.iter().map(|b| b.color).collect();
        assert_eq!(colours, vec![0x123456, 0xffffff]);
        let light = Theme { fg: 0x101010, ..theme };
        let (backgrounds, _) = layout_row(&row, &light, &base);
        assert_eq!(backgrounds[1].color, 0x101010, "inverse stands on this theme's text colour");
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
        let (_, batches) = layout_row(&row, &THEME, &base);
        let placed: Vec<(u16, &str, usize)> = batches.iter().map(|b| (b.col, b.text.as_str(), b.runs.len())).collect();
        assert_eq!(placed, vec![(0, "ab", 2), (2, "e\u{301}", 1), (3, "c", 1)]);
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
    }
}
