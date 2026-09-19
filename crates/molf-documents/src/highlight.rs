//! Tree-sitter grammars and highlight queries to semantic ranges (V6).
//!
//! The output is names, not colours: `kinds` are the capture names of the
//! queries (`keyword`, `string.special.key`, `text.title`…) and the window's
//! theme decides what each looks like, falling back along the dots.
//!
//! **Plain queries, not `tree-sitter-highlight`.** That crate was tried first
//! and its event stream cannot be turned into correct ranges once injections
//! are involved: a `HighlightEnd` does not say which highlight it ends, and at
//! equal offsets the injected layer's events are ordered *before* its
//! parent's. A fenced block in Markdown therefore came out as `fn` uncoloured
//! and the rest of the line as a keyword — the parent's capture of the block
//! and the child's capture of `fn` start at the same byte, and the first
//! `End` closed the wrong one. Here every capture keeps its own range and
//! layer, and the flattening is ours: the deeper layer wins, and inside a
//! layer the capture that starts later does.
//!
//! What is kept from that crate is the meaning its queries were written for:
//! when several patterns capture one node the last pattern wins, and an
//! injection is `injection.content` plus a language from a capture or from
//! `#set! injection.language`, with `injection.include-children` and
//! `injection.combined`. `locals` queries are not supported — no built-in
//! grammar ships one that its highlights depend on.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    ops::ControlFlow,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use molf_proto::Highlight;
use tree_sitter::{Node, ParseOptions, Parser, Query, QueryCursor, Range, StreamingIterator};

use crate::language::{self, Grammar};

/// A capture name that means "nothing here", by the convention of the
/// queries that use it: it hides what an enclosing capture would show (the
/// inside of a fenced block is not "literal text") and is not a kind itself.
const NO_HIGHLIGHT: &str = "none";

/// How many captures pass between two looks at the cancel flag.
const CANCEL_CHECK_EVERY: usize = 1024;

pub(crate) struct Highlights {
    pub kinds: Vec<String>,
    pub ranges: Vec<Highlight>,
}

impl Highlights {
    pub fn none() -> Self {
        Self { kinds: Vec::new(), ranges: Vec::new() }
    }
}

struct GrammarConfig {
    language: tree_sitter::Language,
    highlights: Query,
    /// Capture index → index into `Engine::names`; `None` for a capture that
    /// is not a highlight (`_private`).
    kinds: Vec<Option<usize>>,
    injections: Option<Injections>,
}

struct Injections {
    query: Query,
    content: Option<u32>,
    language: Option<u32>,
}

struct Engine {
    configs: HashMap<Grammar, GrammarConfig>,
    /// One table of names for every grammar, so that a kind means the same
    /// thing whichever layer produced it.
    names: Vec<String>,
}

static ENGINE: OnceLock<Engine> = OnceLock::new();

