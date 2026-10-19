//! Links on a copy of the screen (T8): OSC 8 addresses the engine put into
//! the spans, URLs recognised in the text itself, and — since D449 — the
//! path of a Markdown file, which a window shows rather than hands to the
//! system. Other paths and line numbers are not links.
//!
//! What may be opened is decided here, once, for both kinds of address. A
//! program chooses an OSC 8 address freely and shows whatever text it likes
//! over it, and the system handler behind "open" starts whatever is
//! registered for a scheme — so only the schemes a person expects a
//! terminal to open are links at all: the web, mail, and files on this
//! machine. Anything else (`javascript:`, `ssh:`, an editor's or a game
//! launcher's own scheme) is drawn as the plain text it covers, and a click
//! on it does nothing.
//!
//! An address longer than a row goes on to the next one, and the copy of a
//! screen does not know which rows the engine wrapped: [`found_at`] reads
//! text that reaches the right edge as going on at the left edge of the
//! row below, and an OSC 8 address, which a program repeats on every row it
//! writes it over, as one wherever its rows are. A program that wraps its
//! own text — Claude Code does, inside its margins, with an indent on the
//! next row — breaks a plain address too: one that runs up to its margin
//! goes on after the indent below, if what stands there reads as the rest
//! of an address ([`RunsOn::Indented`]).

use super::grid::{Cluster, RowText};
use molf_proto::{Pos, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Columns, inclusive.
    pub from: u16,
    pub to: u16,
    pub url: String,
}

impl Link {
    fn covers(&self, col: u16) -> bool {
        self.from <= col && col <= self.to
    }
}

/// What a click with the modifier follows (T8, D449).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An address for the system to open, one [`may_open`] lets through.
    Url(String),
    /// A Markdown file, by the path the text gives — relative, absolute or
    /// `~/…`, a `:line` after it left off. Whether it exists, and where, is
    /// for the session's host to say: the text is only a guess.
    Markdown(String),
}

/// The part of one row a [`Found`] covers: columns, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// Absolute, the row space of the scrollbar.
    pub row: u64,
    pub from: u16,
    pub to: u16,
}

/// What is under a cell, and every cell it covers: one piece per row, in
/// reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub target: Target,
    pub pieces: Vec<Piece>,
}

impl Found {
    /// The first row it covers and the last.
    pub fn rows(&self) -> (u64, u64) {
        let row = |piece: Option<&Piece>| piece.map_or(0, |piece| piece.row);
        (row(self.pieces.first()), row(self.pieces.last()))
    }
}

/// What is recognised in plain text, and what an OSC 8 address may start
/// with. A `file://` address must also name this machine ([`may_open`]).
const SCHEMES: &[&str] = &["https://", "http://", "file://", "mailto:"];

/// Characters that end a URL when they are its last ones: the full stop of the
/// sentence it sits in, the bracket that was opened before it.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', '\'', '"', ')', ']', '}', '>'];

/// The extensions of a file a window shows as Markdown (D449), lowercase.
const MARKDOWN: &[&str] = &[".md", ".markdown"];

/// Rows a wrapped address is followed over, each way from the pointer: a
/// URL of a couple of kilobytes on a narrow pane, and no more — this runs on
/// every move of the pointer while the modifier is held.
const WRAPPED_ROWS: u64 = 16;

/// Blank columns a program may leave right of a row it broke an address
/// on: its margin. Claude Code 2.1.303's text column runs to the edge, as
/// its bundle reads; the slack is for a margin another program or version
/// keeps, not measured. Each column more takes another address that only
/// happens to end near the edge, and the word wrapped after it, for one.
const EDGE_SLACK: u16 = 3;

fn is_url_char(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '<' | '>' | '"' | '`' | '\u{2502}')
}

/// What a path in running text is made of. Brackets, quotes and commas are
/// what text puts around a path — `Read(docs/a.md)`, `"a.md",` — and a
/// file whose name has them is not one anybody clicks in a terminal.
fn is_path_char(ch: char) -> bool {
    !ch.is_whitespace()
        && !ch.is_control()
        && !matches!(
            ch,
            '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | ',' | ';' | '*' | '\u{2502}'
        )
}

