//! Links on a copy of the screen (T8): OSC 8 addresses the engine put into
//! the spans, and URLs recognised in the text itself. File paths and line
//! numbers are not links in v1.
//!
//! What may be opened is decided here, once, for both kinds. A program
//! chooses an OSC 8 address freely and shows whatever text it likes over it,
//! and the system handler behind "open" starts whatever is registered for a
//! scheme — so only the schemes a person expects a terminal to open are
//! links at all: the web, mail, and files on this machine. Anything else
//! (`javascript:`, `ssh:`, an editor's or a game launcher's own scheme) is
//! drawn as the plain text it covers, and a click on it does nothing.

use super::grid::RowText;
use molf_proto::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Columns, inclusive.
    pub from: u16,
    pub to: u16,
    pub url: String,
}

/// What is recognised in plain text, and what an OSC 8 address may start
/// with. A `file://` address must also name this machine ([`may_open`]).
const SCHEMES: &[&str] = &["https://", "http://", "file://", "mailto:"];

/// Characters that end a URL when they are its last ones: the full stop of the
/// sentence it sits in, the bracket that was opened before it.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', '\'', '"', ')', ']', '}', '>'];

fn is_url_char(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '<' | '>' | '"' | '`' | '\u{2502}')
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

pub fn links(row: &[Span], local_hostname: &str) -> Vec<Link> {
    let text = RowText::new(row);
    let cells = &text.cells;
    let mut out: Vec<Link> = Vec::new();

    // Explicit hyperlinks first: consecutive cells of spans with one address.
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

    // Then URLs in the text, where no explicit link already covers them.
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
            let link = Link { from: cells[at].col, to: cells[end - 1].last_col(), url: url.to_string() };
            let covered = out.iter().any(|known| known.from <= link.to && link.from <= known.to);
            if !covered && may_open(url, local_hostname) {
                out.push(link);
            }
        }
        at = end.max(at + 1);
    }
    out.sort_by_key(|l| l.from);
    out
}

pub fn link_at(row: &[Span], col: u16, local_hostname: &str) -> Option<Link> {
    links(row, local_hostname).into_iter().find(|l| l.from <= col && col <= l.to)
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
}
