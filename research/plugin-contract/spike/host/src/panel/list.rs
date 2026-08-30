//! Drawing a list.
//!
//! It was moved into its own module not for the sake of tidiness but for the
//! sake of one future change: **virtualisation will appear here and nowhere
//! else** once it is needed.
//!
//! Right now there is none, and that is a conclusion drawn from measurements
//! rather than laziness: a panel of 219 nodes is built in 130–600 µs, and a
//! 128 KiB message cap at ~400 bytes per row physically cannot let through
//! more than about three hundred rows per section. Building virtualisation
//! today would be designing for a rainy day.
//!
//! The threshold at which it does have to be built: a panel frame costing more
//! than 2 ms, or a list longer than three hundred rows (which becomes possible
//! once paging arrives). At that point the tree is flattened into an index of
//! visible rows, and `uniform_list` draws only the visible range — as Zed's
//! git panel does.

use molf_contract::Row;

use super::ui_state::UiState;

/// The rows in the order the human sees them, expansion taken into account.
///
/// It already returns a flat list — that is the shape virtualisation will
/// require, so the switch will not force any change on the calling code.
pub fn visible<'a>(list: &str, rows: &'a [Row], ui: &UiState) -> Vec<(&'a Row, u8)> {
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push((row, row.indent));
        if ui.is_expanded(list, &row.id) {
            for child in &row.children {
                out.push((child, child.indent.max(1)));
            }
        }
    }
    out
}