/// Whether a click may hand `url` to the system. `local_hostname` is this
/// machine's name: `ls --hyperlink` and shell integrations write it into
/// `file://` addresses, and an address naming another host — a shell over
/// ssh — points at a file that is not here, whatever lies at the same path
/// on this machine. The rule is `molf_platform::system::names`, restated here
/// because this crate stays free of the platform.
pub fn may_open(url: &str, local_hostname: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let Some(scheme) = SCHEMES.iter().find(|s| lower.starts_with(**s)) else { return false };
    if *scheme != "file://" {
        return true;
    }
    let rest = &url[scheme.len()..];
    let host = &rest[..rest.find('/').unwrap_or(rest.len())];
    host.is_empty() || host.eq_ignore_ascii_case("localhost") || host.eq_ignore_ascii_case(local_hostname)
}

/// Explicit hyperlinks: consecutive cells of spans with one address.
fn explicit(row: &[Span], local_hostname: &str) -> Vec<Link> {
    let text = RowText::new(row);
    let cells = &text.cells;
    let mut out = Vec::new();
    let mut index = 0;
    while index < cells.len() {
        let Some(url) = row[cells[index].span].link.as_deref() else {
            index += 1;
            continue;
        };
        let start = index;
        while index + 1 < cells.len() && row[cells[index + 1].span].link.as_deref() == Some(url) {
            index += 1;
        }
        if may_open(url, local_hostname) {
            out.push(Link { from: cells[start].col, to: cells[index].last_col(), url: url.to_string() });
        }
        index += 1;
    }
    out
}

/// URLs in the text.
fn in_text(text: &RowText, local_hostname: &str) -> Vec<Link> {
    let cells = &text.cells;
    let mut out = Vec::new();
    let mut at = 0;
    while at < cells.len() {
        let rest = &text.text[cells[at].at..];
        let Some(scheme) = SCHEMES.iter().find(|s| rest.starts_with(**s)) else {
            at += 1;
            continue;
        };
        // A scheme in the middle of a word is not the start of a URL.
        if at > 0 && text.first_char(at - 1).is_alphanumeric() {
            at += 1;
            continue;
        }
        let mut end = at;
        while end < cells.len() && is_url_char(text.first_char(end)) {
            end += 1;
        }
        let scheme_cells = scheme.chars().count();
        while end > at + scheme_cells && TRAILING.contains(&text.first_char(end - 1)) {
            // A closing bracket belongs to the URL if it has its opener.
            let url = &text.text[cells[at].at..cells[end - 1].at];
            if text.first_char(end - 1) == ')' && url.matches('(').count() > url.matches(')').count() {
                break;
            }
            end -= 1;
        }
        if end > at + scheme_cells {
            let url = &text.text[cells[at].at..text.range(end - 1).end];
            if may_open(url, local_hostname) {
                out.push(Link { from: cells[at].col, to: cells[end - 1].last_col(), url: url.to_string() });
            }
        }
        at = end.max(at + 1);
    }
    out
}

pub fn links(row: &[Span], local_hostname: &str) -> Vec<Link> {
    let mut out = explicit(row, local_hostname);
    // Then URLs in the text, where no explicit link already covers them.
    for link in in_text(&RowText::new(row), local_hostname) {
        if !out.iter().any(|known| known.from <= link.to && link.from <= known.to) {
            out.push(link);
        }
    }
    out.sort_by_key(|l| l.from);
    out
}

pub fn link_at(row: &[Span], col: u16, local_hostname: &str) -> Option<Link> {
    links(row, local_hostname).into_iter().find(|l| l.covers(col))
}

/// The path of a Markdown file in `text` covering the cell `index`, and
/// the cells it takes, first and last: the token of path characters
/// around the cell, without the punctuation of the sentence after it, an
/// `@` of a mention before it, or a `:line` or `:line:column`.
fn markdown_path(text: &RowText, index: usize) -> Option<(usize, usize, String)> {
    if index >= text.cells.len() || !is_path_char(text.first_char(index)) {
        return None;
    }
    let mut first = index;
    while first > 0 && is_path_char(text.first_char(first - 1)) {
        first -= 1;
    }
    let mut last = index;
    while last + 1 < text.cells.len() && is_path_char(text.first_char(last + 1)) {
        last += 1;
    }
    while last > first && matches!(text.first_char(last), '.' | ':' | '!' | '?') {
        last -= 1;
    }
    if text.first_char(first) == '@' {
        first += 1;
    }
    if first > index || index > last {
        return None;
    }
    let token = &text.text[text.cells[first].at..text.range(last).end];
    let path = strip_line(strip_line(token));
    is_markdown(path).then(|| (first, last, path.to_string()))
}

