//! Component-model twin of `core-guest`: same 20-node panel, same host call,
//! but the layout is done by the Canonical ABI and there is no codec at all.

wit_bindgen::generate!({
    path: "../../wit",
    world: "plugin",
});

use molf::skeptic::host::http_request;
use molf::skeptic::ui::{Kind, Node};

fn leaf(kind: Kind, text: &str, id: Option<&str>) -> Node {
    Node { kind, text: Some(text.to_string()), id: id.map(|s| s.to_string()), children: Vec::new() }
}

fn panel() -> Snapshot {
    let mut nodes: Vec<Node> = Vec::with_capacity(20);
    nodes.push(Node { kind: Kind::Stack, text: None, id: None, children: vec![1, 5, 6, 18] });
    nodes.push(Node { kind: Kind::Tabs, text: None, id: Some("tabs".into()), children: vec![2, 3, 4] });
    nodes.push(leaf(Kind::Text, "To review", Some("tab-review")));
    nodes.push(leaf(Kind::Text, "Mine", Some("tab-mine")));
    nodes.push(leaf(Kind::Text, "All", Some("tab-all")));
    nodes.push(leaf(Kind::Field, "filter", Some("filter")));
    nodes.push(Node { kind: Kind::Items, text: None, id: Some("prs".into()), children: (7..18).collect() });
    for i in 0..11u32 {
        nodes.push(Node {
            kind: Kind::Row,
            text: Some(format!("#{} Fix the thing that broke in the daemon", 1200 + i)),
            id: Some(format!("pr-{}", 1200 + i)),
            children: Vec::new(),
        });
    }
    nodes.push(Node { kind: Kind::Badge, text: Some("rate limit 4931/5000".into()), id: None, children: vec![] });
    nodes.push(Node { kind: Kind::Progress, text: Some("47".into()), id: None, children: vec![] });
    Snapshot { nodes, root: 0 }
}

struct Plugin;

impl Guest for Plugin {
    fn render() -> Snapshot {
        panel()
    }
    fn fetch(req: String) -> String {
        http_request(&req)
    }
}

export!(Plugin);
