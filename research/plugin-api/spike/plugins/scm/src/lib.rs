//! Source Control panel, written straight against the generated bindings.
//!
//! This file exists to show what the raw contract costs an author: the arena is
//! built by hand, ids are strings, and the answer is assembled node by node.
//! The SDK is what removes all of it — compare with `plugins/scm-sdk`.

wit_bindgen::generate!({
    path: "../../wit",
    world: "plugin",
});

use molf::plugin::host;
use molf::plugin::ui::{
    Border, Button, Kind, Node, Row, Snapshot, Space, Style, Text, TextRole, Tone,
};

struct Component;

/// Push a node into the arena and hand back its index.
fn push(nodes: &mut Vec<Node>, kind: Kind, children: Vec<u32>) -> u32 {
    nodes.push(Node { kind, children });
    (nodes.len() - 1) as u32
}

fn label(nodes: &mut Vec<Node>, value: &str, tone: Tone) -> u32 {
    push(
        nodes,
        Kind::Label(Text {
            value: value.to_string(),
            role: TextRole::Body,
            tone,
            ellipsis: true,
        }),
        vec![],
    )
}

fn panel(branch: &str, changes: &[(char, String)], error: Option<&str>) -> Snapshot {
    let mut nodes = Vec::new();

    let head = {
        let b = label(&mut nodes, branch, Tone::Accent);
        let refresh = push(
            &mut nodes,
            Kind::Press(Button {
                id: "refresh".into(),
                label: None,
                glyph: Some(molf::plugin::ui::Icon::Refresh),
                tone: Tone::Normal,
                enabled: true,
                tooltip: None,
            }),
            vec![],
        );
        push(
            &mut nodes,
            Kind::Stack(Style {
                dir: molf::plugin::ui::Direction::Row,
                gap: Space::Xs,
                grow: false,
                pad: Space::Sm,
                border: Border::Bottom,
            }),
            vec![b, refresh],
        )
    };

    let mut kids = vec![head];
    if let Some(err) = error {
        kids.push(label(&mut nodes, err, Tone::Danger));
    }
    for (code, path) in changes {
        let text = label(&mut nodes, path, Tone::Normal);
        let row = push(
            &mut nodes,
            Kind::Item(Row {
                id: format!("f:{path}"),
                actions: vec![],
                checked: None,
                expandable: false,
                open: false,
            }),
            vec![text],
        );
        let _ = code;
        kids.push(row);
    }

    let root = push(
        &mut nodes,
        Kind::Stack(Style {
            dir: molf::plugin::ui::Direction::Column,
            gap: Space::None,
            grow: true,
            pad: Space::None,
            border: Border::None,
        }),
        kids,
    );
    Snapshot { nodes, root }
}

fn git(args: &[&str]) -> Result<String, String> {
    let out = host::run("git", &args.iter().map(|s| s.to_string()).collect::<Vec<_>>())?;
    if out.code != 0 {
        return Err(out.stderr.lines().next().unwrap_or("git failed").to_string());
    }
    Ok(out.stdout)
}

/// Read the branch and the working tree — top to bottom, because the host
/// functions are ordinary calls.
fn load() -> Snapshot {
    let branch = match git(&["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(s) => s.trim().to_string(),
        Err(e) => return panel("?", &[], Some(&e)),
    };
    let status = match git(&["-c", "core.quotepath=false", "status", "--porcelain=v1"]) {
        Ok(s) => s,
        Err(e) => return panel(&branch, &[], Some(&e)),
    };
    let changes: Vec<(char, String)> = status
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| (l.chars().next().unwrap_or(' '), l[3..].to_string()))
        .collect();
    panel(&branch, &changes, None)
}

impl Guest for Component {
    fn handle(ev: Event) -> View {
        let panel = match ev {
            Event::Activate | Event::Action(_) => load(),
            Event::Select(row) => {
                host::notify(&format!("selected {row}"), Tone::Dim);
                load()
            }
            // Rows here carry no actions, checkboxes or expansion.
            Event::RowAction(_) | Event::Toggle(_) | Event::Expand(_) => load(),
        };
        View { panel, status: None }
    }
}

export!(Component);
