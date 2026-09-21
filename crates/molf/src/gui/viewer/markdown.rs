//! Neutralize active resources before passing Markdown to the native widget.
use markdown::{ParseOptions, mdast::Node};
use std::path::{Component, Path, PathBuf};

pub struct Prepared {
    pub text: String,
    pub images: bool,
}

pub fn prepare(source: &str) -> Prepared {
    // CommonMark HTML needs '<' and images need '!['. Without either,
    // there is nothing to neutralize; avoid building a second full AST before
    // TextView parses the same document for rendering.
    if !source.contains('<') && !source.contains("![") {
        return Prepared { text: source.to_owned(), images: false };
    }
    let Ok(tree) = markdown::to_mdast(source, &ParseOptions::gfm()) else {
        return Prepared {
            text: literal(source),
            images: false,
        };
    };
    let mut replacements = Vec::new();
    let mut images = false;
    collect(&tree, source, &mut replacements, &mut images);
    let mut text = source.to_string();
    for (range, replacement) in replacements.into_iter().rev() {
        text.replace_range(range, &replacement);
    }
    Prepared { text, images }
}

fn collect(
    node: &Node,
    source: &str,
    replacements: &mut Vec<(std::ops::Range<usize>, String)>,
    images: &mut bool,
) {
    if matches!(
        node,
        Node::Html(_) | Node::Image(_) | Node::ImageReference(_)
    ) {
        *images |= matches!(node, Node::Image(_) | Node::ImageReference(_));
        if let Some(position) = node.position() {
            let range = position.start.offset..position.end.offset;
            if let Some(raw) = source.get(range.clone()) {
                replacements.push((range, literal(raw)));
            }
        }
        return;
    }
    if let Some(children) = node.children() {
        for child in children {
            collect(child, source, replacements, images);
        }
    }
}