impl Engine {
    /// All built-in grammars at once, on the first document that needs any:
    /// six queries compile in a few milliseconds, and a Markdown file may ask
    /// for any of them through a fenced block.
    fn build() -> Self {
        let sources: [(Grammar, tree_sitter::Language, &str, &str); 6] = [
            (
                Grammar::Rust,
                tree_sitter_rust::LANGUAGE.into(),
                tree_sitter_rust::HIGHLIGHTS_QUERY,
                tree_sitter_rust::INJECTIONS_QUERY,
            ),
            (Grammar::Json, tree_sitter_json::LANGUAGE.into(), tree_sitter_json::HIGHLIGHTS_QUERY, ""),
            (Grammar::Toml, tree_sitter_toml_ng::LANGUAGE.into(), tree_sitter_toml_ng::HIGHLIGHTS_QUERY, ""),
            (
                Grammar::Markdown,
                tree_sitter_md::LANGUAGE.into(),
                tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
                tree_sitter_md::INJECTION_QUERY_BLOCK,
            ),
            (
                Grammar::MarkdownInline,
                tree_sitter_md::INLINE_LANGUAGE.into(),
                tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
                tree_sitter_md::INJECTION_QUERY_INLINE,
            ),
            (Grammar::Bash, tree_sitter_bash::LANGUAGE.into(), tree_sitter_bash::HIGHLIGHT_QUERY, ""),
        ];

        let mut configs = HashMap::new();
        for (grammar, language, highlights, injections) in sources {
            // A query that does not compile against its grammar — a version
            // skew between the two — costs that language its colours and
            // nothing else (V6). Broken injections cost only the injections.
            let Ok(highlights) = Query::new(&language, highlights) else { continue };
            let injections =
                (!injections.is_empty()).then(|| Query::new(&language, injections).ok()).flatten().map(|query| {
                    Injections {
                        content: query.capture_index_for_name("injection.content"),
                        language: query.capture_index_for_name("injection.language"),
                        query,
                    }
                });
            configs.insert(grammar, GrammarConfig { language, highlights, kinds: Vec::new(), injections });
        }

        let mut names: Vec<String> = configs
            .values()
            .flat_map(|config| config.highlights.capture_names().iter().map(|name| name.to_string()))
            // `_x` is private to a query by convention.
            .filter(|name| !name.starts_with('_'))
            .collect();
        names.sort();
        names.dedup();
        for config in configs.values_mut() {
            config.kinds = config
                .highlights
                .capture_names()
                .iter()
                .map(|name| names.iter().position(|known| known == name))
                .collect();
        }
        Self { configs, names }
    }
}

/// `None` when cancelled. Anything else that goes wrong is plain text.
pub(crate) fn highlight(language_id: &str, text: &str, cancel: &AtomicUsize) -> Option<Highlights> {
    let Some(grammar) = language::by_id(language_id).and_then(|language| language.grammar) else {
        return Some(Highlights::none());
    };
    let engine = ENGINE.get_or_init(Engine::build);

    // The parsers are C, the scanners are other people's C, and the text is
    // whatever was on disk. A panic on this path must cost the colours, not
    // the worker.
    match catch_unwind(AssertUnwindSafe(|| collect(engine, grammar, text, cancel))) {
        Ok(Ok(spans)) => Some(flatten(engine, spans)),
        Ok(Err(Stop::Cancelled)) => None,
        Ok(Err(Stop::Failed)) | Err(_) => Some(Highlights::none()),
    }
}

enum Stop {
    Cancelled,
    Failed,
}

/// One capture: where, what, and how much it outranks the others.
struct Span {
    start: usize,
    end: usize,
    kind: usize,
    /// Injection depth first, then the order of capture within the layer.
    rank: (u32, usize),
}

struct Layer {
    grammar: Grammar,
    /// Empty for the whole text.
    ranges: Vec<Range>,
    depth: u32,
}

