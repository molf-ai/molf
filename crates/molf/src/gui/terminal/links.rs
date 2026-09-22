//! Links on the screen copy (T9): OSC 8 addresses the engine put into the
//! spans, and URLs the window recognises in the text itself. File paths and
//! line numbers are not links in v1.

use molf_proto::Span;

use super::grid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Columns, inclusive.
    pub from: u16,
    pub to: u16,
    pub url: String,
}

const SCHEMES: &[&str] = &["https://", "http://", "file://", "mailto:"];

/// Characters that end a URL when they are its last ones: the full stop of the
/// sentence it sits in, the bracket that was opened before it.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', '\'', '"', ')', ']', '}', '>'];

fn is_url_char(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '<' | '>' | '"' | '`' | '\u{2502}')
}

pub fn links(row: &[Span]) -> Vec<Link> {
    let cells = grid::cells(row);
    let mut out: Vec<Link> = Vec::new();

    // Explicit hyperlinks first: consecutive cells of spans with one address.
    let mut index = 0;
    while index < cells.len() {
        let Some(url) = row[cells[index].span].link() else {
            index += 1;
            continue;
        };
        let start = index;
        while index + 1 < cells.len() && row[cells[index + 1].span].link() == Some(url) {
            index += 1;
        }
        let last = &cells[index];
        out.push(Link { from: cells[start].col, to: last.col + last.width as u16 - 1, url: url.to_string() });
        index += 1;
    }

    // Then URLs in the text, where no explicit link already covers them.
    let chars: Vec<char> = cells.iter().map(|c| c.ch).collect();
    let mut at = 0;
    while at < chars.len() {
        let rest: String = chars[at..].iter().collect();
        let Some(scheme) = SCHEMES.iter().find(|s| rest.starts_with(**s)) else {
            at += 1;
            continue;
        };
        // A scheme in the middle of a word is not the start of a URL.
        if at > 0 && chars[at - 1].is_alphanumeric() {
            at += 1;
            continue;
        }
        let mut end = at;
        while end < chars.len() && is_url_char(chars[end]) {
            end += 1;
        }
        while end > at + scheme.len() && TRAILING.contains(&chars[end - 1]) {
            // A closing bracket belongs to the URL if it has its opener.
            if chars[end - 1] == ')' && chars[at..end].iter().filter(|c| **c == '(').count() >= chars[at..end].iter().filter(|c| **c == ')').count() {
                break;
            }
            end -= 1;
        }
        if end > at + scheme.len() {
            let (first, last) = (&cells[at], &cells[end - 1]);
            let link = Link { from: first.col, to: last.col + last.width as u16 - 1, url: chars[at..end].iter().collect() };
            if !out.iter().any(|known| known.from <= link.to && link.from <= known.to) {
                out.push(link);
            }
        }
        at = end.max(at + 1);
    }
    out.sort_by_key(|l| l.from);
    out
}

pub fn link_at(row: &[Span], col: u16) -> Option<Link> {
    links(row).into_iter().find(|l| l.from <= col && col <= l.to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_in_a_sentence_ends_before_its_full_stop() {
        let row = vec![Span::plain("see https://example.com/a(b).html. and (http://x.org) or mailto:me@x.org!")];
        let urls: Vec<String> = links(&row).into_iter().map(|l| l.url).collect();
        assert_eq!(urls, vec!["https://example.com/a(b).html", "http://x.org", "mailto:me@x.org"]);
        assert_eq!(link_at(&row, 5).unwrap().url, "https://example.com/a(b).html");
        assert!(link_at(&row, 1).is_none());
    }

    #[test]
    fn an_osc_8_link_wins_over_the_text_under_it() {
        let row = vec![
            Span::plain("open "),
            Span("https://shown.example".into(), None, None, 0, Some("https://real.example/target".into())),
        ];
        let found = links(&row);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "https://real.example/target");
        assert_eq!((found[0].from, found[0].to), (5, 25));
    }

    #[test]
    fn a_scheme_inside_a_word_is_not_a_link() {
        assert!(links(&[Span::plain("xhttps://nope and nohttp://either")]).is_empty());
    }
}
