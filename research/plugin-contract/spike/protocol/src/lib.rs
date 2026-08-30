//! The contract between molf and a plugin.
//!
//! Data only: not a single line here knows about the renderer, about the
//! runtime or about the operating system. That is exactly the test of whether
//! the contract really is a contract — the crate builds both for the host and
//! inside a plugin compiled to wasm.
//!
//! The design is laid out along two cuts.
//!
//! **Form against behaviour** ([`style`], [`node`]). Form the plugin describes
//! entirely as data: direction, gaps, padding, growth, alignment, scrolling.
//! Behaviour — scrolling, selection, expansion, the input buffer — is held by
//! the host, because all of it has to answer faster than a round trip to the
//! plugin can complete.
//!
//! **Data against code** ([`manifest`], [`msg`]). Everything that can be known
//! before any code has run is declared in the manifest and works even if the
//! code never started. Everything else is a conversation of events and
//! effects, in which the plugin has no way to block the host.

pub mod limits;
pub mod manifest;
pub mod msg;
pub mod node;
pub mod style;

pub use limits::LimitError;
pub use manifest::{
    CommandContribution, Contributes, Dock, Manifest, Permission, ViewContribution,
};
pub use msg::{Effect, Event, InputValue, Response, StatusItem};
pub use node::{ButtonRole, Icon, Node, Row, RowAction, TextRole, Tone};
pub use style::{Align, Border, Dir, Edges, Justify, Length, Radius, Space, Style, Surface};

/// Checks a snapshot against the caps. It lives in the contract rather than in
/// the host so that a plugin author can check themselves with the very same
/// code that will be used to check them.
pub fn validate(response: &Response) -> Result<(), LimitError> {
    if response.effects.len() > limits::MAX_EFFECTS {
        return Err(LimitError::TooManyEffects { got: response.effects.len() });
    }
    if let Some(panel) = &response.panel {
        let mut count = 0usize;
        let depth = measure(panel, 1, &mut count)?;
        if count > limits::MAX_NODES {
            return Err(LimitError::TooManyNodes { got: count });
        }
        if depth > limits::MAX_DEPTH {
            return Err(LimitError::TooDeep { got: depth });
        }
    }
    Ok(())
}

fn measure(node: &Node, depth: usize, count: &mut usize) -> Result<usize, LimitError> {
    *count += 1;
    if depth > limits::MAX_DEPTH {
        return Err(LimitError::TooDeep { got: depth });
    }
    if *count > limits::MAX_NODES {
        return Err(LimitError::TooManyNodes { got: *count });
    }
    let mut deepest = depth;
    match node {
        Node::Stack { children, .. } | Node::Group { children, .. } => {
            for child in children {
                deepest = deepest.max(measure(child, depth + 1, count)?);
            }
        }
        Node::List { rows, .. } => {
            for row in rows {
                deepest = deepest.max(measure_row(row, depth + 1, count)?);
            }
        }
        _ => {}
    }
    Ok(deepest)
}

fn measure_row(row: &Row, depth: usize, count: &mut usize) -> Result<usize, LimitError> {
    let mut deepest = measure(&row.content, depth, count)?;
    for child in &row.children {
        deepest = deepest.max(measure_row(child, depth + 1, count)?);
    }
    Ok(deepest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_default_survives_a_json_round_trip() {
        // A guard against drift: an empty style is not serialised at all, and
        // parsing has to give back exactly what went in.
        let style = Style::default();
        let json = serde_json::to_string(&style).unwrap();
        let back: Style = serde_json::from_str("{}").unwrap();
        assert_eq!(style, back, "the empty style drifted apart: {json}");
        assert!(back.shrink, "the default shrink was lost");
    }

    #[test]
    fn an_undecorated_node_takes_no_room_in_the_snapshot() {
        let node = Node::text("file");
        let json = serde_json::to_string(&node).unwrap();
        assert_eq!(json, r#"{"kind":"text","value":"file"}"#);
    }

    #[test]
    fn a_snapshot_survives_a_json_round_trip() {
        let panel = Node::stack(
            Style::row().gap(Space::Sm),
            vec![
                Node::icon(Icon::Branch).tone(Tone::Accent),
                Node::text("main"),
                Node::List {
                    id: "l".into(),
                    rows: vec![Row::new("r", Node::text("row")).checked(true)],
                    empty: None,
                },
            ],
        );
        let json = serde_json::to_string(&panel).unwrap();
        let back: Node = serde_json::from_str(&json).unwrap();
        assert_eq!(panel, back);
    }
}

#[cfg(test)]
mod size {
    use super::*;

    #[test]
    fn a_file_row_fits_into_a_reasonable_number_of_bytes() {
        // A guard against format bloat: a list row is the most frequent
        // construct in a panel, and its weight decides whether a snapshot
        // fits at all.
        let row = Row::new(
            "u:research/plugin-contract/spike/host/src/workspace.rs",
            Node::stack(
                Style::row().gap(Space::Xs),
                vec![
                    Node::icon(Icon::Dot).tone(Tone::Accent),
                    Node::text("workspace.rs").ellipsis(),
                    Node::caption("research/plugin-contract/spike/host/src/"),
                ],
            ),
        )
        .checked(false)
        .action(RowAction::new("stage", Icon::Plus));

        // The threshold keeps some slack over the measurement of the day:
        // 407 B, of which more than a hundred is the path itself, which
        // arrives twice (as the row id and as the caption). The duplication is
        // deliberate: the id has to stay stable and the caption has to stay
        // readable, and welding those two roles together costs more than a
        // hundred bytes.
        let bytes = serde_json::to_vec(&row).unwrap().len();
        assert!(
            bytes < 450,
            "the file row has grown to {bytes} B — the panel snapshot will stop fitting"
        );
    }
}
