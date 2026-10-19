//! One bounded transcript read at an attention transition (D423).

use serde_json::Value;
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const TAIL_BYTES: u64 = 64 * 1024;

pub fn read(path: &Path) -> Option<String> {
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    let bytes = if start > 0 { &bytes[bytes.iter().position(|b| *b == b'\n')? + 1..] } else { &bytes };
    extract(bytes)
}

fn extract(bytes: &[u8]) -> Option<String> {
    // A trailing partial JSONL record is ignored, including partial UTF-8.
    for line in bytes.split(|b| *b == b'\n').rev() {
        let Ok(value) = serde_json::from_slice::<Value>(line) else { continue };
        if value["type"] != "assistant" || value["isSidechain"] == true || value["isApiErrorMessage"] == true {
            continue;
        }
        let content = &value["message"]["content"];
        if let Some(text) = content.as_str().and_then(preview) {
            return Some(text);
        }
        if let Some(blocks) = content.as_array() {
            for block in blocks {
                if block["type"] == "text" {
                    if let Some(text) = block["text"].as_str().and_then(preview) {
                        return Some(text);
                    }
                }
            }
        }
    }
    None
}

fn preview(text: &str) -> Option<String> {
    let tree = markdown::to_mdast(text, &markdown::ParseOptions::gfm()).ok()?;
    let mut plain = String::new();
    plain_text(&tree, &mut plain, 0);
    plain
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|line| !line.is_empty())
        .map(|line| line.chars().filter(|c| !c.is_control()).take(140).collect())
}

fn plain_text(node: &markdown::mdast::Node, out: &mut String, depth: usize) {
    use markdown::mdast::Node;
    if depth > 64 {
        return;
    }
    match node {
        Node::Text(text) => out.push_str(&text.value),
        Node::InlineCode(code) => out.push_str(&code.value),
        Node::Code(code) => {
            out.push_str(&code.value);
            out.push('\n');
        }
        Node::Image(image) => out.push_str(&image.alt),
        Node::ImageReference(image) => out.push_str(&image.alt),
        Node::Break(_) => out.push('\n'),
        _ => {
            if let Some(children) = node.children() {
                for child in children {
                    plain_text(child, out, depth + 1);
                }
                if matches!(node, Node::Paragraph(_) | Node::Heading(_) | Node::ListItem(_) | Node::TableRow(_)) {
                    out.push('\n');
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_ignores_tools_subagents_errors_and_partial_lines() {
        let fixture = include_bytes!("../tests/fixtures/claude-transcript-2.1.295.jsonl");
        assert_eq!(extract(fixture).as_deref(), Some("Fixed. An empty input now parses to an empty list:"));
    }

    #[test]
    fn markdown_whitespace_and_unicode_are_bounded() {
        assert_eq!(
            preview("\n---\n## **Fixed** [the test](https://example.test) with `Rust`\t now").as_deref(),
            Some("Fixed the test with Rust now")
        );
        assert_eq!(preview("`foo_bar` &amp; ~~old~~ **new**").as_deref(), Some("foo_bar & old new"));
        let text = "🦀é".repeat(100);
        let result = preview(&text).unwrap();
        assert_eq!(result.chars().count(), 140);
        assert!(text.starts_with(&result));
    }

    #[test]
    fn only_the_bounded_tail_is_read() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut bytes = vec![b'x'; TAIL_BYTES as usize * 2];
        bytes.extend_from_slice(b"\n{\"type\":\"assistant\",\"message\":{\"content\":\"**Final** line\"}}\n");
        std::fs::write(file.path(), bytes).unwrap();
        assert_eq!(read(file.path()).as_deref(), Some("Final line"));
    }
}
