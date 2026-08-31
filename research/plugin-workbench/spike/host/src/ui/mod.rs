//! The host's own model of a panel.
//!
//! These are the same shapes the plugin describes, but as ordinary Rust types
//! with no serialisation attached: the snapshot arrives over the component
//! ABI as a flat arena and is turned into this tree once, on the way in
//! (`crate::plugin::convert`). The renderer never sees indices.

pub mod limits;
pub mod node;
pub mod status;
pub mod style;

pub use node::*;
pub use status::*;
pub use style::*;

use limits::LimitError;

/// Check a panel against the caps. The message cap is gone — the snapshot no
/// longer travels as bytes we count — but the ones that matter for a frame
/// remain: a tree replayed every frame is the frame budget.
pub fn validate_panel(panel: &Node) -> Result<(), LimitError> {
    let mut count = 0usize;
    let depth = measure(panel, 1, &mut count)?;
    if count > limits::MAX_NODES {
        return Err(LimitError::TooManyNodes { got: count });
    }
    if depth > limits::MAX_DEPTH {
        return Err(LimitError::TooDeep { got: depth });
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

