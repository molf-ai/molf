//! Turning the arena the plugin sent into the tree the renderer draws.
//!
//! WIT forbids a type that contains itself, so a snapshot travels flat: a list
//! of nodes plus indices. That is the only place where the flatness is visible
//! — it ends here, once per snapshot, and the renderer never sees an index.
//!
//! Rows are the one interesting case. On the wire a row is just a node among
//! siblings; the renderer wants them gathered into a list, because scrolling
//! and selection belong to the list, not to a single row. So consecutive rows
//! under one parent become one `List`.

use crate::plugin::molf::plugin::ui as w;
use crate::ui;

pub fn tone(t: w::Tone) -> ui::Tone {
    match t {
        w::Tone::Normal => ui::Tone::Normal,
        w::Tone::Dim => ui::Tone::Dim,
        w::Tone::Accent => ui::Tone::Accent,
        w::Tone::Success => ui::Tone::Success,
        w::Tone::Warning => ui::Tone::Warning,
        w::Tone::Danger => ui::Tone::Danger,
    }
}

fn icon(i: w::Icon) -> ui::Icon {
    match i {
        w::Icon::Branch => ui::Icon::Branch,
        w::Icon::Commit => ui::Icon::Commit,
        w::Icon::Plus => ui::Icon::Plus,
        w::Icon::Minus => ui::Icon::Minus,
        w::Icon::Dot => ui::Icon::Dot,
        w::Icon::Check => ui::Icon::Check,
        w::Icon::Undo => ui::Icon::Undo,
        w::Icon::Refresh => ui::Icon::Refresh,
        w::Icon::Trash => ui::Icon::Trash,
        w::Icon::Alert => ui::Icon::Warning,
        w::Icon::ChevronDown => ui::Icon::ChevronDown,
        w::Icon::ChevronRight => ui::Icon::ChevronRight,
        w::Icon::File => ui::Icon::File,
        w::Icon::Folder => ui::Icon::Folder,
        // The host's set has no glyph for these two yet; the nearest
        // neighbours keep the panel readable until it does.
        w::Icon::Search => ui::Icon::Circle,
        w::Icon::Gear => ui::Icon::Circle,
    }
}

fn role(r: w::TextRole) -> ui::TextRole {
    match r {
        w::TextRole::Body => ui::TextRole::Body,
        w::TextRole::Caption => ui::TextRole::Caption,
        w::TextRole::Mono => ui::TextRole::Mono,
        w::TextRole::Heading => ui::TextRole::Heading,
    }
}

fn space(s: w::Space) -> ui::Space {
    match s {
        w::Space::None => ui::Space::None,
        w::Space::Hair => ui::Space::Hair,
        w::Space::Xs => ui::Space::Xs,
        w::Space::Sm => ui::Space::Sm,
        w::Space::Md => ui::Space::Md,
        w::Space::Lg => ui::Space::Lg,
    }
}

fn style(s: &w::Style) -> ui::Style {
    let mut out = match s.dir {
        w::Direction::Row => ui::Style::row(),
        w::Direction::Column => ui::Style::col(),
    };
    out.gap = space(s.gap);
    out.grow = s.grow;
    out.pad = ui::Edges::all(space(s.pad));
    out.border = match s.border {
        w::Border::None => ui::Border::None,
        w::Border::Bottom => ui::Border::Bottom,
    };
    out
}

fn actions(list: &[w::RowAction]) -> Vec<ui::RowAction> {
    list.iter()
        .map(|a| ui::RowAction {
            id: a.id.clone(),
            icon: icon(a.glyph),
            tooltip: a.tooltip.clone(),
            tone: ui::Tone::Normal,
        })
        .collect()
}

pub fn status(s: &w::StatusItem) -> ui::StatusItem {
    ui::StatusItem {
        text: s.text.clone(),
        icon: s.glyph.map(icon),
        tone: tone(s.tone),
        action: s.action.clone(),
    }
}

