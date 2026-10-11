//! Adding a computer (D221).

use super::table::Computer;

/// "Add a computer…", or with `change` a new host for that computer.
pub fn open_add(change: Option<Computer>, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let _ = change;
    super::picker_add_computer(window, cx);
}