fn literal(text: &str) -> String {
    // Escaping every Markdown punctuation character prevents a second parse
    // from interpreting HTML, nested image syntax or a reference definition.
    text.chars()
        .flat_map(|c| {
            if c.is_ascii_punctuation() {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    External(String),
    File(PathBuf),
    Fragment(String),
    Unsupported,
}

pub fn link(current: &Path, url: &str) -> Link {
    if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:") {
        return Link::External(url.to_string());
    }
    if let Some(fragment) = url.strip_prefix('#') {
        return Link::Fragment(fragment.to_string());
    }
    let path = url.split('#').next().unwrap_or(url);
    let Ok(path) = decode(path) else {
        return Link::Unsupported;
    };
    if path.is_empty()
        || path.starts_with('/')
        || path.contains(':')
        || path.contains('\\')
        || path.contains('\0')
    {
        return Link::Unsupported;
    }
    let joined = current.parent().unwrap_or(Path::new("")).join(path);
    let mut normalized = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::Normal(name) => normalized.push(name),
            Component::CurDir => {}
            Component::ParentDir if normalized.pop() => {}
            _ => return Link::Unsupported,
        }
    }
    Link::File(normalized)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentLink {
    pub label: String,
    pub url: String,
}

/// Read destinations from the syntax tree, never from code or image text.
pub fn links(source: &str) -> Vec<DocumentLink> {
    let Ok(tree) = markdown::to_mdast(source, &ParseOptions::gfm()) else { return Vec::new(); };
    fn definitions(node: &Node, into: &mut std::collections::HashMap<String, String>) {
        if let Node::Definition(definition) = node {
            into.entry(definition.identifier.clone()).or_insert_with(|| definition.url.clone());
        }
        if let Some(children) = node.children() { for child in children { definitions(child, into); } }
    }
    fn visit(node: &Node, definitions: &std::collections::HashMap<String, String>, into: &mut Vec<DocumentLink>) {
        let url = match node {
            Node::Link(link) => Some(link.url.clone()),
            Node::LinkReference(link) => definitions.get(&link.identifier).cloned(),
            _ => None,
        };
        if let Some(url) = url {
            let label = node.to_string();
            into.push(DocumentLink { label: if label.is_empty() { url.clone() } else { label }, url });
            return;
        }
        if let Some(children) = node.children() { for child in children { visit(child, definitions, into); } }
    }
    let mut definitions_map = std::collections::HashMap::new();
    definitions(&tree, &mut definitions_map);
    let mut result = Vec::new();
    visit(&tree, &definitions_map, &mut result);
    result
}

fn decode(value: &str) -> Result<String, ()> {
    let mut bytes = Vec::new();
    let mut input = value.as_bytes().iter().copied();
    while let Some(b) = input.next() {
        if b == b'%' {
            let a = (input.next().ok_or(())? as char).to_digit(16).ok_or(())?;
            let b = (input.next().ok_or(())? as char).to_digit(16).ok_or(())?;
            bytes.push((a * 16 + b) as u8);
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_html_or_images_survive_the_second_parse() {
        let source = "# Heading\n\nText **strong** ![remote](https://host/image.png) ![local][pic]\n\n[pic]: local.png\n\n<img src='https://host/hidden'>\n\n<script>alert(1)</script>\n";
        let prepared = prepare(source);
        assert!(prepared.images);
        fn inspect(node: &Node) {
            assert!(!matches!(
                node,
                Node::Html(_) | Node::Image(_) | Node::ImageReference(_)
            ));
            if let Some(children) = node.children() {
                for child in children {
                    inspect(child);
                }
            }
        }
        inspect(&markdown::to_mdast(&prepared.text, &ParseOptions::gfm()).unwrap());
        assert!(prepared.text.contains("**strong**"));
        assert!(prepared.text.starts_with("# Heading"));
    }
    #[test]
    fn resource_free_markdown_is_passed_through_exactly() {
        let source = "# Heading\n\n[link](next.md) **bold** `code` &lt;img src=x&gt;\n";
        let prepared = prepare(source);
        assert_eq!(prepared.text, source);
        assert!(!prepared.images);
    }
    #[test]
    fn resources_nested_in_links_and_lists_still_get_neutralized() {
        let source = "- [![nested][pic]](page.md)\n\n[pic]: local.png\n\n<!-- hidden -->\n";
        let prepared = prepare(source);
        assert!(prepared.images);
        assert!(prepared.text.contains("\\!\\[nested"));
        assert!(prepared.text.contains("\\<\\!\\-\\-"));
    }
    #[test]
    fn link_picker_includes_references_but_not_code_or_images() {
        let found = links("[One **bold**](one.md) [Two][ref] ![image](image.png) ` [code](code.md)`\n\n[ref]: two.md\n");
        assert_eq!(found, vec![DocumentLink { label: "One bold".into(), url: "one.md".into() }, DocumentLink { label: "Two".into(), url: "two.md".into() }]);
    }
    #[test]
    fn relative_links_stay_at_the_document_host_and_root() {
        let current = Path::new("docs/start.md");
        assert_eq!(
            link(current, "../guide%20one.md"),
            Link::File("guide one.md".into())
        );
        assert_eq!(link(current, "%2e%2e/%2e%2e/secret"), Link::Unsupported);
        assert_eq!(link(current, "file:///tmp/local"), Link::Unsupported);
        assert_eq!(link(current, "javascript:alert(1)"), Link::Unsupported);
        assert_eq!(link(current, "//host/image"), Link::Unsupported);
        assert_eq!(link(current, "#heading"), Link::Fragment("heading".into()));
        assert_eq!(
            link(current, "https://example.test"),
            Link::External("https://example.test".into())
        );
    }
}

#[cfg(test)]
mod widget_tests {
    use gpui::{
        Context, Entity, IntoElement, Render, StyleRefinement, TestAppContext, Window, div,
        prelude::*,
    };
    use gpui_component::{
        Root,
        text::{TextView, TextViewState},
    };

    struct Content(Entity<TextViewState>);
    impl Render for Content {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(TextView::new(&self.0).selectable(true).scrollable(true))
        }
    }
    struct Container {
        content: Entity<Content>,
        cached: bool,
    }
    impl Render for Container {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let content = if self.cached {
                self.content
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            } else {
                self.content.clone().into_any_element()
            };
            div().size_full().child(content)
        }
    }
    #[gpui::test]
    fn native_widget_selection_survives_frames(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        for cached in [false, true] {
            let (root, cx) = cx.add_window_view(|window, cx| {
                let text = cx.new(|cx| TextViewState::markdown("# Hello\n\nWorld\n", cx));
                let content = cx.new(|_| Content(text));
                let wrapper = cx.new(|_| Container { content, cached });
                Root::new(wrapper, window, cx)
            });
            let text = root.read_with(cx, |root, cx| {
                root.view()
                    .clone()
                    .downcast::<Container>()
                    .unwrap()
                    .read(cx)
                    .content
                    .read(cx)
                    .0
                    .clone()
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            text.update(cx, |text, cx| text.select_all(cx));
            for _ in 0..4 {
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(50));
                cx.update(|window, cx| {
                    let _ = window.draw(cx);
                });
                cx.run_until_parked();
            }
            let selected = text.read_with(cx, |text, _| text.selected_text());
            assert_eq!(selected, "Hello\nWorld\n", "cached={cached}");
        }
    }
}