/// Whether `path` names a Markdown file (D449): by its extension, after a
/// name — `docs/.md` is a hidden file of no kind.
pub fn is_markdown(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    MARKDOWN.iter().any(|ext| {
        lower.strip_suffix(ext).is_some_and(|stem| !stem.is_empty() && !stem.ends_with('/') && !stem.ends_with('~'))
    })
}

/// `docs/a.md:12` without its `:12`.
fn strip_line(token: &str) -> &str {
    match token.rsplit_once(':') {
        Some((path, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => path,
        _ => token,
    }
}

/// Whether a token at the start of a row reads as the rest of an address
/// broken above it rather than as a word: no scheme of its own, address
/// characters only, and — without the punctuation of a sentence after it —
/// something no word has: a digit, or a character of a path or a query.
/// Without that, every "and" or "the" a program wrapped after an address
/// that ends near its margin would be glued to it; the price is an address
/// cut inside its last word of letters ("…/READ" + "ME"), which opens cut,
/// as before.
fn goes_on_an_address(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let bare = token.trim_end_matches(TRAILING);
    !bare.is_empty()
        && !lower.contains("://")
        && !lower.contains("mailto:")
        && bare.chars().all(is_url_char)
        && bare.chars().any(|ch| {
            ch.is_ascii_digit() || matches!(ch, '/' | '-' | '_' | '.' | '=' | '?' | '&' | '#' | '%' | '~' | '+')
        })
}

/// How text runs on from one row into the one under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunsOn {
    /// A soft wrap, as it looks on a copy of the screen: written up to the
    /// right edge of the row, and on from the left edge of the next. A row
    /// whose program ended it there exactly reads as wrapped too; the
    /// engine knows better, and the wire does not carry what it knows.
    Wrapped,
    /// An address its program broke itself (D449): written up to `end` —
    /// the column after the row's last written cell, at most
    /// [`EDGE_SLACK`] short of the edge — and on from `from`, after the
    /// indent of the next row, whose first token reads as the rest of it
    /// ([`goes_on_an_address`]). Only an address is read this way: the
    /// start of a path is not marked, and the word before an indent would
    /// be glued to it.
    Indented { end: u16, from: u16 },
}

/// Whether, and how, text runs on from the row `above` into `below` on a
/// screen `cols` wide; [`RunsOn::Indented`] only if `indented`.
fn runs_on(above: &RowText, below: &RowText, cols: u16, indented: bool) -> Option<RunsOn> {
    let written = |text: &RowText, index: usize| !text.first_char(index).is_whitespace();
    let last = (0..above.cells.len()).rev().find(|index| written(above, *index))?;
    let first = (0..below.cells.len()).find(|index| written(below, *index))?;
    if cols == 0 {
        return None;
    }
    if above.width() >= cols && last + 1 == above.cells.len() && first == 0 && below.cells[0].col == 0 {
        return Some(RunsOn::Wrapped);
    }
    let edge = above.cells[last].last_col();
    let from = below.cells[first].col;
    if !indented || from == 0 || cols.saturating_sub(1).saturating_sub(edge) > EDGE_SLACK {
        return None;
    }
    if !is_url_char(above.first_char(last)) {
        return None;
    }
    let end = (first..below.cells.len()).find(|index| !written(below, *index)).unwrap_or(below.cells.len());
    let token = &below.text[below.cells[first].at..below.range(end - 1).end];
    goes_on_an_address(token).then_some(RunsOn::Indented { end: edge + 1, from })
}

/// One row's share of a line read across rows: its columns
/// `from..from + width`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Part {
    row: u64,
    from: u16,
    width: u16,
}

/// Text read across rows — each row's part laid after the one before, the
/// columns of the line going on from part to part — and where each part is.
struct Line {
    text: RowText,
    parts: Vec<Part>,
    /// Some row goes on into the next after an indent.
    indented: bool,
}