fn collect(engine: &Engine, grammar: Grammar, text: &str, cancel: &AtomicUsize) -> Result<Vec<Span>, Stop> {
    let bytes = text.as_bytes();
    let cancelled = || cancel.load(Ordering::Relaxed) != 0;
    let mut spans: Vec<Span> = Vec::new();
    // A queue, not recursion: how deep macros nest inside macros is up to the
    // file, and the stack should not be.
    let mut layers = vec![Layer { grammar, ranges: Vec::new(), depth: 0 }];

    while let Some(layer) = layers.pop() {
        if cancelled() {
            return Err(Stop::Cancelled);
        }
        let root = layer.depth == 0;
        let Some(config) = engine.configs.get(&layer.grammar) else {
            if root {
                return Err(Stop::Failed);
            }
            continue;
        };

        let mut parser = Parser::new();
        if parser.set_language(&config.language).is_err() || parser.set_included_ranges(&layer.ranges).is_err() {
            if root {
                return Err(Stop::Failed);
            }
            continue;
        }
        let mut progress =
            |_: &tree_sitter::ParseState| if cancelled() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) };
        let options = ParseOptions::new().progress_callback(&mut progress);
        let mut read = |offset: usize, _| &bytes[offset.min(bytes.len())..];
        let Some(tree) = parser.parse_with_options(&mut read, None, Some(options)) else {
            if cancelled() {
                return Err(Stop::Cancelled);
            }
            if root {
                return Err(Stop::Failed);
            }
            continue;
        };

        let mut cursor = QueryCursor::new();
        let mut captures = cursor.captures(&config.highlights, tree.root_node(), bytes);
        let mut previous_node = None;
        let mut seen = 0usize;
        while let Some((found, index)) = captures.next() {
            seen += 1;
            if seen.is_multiple_of(CANCEL_CHECK_EVERY) && cancelled() {
                return Err(Stop::Cancelled);
            }
            let capture = found.captures[*index];
            let Some(kind) = config.kinds[capture.index as usize] else { continue };
            let (start, end) = (capture.node.start_byte(), capture.node.end_byte());
            if start >= end {
                continue;
            }
            // Captures of one node arrive together, in pattern order, and the
            // last pattern is the one the query's author meant to win.
            if previous_node == Some(capture.node.id()) {
                if let Some(last) = spans.last_mut() {
                    last.kind = kind;
                }
                continue;
            }
            previous_node = Some(capture.node.id());
            spans.push(Span { start, end, kind, rank: (layer.depth, spans.len()) });
        }

        if let Some(injections) = &config.injections {
            inject(injections, &layer, tree.root_node(), bytes, &mut layers);
        }
    }
    Ok(spans)
}

fn inject(injections: &Injections, layer: &Layer, root: Node<'_>, bytes: &[u8], layers: &mut Vec<Layer>) {
    // `injection.combined`: every match of one pattern is one document.
    let mut combined: HashMap<(usize, Grammar), Vec<Range>> = HashMap::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&injections.query, root, bytes);
    while let Some(found) = matches.next() {
        let mut name: Option<String> = None;
        let mut content: Option<Node<'_>> = None;
        for capture in found.captures {
            if Some(capture.index) == injections.content {
                content = Some(capture.node);
            } else if Some(capture.index) == injections.language {
                name = capture.node.utf8_text(bytes).ok().map(|text| text.trim().to_string());
            }
        }
        let (mut include_children, mut is_combined) = (false, false);
        for property in injections.query.property_settings(found.pattern_index) {
            match property.key.as_ref() {
                "injection.language" if name.is_none() => name = property.value.as_ref().map(|value| value.to_string()),
                "injection.include-children" => include_children = true,
                "injection.combined" => is_combined = true,
                _ => {}
            }
        }
        let (Some(name), Some(content)) = (name, content) else { continue };
        let Some(grammar) = language::grammar_for_injection(&name) else { continue };
        let ranges = content_ranges(&layer.ranges, content, include_children);
        if ranges.is_empty() {
            // An empty list would mean "the whole text" to the parser.
            continue;
        }
        if is_combined {
            combined.entry((found.pattern_index, grammar)).or_default().extend(ranges);
        } else {
            layers.push(Layer { grammar, ranges, depth: layer.depth + 1 });
        }
    }
    for ((_, grammar), mut ranges) in combined {
        ranges.sort_by_key(|range| range.start_byte);
        layers.push(Layer { grammar, ranges, depth: layer.depth + 1 });
    }
}

