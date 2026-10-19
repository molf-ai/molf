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
//! writes it over, as one wherever its rows are.

use super::grid::RowText;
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

/// Whether text runs on from the row `above` into the one under it, as a
/// soft wrap looks on a copy of the screen: written up to the right edge
/// of a row `cols` wide, and on from the left edge of the next. A row whose
/// program ended it there exactly reads as wrapped too; the engine knows
/// better, and the wire does not carry what it knows.
fn runs_on(above: &RowText, below: &RowText, cols: u16) -> bool {
    let written = |text: &RowText, index: usize| !text.first_char(index).is_whitespace();
    cols > 0
        && above.width() >= cols
        && !above.cells.is_empty()
        && written(above, above.cells.len() - 1)
        && below.cells.first().is_some_and(|cell| cell.col == 0)
        && written(below, 0)
}

/// The cells `from..=to` of rows laid end to end — `widths` wide each, the
/// first of them `first` — as the piece of each row they cover.
fn spread(first: u64, widths: &[u16], from: u16, to: u16) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut start = 0u32;
    let (from, to) = (u32::from(from), u32::from(to));
    for (index, width) in widths.iter().enumerate() {
        let end = start + u32::from(*width);
        let (a, b) = (from.max(start), to.min(end.saturating_sub(1)));
        if *width > 0 && a <= b {
            out.push(Piece { row: first + index as u64, from: (a - start) as u16, to: (b - start) as u16 });
        }
        start = end;
    }
    out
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

    // The rows that read as one line with this one.
    let mut first = at.row;
    let mut texts = vec![RowText::new(here)];
    let mut rows: Vec<&[Span]> = vec![here];
    while first > 0 && at.row - first < WRAPPED_ROWS {
        let Some(above) = row_at(first - 1) else { break };
        let text = RowText::new(above);
        if !runs_on(&text, &texts[0], cols) {
            break;
        }
        first -= 1;
        texts.insert(0, text);
        rows.insert(0, above);
    }
    let mut last = at.row;
    while last - at.row < WRAPPED_ROWS {
        let Some(below) = row_at(last + 1) else { break };
        let text = RowText::new(below);
        if !runs_on(texts.last().expect("the pointer's row"), &text, cols) {
            break;
        }
        last += 1;
        texts.push(text);
        rows.push(below);
    }
    let widths: Vec<u16> = texts.iter().map(RowText::width).collect();
    // Columns of the joined line go on from row to row; a line wider than a
    // column number holds is not read at all rather than read wrong.
    if widths.iter().map(|width| u32::from(*width)).sum::<u32>() > u32::from(u16::MAX) {
        return None;
    }
    let line: Vec<Span> = rows.iter().flat_map(|row| row.iter().cloned()).collect();
    let text = RowText::new(&line);
    let col = widths[..(at.row - first) as usize].iter().sum::<u16>().saturating_add(at.col);
    if let Some(link) = in_text(&text, local_hostname).into_iter().find(|link| link.covers(col)) {
        return Some(Found { target: Target::Url(link.url), pieces: spread(first, &widths, link.from, link.to) });
    }
    let (from, to, path) = markdown_path(&text, text.index_at_col(col)?)?;
    let pieces = spread(first, &widths, text.cells[from].col, text.cells[to].last_col());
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
}