impl Line {
    /// The rows around `at` that read as one line with its own, each way
    /// as far as text runs on ([`runs_on`]), and no further than
    /// [`WRAPPED_ROWS`]. `None` for a line wider than a column number holds:
    /// not read at all rather than read wrong.
    fn around<'a>(row_at: &impl Fn(u64) -> Option<&'a [Span]>, at: Pos, cols: u16, indented: bool) -> Option<Line> {
        let here = row_at(at.row)?;
        // Each row with its text and how many spans it has.
        let mut rows = vec![(at.row, RowText::new(here), here.len())];
        // How each row goes on into the next.
        let mut joins: Vec<RunsOn> = Vec::new();
        loop {
            let first = rows[0].0;
            if first == 0 || at.row - first >= WRAPPED_ROWS {
                break;
            }
            let Some(spans) = row_at(first - 1) else { break };
            let above = RowText::new(spans);
            let Some(join) = runs_on(&above, &rows[0].1, cols, indented) else { break };
            rows.insert(0, (first - 1, above, spans.len()));
            joins.insert(0, join);
        }
        loop {
            let (last, ref text, _) = rows[rows.len() - 1];
            if last - at.row >= WRAPPED_ROWS {
                break;
            }
            let Some(spans) = row_at(last + 1) else { break };
            let below = RowText::new(spans);
            let Some(join) = runs_on(text, &below, cols, indented) else { break };
            rows.push((last + 1, below, spans.len()));
            joins.push(join);
        }

        let mut parts = Vec::with_capacity(rows.len());
        for (index, (row, text, _)) in rows.iter().enumerate() {
            let from = match index.checked_sub(1).map(|before| joins[before]) {
                Some(RunsOn::Indented { from, .. }) => from,
                _ => 0,
            };
            let end = match joins.get(index) {
                Some(RunsOn::Indented { end, .. }) => *end,
                _ => text.width(),
            };
            parts.push(Part { row: *row, from, width: end.saturating_sub(from) });
        }
        if parts.iter().map(|part| u32::from(part.width)).sum::<u32>() > u32::from(u16::MAX) {
            return None;
        }

        // The cells of the parts, end to end; a cell's span is counted on
        // as if the rows' spans were laid end to end too.
        let mut text = RowText::default();
        let (mut col, mut spans) = (0u16, 0usize);
        for ((_, row, count), part) in rows.iter().zip(&parts) {
            for (index, cell) in row.cells.iter().enumerate() {
                if cell.col < part.from || cell.col - part.from >= part.width {
                    continue;
                }
                let at = text.text.len();
                text.text.push_str(row.cell_text(index));
                let col = col + (cell.col - part.from);
                text.cells.push(Cluster { at, col, width: cell.width, span: spans + cell.span });
            }
            col += part.width;
            spans += count;
        }
        let indented = joins.iter().any(|join| matches!(join, RunsOn::Indented { .. }));
        Some(Line { text, parts, indented })
    }

    /// The column of the line at the cell `at`, if a part covers it: an
    /// indent left out between two parts is in none.
    fn col_of(&self, at: Pos) -> Option<u16> {
        let mut start = 0u16;
        for part in &self.parts {
            if part.row == at.row {
                return (part.from <= at.col && at.col - part.from < part.width).then(|| start + (at.col - part.from));
            }
            start += part.width;
        }
        None
    }

    /// The columns `from..=to` of the line as the piece of each row they
    /// cover.
    fn pieces(&self, from: u16, to: u16) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut start = 0u32;
        let (from, to) = (u32::from(from), u32::from(to));
        for part in &self.parts {
            let end = start + u32::from(part.width);
            let (a, b) = (from.max(start), to.min(end.saturating_sub(1)));
            if part.width > 0 && a <= b {
                let (a, b) = ((a - start) as u16, (b - start) as u16);
                out.push(Piece { row: part.row, from: part.from + a, to: part.from + b });
            }
            start = end;
        }
        out
    }
}