/// The bytes of `node` an injected grammar gets to see: without the node's
/// children unless asked for (the `> ` that continues a quoted paragraph is a
/// child of the paragraph's inline content, and not part of its text), and
/// never outside what the parent layer itself was given.
///
/// *Named* children only. `tree-sitter-highlight` cuts out anonymous ones as
/// well, and under that rule Markdown's inline grammar never sees a `*`: the
/// block grammar tokenises punctuation inside `inline` as anonymous children.
/// The Markdown queries are nvim-treesitter's and assume its rule, which is
/// this one; the Rust queries set `include-children` and do not care.
fn content_ranges(parent: &[Range], node: Node<'_>, include_children: bool) -> Vec<Range> {
    let mut pieces = Vec::new();
    if include_children {
        pieces.push(node.range());
    } else {
        let mut from = (node.start_byte(), node.start_position());
        let mut walk = node.walk();
        for child in node.named_children(&mut walk) {
            if child.start_byte() > from.0 {
                pieces.push(Range {
                    start_byte: from.0,
                    start_point: from.1,
                    end_byte: child.start_byte(),
                    end_point: child.start_position(),
                });
            }
            from = (child.end_byte(), child.end_position());
        }
        if node.end_byte() > from.0 {
            pieces.push(Range {
                start_byte: from.0,
                start_point: from.1,
                end_byte: node.end_byte(),
                end_point: node.end_position(),
            });
        }
    }
    if parent.is_empty() {
        return pieces;
    }
    let mut inside = Vec::new();
    for piece in pieces {
        for allowed in parent {
            let (start_byte, start_point) =
                (piece.start_byte, piece.start_point).max((allowed.start_byte, allowed.start_point));
            let (end_byte, end_point) = (piece.end_byte, piece.end_point).min((allowed.end_byte, allowed.end_point));
            if start_byte < end_byte {
                inside.push(Range { start_byte, start_point, end_byte, end_point });
            }
        }
    }
    inside
}

