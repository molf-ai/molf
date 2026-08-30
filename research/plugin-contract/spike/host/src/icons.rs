//! Icons. A closed set — the plugin picks from it instead of bringing its own
//! file.
//!
//! In the spike they are drawn as glyphs rather than svg: the spike checks the
//! contract, not the presentation. What matters here is something else — that
//! the set is **closed**: a plugin's icon cannot differ in density, alignment
//! or colour from the application's own icon, because the application is what
//! draws it.

use molf_contract::Icon;

pub fn glyph(icon: Icon) -> &'static str {
    match icon {
        Icon::Plus => "+",
        Icon::Minus => "−",
        Icon::Check => "✓",
        Icon::Cross => "✕",
        Icon::Dot => "●",
        Icon::Circle => "○",
        Icon::Branch => "⑂",
        Icon::Commit => "◆",
        Icon::File => "▤",
        Icon::Folder => "▣",
        Icon::Refresh => "⟳",
        Icon::Undo => "↺",
        Icon::ChevronRight => "›",
        Icon::ChevronDown => "⌄",
        Icon::Warning => "!",
        Icon::Trash => "␡",
    }
}