/// What a click with the modifier at `at` follows, if anything: an OSC 8
/// link, a URL in the text or the path of a Markdown file, each as far as
/// it runs over wrapped rows. `row_at` gives a row by absolute row; `cols`
/// is the screen's width.
pub fn found_at<'a>(
    row_at: impl Fn(u64) -> Option<&'a [Span]>,
    at: Pos,
    cols: u16,
    local_hostname: &str,
) -> Option<Found> {
    let here = row_at(at.row)?;
    // An OSC 8 link first: the program said what it is, and it says it on
    // each row the text over it takes — after an indent, too, which no
    // reading of the text could join.
    if let Some(link) = explicit(here, local_hostname).into_iter().find(|link| link.covers(at.col)) {
        let mut pieces = vec![Piece { row: at.row, from: link.from, to: link.to }];
        let same = |row: u64, last: bool| {
            let links = explicit(row_at(row)?, local_hostname);
            let mut same = links.into_iter().filter(|other| other.url == link.url);
            if last { same.next_back() } else { same.next() }
        };
        let mut row = at.row;
        while row > 0 && at.row - row < WRAPPED_ROWS {
            let Some(above) = same(row - 1, true) else { break };
            row -= 1;
            pieces.insert(0, Piece { row, from: above.from, to: above.to });
        }
        let mut row = at.row;
        while row - at.row < WRAPPED_ROWS {
            let Some(below) = same(row + 1, false) else { break };
            row += 1;
            pieces.push(Piece { row, from: below.from, to: below.to });
        }
        return Some(Found { target: Target::Url(link.url), pieces });
    }

    // A URL in the text, over soft wraps and over an indent its program
    // broke it at.
    let line = Line::around(&row_at, at, cols, true)?;
    if let Some(col) = line.col_of(at)
        && let Some(link) = in_text(&line.text, local_hostname).into_iter().find(|link| link.covers(col))
    {
        return Some(Found { target: Target::Url(link.url), pieces: line.pieces(link.from, link.to) });
    }
    // A path over soft wraps only.
    let line = if line.indented { Line::around(&row_at, at, cols, false)? } else { line };
    let (from, to, path) = markdown_path(&line.text, line.text.index_at_col(line.col_of(at)?)?)?;
    let pieces = line.pieces(line.text.cells[from].col, line.text.cells[to].last_col());
    Some(Found { target: Target::Markdown(path), pieces })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linked(text: &str, url: &str) -> Span {
        Span { text: text.into(), link: Some(url.into()), ..Span::default() }
    }

    #[test]
    fn a_url_in_a_sentence_ends_before_its_full_stop() {
        let row = vec![Span::plain("see https://example.com/a(b).html. and (http://x.org) or mailto:me@x.org!")];
        let urls: Vec<String> = links(&row, "here").into_iter().map(|l| l.url).collect();
        assert_eq!(urls, vec!["https://example.com/a(b).html", "http://x.org", "mailto:me@x.org"]);
        assert_eq!(link_at(&row, 5, "here").unwrap().url, "https://example.com/a(b).html");
        assert!(link_at(&row, 1, "here").is_none());
    }

    #[test]
    fn an_osc_8_link_wins_over_the_text_under_it() {
        let row = vec![Span::plain("open "), linked("https://shown.example", "https://real.example/target")];
        let found = links(&row, "here");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "https://real.example/target");
        assert_eq!((found[0].from, found[0].to), (5, 25));
    }

    #[test]
    fn a_scheme_inside_a_word_is_not_a_link() {
        assert!(links(&[Span::plain("xhttps://nope and nohttp://either")], "here").is_empty());
    }

    /// An OSC 8 address is the program's to choose, and the text over it
    /// says nothing about it: only what a terminal is expected to open is a
    /// link.
    #[test]
    fn an_address_outside_the_allow_list_is_plain_text() {
        for url in ["javascript:alert(1)", "ssh://host", "steam://run/1", "x-editor://open?file=/etc/passwd"] {
            assert!(links(&[linked("click me", url)], "here").is_empty(), "{url}");
        }
        assert_eq!(links(&[linked("docs", "HTTPS://example.com")], "here").len(), 1, "schemes are case-blind");
    }

    #[test]
    fn a_file_address_must_name_this_machine() {
        assert!(may_open("file:///etc/hosts", "here"));
        assert!(may_open("file://localhost/etc/hosts", "here"));
        assert!(may_open("file://Here/etc/hosts", "here"), "as `ls --hyperlink` writes it");
        assert!(!may_open("file://elsewhere/etc/hosts", "here"), "a file on the other end of an ssh session");
        let row = [Span::plain("see file://elsewhere/tmp/x")];
        assert!(links(&row, "here").is_empty());
    }

    #[test]
    fn columns_follow_the_engine_past_a_wide_cluster() {
        use molf_proto::Cells;
        let row = [
            Span { text: "❤\u{fe0f}".into(), cells: Cells::Cluster { wide: true }, ..Span::default() },
            Span::plain(" https://x.org"),
        ];
        let found = links(&row, "here");
        assert_eq!((found[0].from, found[0].to), (3, 15));
    }

    /// Rows as the engine sends them: every one as wide as the screen, the
    /// blanks at its end included.
    fn screen(rows: &[&str], cols: usize) -> Vec<Vec<Span>> {
        rows.iter().map(|row| vec![Span::plain(format!("{row:<cols$}"))]).collect()
    }

    fn at(rows: &[Vec<Span>], row: u64, col: u16, cols: u16) -> Option<Found> {
        found_at(|r| rows.get(r as usize).map(Vec::as_slice), Pos { row, col }, cols, "here")
    }

    fn url(found: Option<Found>) -> Option<String> {
        match found?.target {
            Target::Url(url) => Some(url),
            Target::Markdown(_) => None,
        }
    }

    /// D449: an address longer than the row went on at the start of the
    /// next — a soft wrap — and a click on either part is the whole of it.
    #[test]
    fn a_url_wrapped_at_the_edge_is_one_from_either_row() {
        let rows = screen(&["see https://claude.ai/code/arti", "fact/0a1b2c3d done", "$ "], 31);
        let whole = Some("https://claude.ai/code/artifact/0a1b2c3d".to_string());
        assert_eq!(url(at(&rows, 0, 10, 31)), whole);
        assert_eq!(url(at(&rows, 1, 3, 31)), whole, "the part on the second row");
        let found = at(&rows, 1, 3, 31).unwrap();
        assert_eq!(
            found.pieces,
            vec![Piece { row: 0, from: 4, to: 30 }, Piece { row: 1, from: 0, to: 12 }],
            "underlined on both rows"
        );
        assert_eq!(found.rows(), (0, 1));
        assert_eq!(url(at(&rows, 1, 15, 31)), None, "the word after it is not");
    }

    /// A row that ends short of the edge was ended by its program: the
    /// next row is a line of its own, however it starts.
    #[test]
    fn a_row_that_stops_short_of_the_edge_is_not_joined() {
        let rows = screen(&["https://example.com/a", "bc"], 30);
        assert_eq!(url(at(&rows, 0, 3, 30)), Some("https://example.com/a".into()));
        assert_eq!(url(at(&rows, 1, 0, 30)), None);
    }

    /// Claude Code writes an address over rows with an indent (D449): it
    /// repeats the OSC 8 address on each, and that is what makes them one.
    #[test]
    fn an_osc_8_link_over_indented_rows_is_one() {
        let target = "https://claude.ai/code/artifact/0a1b2c3d-4e5f";
        let rows = vec![
            vec![Span::plain("⏺ Published: "), linked("https://claude.ai/code/", target)],
            vec![Span::plain("  "), linked("artifact/0a1b2c3d-4e5f", target), Span::plain(" and more")],
            vec![Span::plain("  next line")],
        ];
        for (row, col) in [(0, 20), (1, 5)] {
            let found = at(&rows, row, col, 80).unwrap();
            assert_eq!(found.target, Target::Url(target.into()));
            assert_eq!(found.pieces, vec![Piece { row: 0, from: 13, to: 35 }, Piece { row: 1, from: 2, to: 23 }]);
        }
        assert!(at(&rows, 1, 26, 80).is_none());
    }

    fn path(found: Option<Found>) -> Option<String> {
        match found?.target {
            Target::Markdown(path) => Some(path),
            Target::Url(_) => None,
        }
    }

    /// D449: a Markdown file's path, as agents and tools print it.
    #[test]
    fn a_markdown_path_is_found_without_what_surrounds_it() {
        let cases: &[(&str, u16, Option<&str>)] = &[
            ("see docs/readme.md for more", 6, Some("docs/readme.md")),
            ("Read(docs/plan/README.md)", 8, Some("docs/plan/README.md")),
            ("  ⎿  Wrote 40 lines to ~/notes/today.markdown.", 30, Some("~/notes/today.markdown")),
            ("error at /srv/app/CHANGELOG.md:12:3: oops", 12, Some("/srv/app/CHANGELOG.md")),
            ("mention @AGENTS.md please", 9, Some("AGENTS.md")),
            ("\"./a.md\", then", 3, Some("./a.md")),
            ("src/main.rs is code", 3, None),
            ("a folder docs/.md/ or .md", 12, None),
            ("see docs/readme.md for more", 1, None),
        ];
        for (text, col, want) in cases {
            let rows = screen(&[text], 60);
            assert_eq!(path(at(&rows, 0, *col, 60)).as_deref(), *want, "{text:?} at {col}");
        }
        let rows = screen(&["open docs/readme.md:7 now"], 60);
        let found = at(&rows, 0, 9, 60).unwrap();
        assert_eq!(found.pieces, vec![Piece { row: 0, from: 5, to: 20 }], "the line number is part of what is clicked");
    }

    #[test]
    fn a_url_ending_in_md_is_a_url() {
        let rows = screen(&["https://github.com/o/r/blob/main/README.md"], 60);
        assert_eq!(url(at(&rows, 0, 40, 60)), Some("https://github.com/o/r/blob/main/README.md".into()));
    }

    const ARTIFACT: &str = "https://claude.ai/code/artifact/0a1b2c3d-4e5f-6789-abcd-ef0123456789";

    /// D449 after review: Claude Code writes no OSC 8 to molf and wraps an
    /// address longer than its text column itself — up to its margin, a
    /// column short of the edge, and on after the two-space indent of its
    /// message — so a click on either row is the whole of it, not the part
    /// on the first row, which Chrome answered with a 404.
    #[test]
    fn an_address_its_program_broke_at_its_margin_goes_on_after_the_indent() {
        // A 48-column pane: the text column is 2..=46.
        let (first, rest) = ARTIFACT.split_at(34);
        let rows = screen(&[&format!("⏺ Published: {first}"), &format!("  {rest} done"), "  next"], 48);
        for (row, col) in [(0, 20), (0, 46), (1, 2), (1, 35)] {
            let found = at(&rows, row, col, 48).unwrap_or_else(|| panic!("nothing at {row}:{col}"));
            assert_eq!(found.target, Target::Url(ARTIFACT.into()), "at {row}:{col}");
            assert_eq!(found.pieces, vec![Piece { row: 0, from: 13, to: 46 }, Piece { row: 1, from: 2, to: 35 }]);
        }
        assert_eq!(url(at(&rows, 1, 38, 48)), None, "the word after it is not");
        assert_eq!(url(at(&rows, 1, 0, 48)), None, "nor the indent");

        // Over three rows of a narrower pane.
        let (a, rest) = ARTIFACT.split_at(27);
        let (b, c) = rest.split_at(27);
        let rows = screen(&[&format!("⏺ {a}"), &format!("  {b}"), &format!("  {c}")], 30);
        let found = at(&rows, 2, 5, 30).unwrap();
        assert_eq!(found.target, Target::Url(ARTIFACT.into()));
        assert_eq!(
            found.pieces,
            vec![
                Piece { row: 0, from: 2, to: 28 },
                Piece { row: 1, from: 2, to: 28 },
                Piece { row: 2, from: 2, to: 15 }
            ]
        );
        assert_eq!(url(at(&rows, 0, 3, 30)).as_deref(), Some(ARTIFACT));
    }

    /// What the rule above must not take: an address that only ends near
    /// the margin, with a word, an address of its own, a line of a log or a
    /// path after it; and a path is never glued to the word before an
    /// indent.
    #[test]
    fn only_the_rest_of_an_address_goes_on_after_an_indent() {
        let page = "https://example.com/docs/page";
        let cases: &[(&str, u16)] = &[
            ("  and then run the tests", 37),
            ("  https://other.example/x", 37),
            ("2026-10-20 12:00 done", 37),
            ("  2b/c", 60),
        ];
        for (next, cols) in cases {
            let rows = screen(&[&format!("⏺ See {page}"), next], *cols as usize);
            assert_eq!(url(at(&rows, 0, 10, *cols)).as_deref(), Some(page), "{next:?} in {cols}");
        }
        let rows = screen(&[&format!("⏺ See {page}"), "  https://other.example/x"], 37);
        assert_eq!(url(at(&rows, 1, 5, 37)).as_deref(), Some("https://other.example/x"));

        let rows = screen(&["⏺ The plan for the next step is in the", "  docs/plan.md now"], 40);
        let found = at(&rows, 1, 6, 40).unwrap();
        assert_eq!(found.target, Target::Markdown("docs/plan.md".into()));
        assert_eq!(found.pieces, vec![Piece { row: 1, from: 2, to: 13 }]);
        assert!(at(&rows, 0, 36, 40).is_none());
    }
}
