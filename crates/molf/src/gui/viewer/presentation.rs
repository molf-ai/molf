//! Daemon bodies become display text in the background, never a second parse.
use gpui::{Context, HighlightStyle, SharedString, Window};
use gpui_component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory, Rope,
};
use molf_proto::{DiffOp, DocumentBody, TextBody};
use std::{ops::Range, rc::Rc, sync::Arc};

#[derive(Default)]
pub struct Presentation {
    pub text: String,
    pub spans: Vec<(Range<usize>, String)>,
    pub changes: Vec<usize>,
}

pub fn prepare(body: &DocumentBody) -> Presentation {
    match body {
        DocumentBody::Text(body) => Presentation {
            text: body.text.clone(),
            spans: spans(body),
            changes: Vec::new(),
        },
        DocumentBody::Diff { old, new, ops } => {
            let mut result = Presentation::default();
            let old_lines: Vec<_> = old
                .text
                .as_ref()
                .map(|body| body.text.split_inclusive('\n').collect())
                .unwrap_or_default();
            let new_lines: Vec<_> = new
                .text
                .as_ref()
                .map(|body| body.text.split_inclusive('\n').collect())
                .unwrap_or_default();
            let mut row = 0;
            for DiffOp(tag, a, n, b, m) in ops {
                if *tag != 0 {
                    result.changes.push(row);
                }
                if *tag == 0 {
                    for i in 0..*n as usize {
                        if let Some(line) = old_lines.get(*a as usize + i) {
                            append(
                                &mut result,
                                Some(*a as usize + i + 1),
                                Some(*b as usize + i + 1),
                                ' ',
                                line,
                            );
                            row += 1;
                        }
                    }
                } else {
                    for i in 0..*n as usize {
                        if let Some(line) = old_lines.get(*a as usize + i) {
                            append(&mut result, Some(*a as usize + i + 1), None, '-', line);
                            row += 1;
                        }
                    }
                    for i in 0..*m as usize {
                        if let Some(line) = new_lines.get(*b as usize + i) {
                            append(&mut result, None, Some(*b as usize + i + 1), '+', line);
                            row += 1;
                        }
                    }
                }
            }
            result
        }
        DocumentBody::Unknown => Presentation::default(),
    }
}

fn append(out: &mut Presentation, old: Option<usize>, new: Option<usize>, tag: char, text: &str) {
    let start = out.text.len();
    let old = old.map(|n| n.to_string()).unwrap_or_default();
    let new = new.map(|n| n.to_string()).unwrap_or_default();
    out.text
        .push_str(&format!("{old:>5} {new:>5} {tag} {text}"));
    if !text.ends_with('\n') {
        out.text.push('\n');
    }
    if tag != ' ' {
        out.spans.push((
            start..out.text.len(),
            if tag == '+' { "string" } else { "comment" }.into(),
        ));
    }
}

fn spans(body: &TextBody) -> Vec<(Range<usize>, String)> {
    body.highlights
        .iter()
        .filter_map(|h| {
            let (start, end) = (h.0 as usize, h.1 as usize);
            if start >= end
                || end > body.text.len()
                || !body.text.is_char_boundary(start)
                || !body.text.is_char_boundary(end)
            {
                return None;
            }
            Some((start..end, body.kinds.get(h.2 as usize)?.clone()))
        })
        .collect()
}

pub fn factory(presentation: Arc<Presentation>) -> InputHighlighterFactory {
    Rc::new(move |_| Some(Box::new(WireSyntax(presentation.clone()))))
}

struct WireSyntax(Arc<Presentation>);
impl InputHighlighter for WireSyntax {
    fn language(&self) -> SharedString {
        "molf-document".into()
    }
    fn update(
        &mut self,
        _: Option<InputEdit>,
        _: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
    }
    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let first = self
            .0
            .spans
            .partition_point(|(span, _)| span.end <= range.start);
        let mut result = Vec::new();
        let mut position = range.start;
        for (span, kind) in &self.0.spans[first..] {
            if span.start >= range.end {
                break;
            }
            let start = span.start.max(position);
            let end = span.end.min(range.end);
            if start > position {
                result.push((position..start, HighlightStyle::default()));
            }
            if end > start {
                result.push((start..end, resolver.style(kind).unwrap_or_default()));
            }
            position = position.max(end);
        }
        if position < range.end {
            result.push((position..range.end, HighlightStyle::default()));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::{DiffSideBody, DiffSideLabel, Highlight};

    #[test]
    fn rejects_invalid_utf8_ranges_and_unknown_capture_ids() {
        let body = TextBody {
            text: "é fn".into(),
            kinds: vec!["keyword".into()],
            highlights: vec![
                Highlight(1, 2, 0),
                Highlight(0, 2, 9),
                Highlight(3, 5, 0),
                Highlight(5, 8, 0),
            ],
            ..Default::default()
        };
        assert_eq!(spans(&body), vec![(3..5, "keyword".into())]);
    }

    #[test]
    fn viewport_styles_cover_gaps_and_clip_to_requested_bytes() {
        struct Resolver;
        impl HighlightStyleResolver for Resolver {
            fn style(&self, _: &str) -> Option<HighlightStyle> {
                None
            }
        }
        let syntax = WireSyntax(Arc::new(Presentation {
            text: "abcdefghijklmnop".into(),
            spans: vec![
                (0..3, "comment".into()),
                (6..10, "keyword".into()),
                (13..16, "string".into()),
            ],
            changes: vec![],
        }));
        let ranges: Vec<_> = syntax
            .styles(&(2..14), &Resolver)
            .into_iter()
            .map(|(range, _)| range)
            .collect();
        assert_eq!(ranges, vec![2..3, 3..6, 6..10, 10..13, 13..14]);
        assert!(syntax.styles(&(5..5), &Resolver).is_empty());
    }

    #[test]
    fn diff_preserves_both_line_numbers_and_change_positions() {
        let side = |label, text: &str| DiffSideBody {
            label,
            version: String::new(),
            absent: false,
            binary: false,
            size: text.len() as u64,
            text: Some(TextBody {
                text: text.into(),
                ..Default::default()
            }),
        };
        let result = prepare(&DocumentBody::Diff {
            old: side(DiffSideLabel::Index, "same\nold\nend\n"),
            new: side(DiffSideLabel::Worktree, "same\né\nextra\nend\n"),
            ops: vec![
                DiffOp(0, 0, 1, 0, 1),
                DiffOp(3, 1, 1, 1, 2),
                DiffOp(0, 2, 1, 3, 1),
            ],
        });
        assert_eq!(result.changes, vec![1]);
        assert_eq!(
            result.text,
            "    1     1   same\n    2       - old\n          2 + é\n          3 + extra\n    3     4   end\n"
        );
        assert_eq!(result.spans.len(), 3);
        for (range, _) in result.spans {
            assert!(result.text.is_char_boundary(range.start));
            assert!(result.text.is_char_boundary(range.end));
        }
    }
}