/// The whole snapshot.
pub fn panel(snap: &w::Snapshot) -> ui::Node {
    node(snap, snap.root, "panel")
}

/// One node and everything under it. `list_id` is the id a row would belong
/// to — a section gives its own, so rows inside "Changes" are addressed as
/// that list.
fn node(snap: &w::Snapshot, index: u32, list_id: &str) -> ui::Node {
    let n = &snap.nodes[index as usize];
    match &n.kind {
        w::Kind::Stack(s) => ui::Node::Stack {
            style: style(s),
            children: children(snap, &n.children, list_id),
        },
        w::Kind::Label(t) => ui::Node::Text {
            value: t.value.clone(),
            role: role(t.role),
            tone: tone(t.tone),
            ellipsis: t.ellipsis,
        },
        w::Kind::Glyph((i, t)) => ui::Node::Icon { icon: icon(*i), tone: tone(*t) },
        w::Kind::Divider => ui::Node::Divider,
        w::Kind::Press(b) => ui::Node::Button {
            id: b.id.clone(),
            label: b.label.clone(),
            icon: b.glyph.map(icon),
            role: ui::ButtonRole::Ghost,
            tone: tone(b.tone),
            enabled: b.enabled,
            tooltip: b.tooltip.clone(),
        },
        w::Kind::Field(f) => ui::Node::Input {
            id: f.id.clone(),
            placeholder: f.placeholder.clone(),
            multiline: f.multiline,
            submit: f.submit.clone(),
        },
        w::Kind::Section(g) => ui::Node::Group {
            id: g.id.clone(),
            title: g.title.clone(),
            badge: g.badge,
            actions: actions(&g.actions),
            open_by_default: g.open,
            children: children(snap, &n.children, &g.id),
        },
        // A lone row outside a list: wrap it, so the renderer still gets a
        // list to own the scrolling and the selection.
        w::Kind::Item(_) => ui::Node::List {
            id: list_id.to_string(),
            rows: vec![row(snap, index)],
            empty: None,
        },
    }
}

/// Children of a container, with consecutive rows gathered into one list.
fn children(snap: &w::Snapshot, kids: &[u32], list_id: &str) -> Vec<ui::Node> {
    let mut out = Vec::new();
    let mut rows: Vec<ui::Row> = Vec::new();

    for &child in kids {
        if matches!(snap.nodes[child as usize].kind, w::Kind::Item(_)) {
            rows.push(row(snap, child));
            continue;
        }
        if !rows.is_empty() {
            out.push(ui::Node::List {
                id: list_id.to_string(),
                rows: std::mem::take(&mut rows),
                empty: None,
            });
        }
        out.push(node(snap, child, list_id));
    }
    if !rows.is_empty() {
        out.push(ui::Node::List { id: list_id.to_string(), rows, empty: None });
    }
    out
}

/// A row: its content is whatever it holds, minus the nested rows, which
/// become its children.
fn row(snap: &w::Snapshot, index: u32) -> ui::Row {
    let n = &snap.nodes[index as usize];
    let w::Kind::Item(r) = &n.kind else {
        unreachable!("row() called on a node that is not a row")
    };

    let mut content: Vec<ui::Node> = Vec::new();
    let mut nested: Vec<ui::Row> = Vec::new();
    for &child in &n.children {
        if matches!(snap.nodes[child as usize].kind, w::Kind::Item(_)) {
            nested.push(row(snap, child));
        } else {
            content.push(node(snap, child, &r.id));
        }
    }

    ui::Row {
        id: r.id.clone(),
        content: match content.len() {
            1 => content.pop().unwrap(),
            _ => ui::Node::Stack { style: ui::Style::row().gap(ui::Space::Xs), children: content },
        },
        checked: r.checked,
        actions: actions(&r.actions),
        children: nested,
        // Expandable with nothing under it yet means the host should ask.
        lazy: r.expandable && !r.open,
        indent: 0,
    }
}