/// Overlapping captures to disjoint, ordered ranges: at every byte the span
/// of the highest rank that covers it.
fn flatten(engine: &Engine, mut spans: Vec<Span>) -> Highlights {
    spans.sort_by_key(|span| (span.start, span.rank));
    let mut kinds: Vec<String> = Vec::new();
    let mut kind_of: HashMap<usize, u16> = HashMap::new();
    let mut ranges: Vec<Highlight> = Vec::new();

    // Spans that cover the current position, best on top. One that has ended
    // stays until it surfaces; it is cheaper to skip it then than to find it.
    let mut open: BinaryHeap<((u32, usize), Reverse<usize>, usize)> = BinaryHeap::new();
    let mut spans = spans.into_iter().peekable();
    let mut position = 0;
    loop {
        while open.peek().is_some_and(|(_, Reverse(end), _)| *end <= position) {
            open.pop();
        }
        let next_start = spans.peek().map(|span| span.start);
        let until = match (open.peek(), next_start) {
            (None, None) => break,
            (None, Some(start)) => start,
            (Some((_, Reverse(end), kind)), start) => {
                let until = start.map_or(*end, |start| start.min(*end));
                if until > position && engine.names[*kind] != NO_HIGHLIGHT {
                    let kind = *kind_of.entry(*kind).or_insert_with(|| {
                        // Only the names this text uses travel with it.
                        kinds.push(engine.names[*kind].clone());
                        (kinds.len() - 1) as u16
                    });
                    // Offsets fit: text longer than `u32::MAX` is never decoded.
                    let (from, to) = (position as u32, until as u32);
                    match ranges.last_mut() {
                        Some(last) if last.1 == from && last.2 == kind => last.1 = to,
                        _ => ranges.push(Highlight(from, to, kind)),
                    }
                }
                until
            }
        };
        position = position.max(until);
        while let Some(span) = spans.next_if(|span| span.start <= position) {
            open.push((span.rank, Reverse(span.end), span.kind));
        }
    }
    Highlights { kinds, ranges }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds_of(language: &str, text: &str) -> Vec<(String, String)> {
        let highlights = highlight(language, text, &AtomicUsize::new(0)).unwrap();
        highlights
            .ranges
            .iter()
            .map(|range| {
                (text[range.0 as usize..range.1 as usize].to_string(), highlights.kinds[range.2 as usize].clone())
            })
            .collect()
    }

    fn has(found: &[(String, String)], text: &str, kind_prefix: &str) -> bool {
        found.iter().any(|(t, k)| t == text && k.starts_with(kind_prefix))
    }

    #[test]
    fn every_built_in_grammar_loads_and_marks_something() {
        let engine = ENGINE.get_or_init(Engine::build);
        assert_eq!(engine.configs.len(), 6, "a query did not compile against its grammar");
        assert!(engine.configs.values().all(|config| config.injections.is_some() || config.kinds.len() > 1));
        for grammar in [Grammar::Rust, Grammar::Markdown, Grammar::MarkdownInline] {
            assert!(engine.configs[&grammar].injections.is_some(), "{grammar:?}: the injection query did not compile");
        }

        let rust = kinds_of("rust", "fn main() { let x = \"s\"; } // done\n");
        assert!(has(&rust, "fn", "keyword"), "{rust:?}");
        assert!(has(&rust, "\"s\"", "string"), "{rust:?}");
        assert!(has(&rust, "// done", "comment"), "{rust:?}");

        let toml = kinds_of("toml", "[package]\nname = \"molf\"\n");
        assert!(has(&toml, "\"molf\"", "string"), "{toml:?}");
        assert!(toml.iter().any(|(t, k)| t.starts_with("name") && k == "property"), "{toml:?}");

        let json = kinds_of("json", "{\"a\": [1, true]}\n");
        assert!(has(&json, "1", "number"), "{json:?}");
        // JSONC is the JSON grammar, and a comment is not an error to it.
        let jsonc = kinds_of("jsonc", "// why\n{\"a\": 1}\n");
        assert!(has(&jsonc, "// why", "comment"), "{jsonc:?}");

        let shell = kinds_of("shell", "#!/bin/sh\nif true; then echo \"hi\"; fi\n");
        assert!(has(&shell, "if", "keyword"), "{shell:?}");
    }

    #[test]
    fn markdown_joins_its_two_grammars_and_the_language_of_a_fence() {
        let text = "# Title\n\nSome *emphasis* here.\n\n```rust\nfn main() {}\n```\n";
        let found = kinds_of("markdown", text);
        assert!(found.iter().any(|(t, k)| t.contains("Title") && k.starts_with("text.title")), "{found:?}");
        assert!(found.iter().any(|(t, k)| t.contains("emphasis") && k.starts_with("text.emphasis")), "{found:?}");
        assert!(has(&found, "fn", "keyword"), "the fenced block is highlighted as Rust: {found:?}");
        assert!(found.iter().all(|(_, k)| k != "none"), "`none` hides what is under it and is not a kind: {found:?}");

        // A quoted paragraph: the `> ` of the second line belongs to the
        // block grammar and must not reach the inline one.
        let quoted = kinds_of("markdown", "> some *emphasis\n> goes* on\n");
        assert!(quoted.iter().any(|(t, k)| t.contains("goes") && k.starts_with("text.emphasis")), "{quoted:?}");
    }

    #[test]
    fn ranges_are_ordered_disjoint_and_inside_the_text() {
        let text = "fn f<'a>(x: &'a str) -> Option<&'a str> { Some(x) } /* é */\n";
        let highlights = highlight("rust", text, &AtomicUsize::new(0)).unwrap();
        let mut end = 0;
        for range in &highlights.ranges {
            assert!(range.0 >= end && range.1 > range.0 && range.1 as usize <= text.len(), "{range:?}");
            assert!(text.is_char_boundary(range.0 as usize) && text.is_char_boundary(range.1 as usize));
            assert!((range.2 as usize) < highlights.kinds.len());
            end = range.1;
        }
    }

    #[test]
    fn an_unknown_language_is_plain_and_a_raised_flag_stops_the_work() {
        let plain = highlight("cobol", "MOVE 1 TO X.", &AtomicUsize::new(0)).unwrap();
        assert!(plain.kinds.is_empty() && plain.ranges.is_empty());
        let plain = highlight(language::PLAIN, "fn main() {}", &AtomicUsize::new(0)).unwrap();
        assert!(plain.ranges.is_empty());

        assert!(highlight("rust", "fn main() {}", &AtomicUsize::new(1)).is_none());
    }
}
