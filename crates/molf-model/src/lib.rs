//! The workspace model: layout trees, projects and the state snapshot.
//!
//! Nothing here knows about GPUI, a pty or a pixel. That is the point: the
//! interface renders this, the state writer serialises this, and the tests
//! exercise this without a window.

pub mod layout;
pub mod project;
pub mod state;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TabId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PaneId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WindowId(pub u64);

/// Where a dock sits on its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

impl DockSide {
    pub const ALL: [DockSide; 3] = [DockSide::Left, DockSide::Right, DockSide::Bottom];
}

/// A panel that can live in a dock. A closed set for now; a plugin's panel
/// would be one more variant carrying its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PanelKind {
    Projects,
    Git,
}

impl PanelKind {
    pub const ALL: [PanelKind; 2] = [PanelKind::Projects, PanelKind::Git];
}

/// One dock: open or not, and the panels stacked in it, each with the size it
/// takes along the dock's axis. All of them are visible at once — a stack, not
/// a tab strip — which is what the owner asked for and what Zed does not do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dock {
    pub open: bool,
    /// Width for left/right, height for bottom.
    pub size: f32,
    pub panels: Vec<PanelKind>,
}

impl Default for Dock {
    fn default() -> Self {
        Self { open: false, size: 300.0, panels: Vec::new() }
    }
}

/// The three docks of a window.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Docks {
    pub left: Dock,
    pub right: Dock,
    pub bottom: Dock,
}

impl Docks {
    pub fn get(&self, side: DockSide) -> &Dock {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
            DockSide::Bottom => &self.bottom,
        }
    }

    pub fn get_mut(&mut self, side: DockSide) -> &mut Dock {
        match side {
            DockSide::Left => &mut self.left,
            DockSide::Right => &mut self.right,
            DockSide::Bottom => &mut self.bottom,
        }
    }

    pub fn side_of(&self, panel: PanelKind) -> Option<DockSide> {
        DockSide::ALL.into_iter().find(|side| self.get(*side).panels.contains(&panel))
    }

    /// The one mutator for "where does this panel live". Nothing goes through
    /// settings observers the way Zed's docks migrate themselves.
    pub fn move_panel(&mut self, panel: PanelKind, to: DockSide) {
        for side in DockSide::ALL {
            let dock = self.get_mut(side);
            dock.panels.retain(|p| *p != panel);
            // A dock with nothing in it is not a dock, it is a blank strip
            // that still takes its width — found by dragging the only panel
            // out of one.
            if dock.panels.is_empty() {
                dock.open = false;
            }
        }
        let dock = self.get_mut(to);
        dock.panels.push(panel);
        dock.open = true;
    }

    /// Show the panel's dock if it is hidden, hide it if this panel is already
    /// the visible thing there. A panel that lives nowhere yet goes to `default`.
    pub fn toggle_panel(&mut self, panel: PanelKind, default: DockSide) {
        match self.side_of(panel) {
            Some(side) => {
                let dock = self.get_mut(side);
                dock.open = !dock.open;
            }
            None => self.move_panel(panel, default),
        }
    }

    pub fn toggle_dock(&mut self, side: DockSide) {
        let dock = self.get_mut(side);
        dock.open = !dock.open;
    }

    pub fn visible_panels(&self, side: DockSide) -> &[PanelKind] {
        let dock = self.get(side);
        if dock.open { &dock.panels } else { &[] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_the_last_panel_out_closes_the_dock_it_left() {
        let mut docks = Docks::default();
        docks.move_panel(PanelKind::Projects, DockSide::Left);
        docks.move_panel(PanelKind::Git, DockSide::Right);
        assert!(docks.left.open && docks.right.open);
        docks.move_panel(PanelKind::Projects, DockSide::Right);
        assert!(!docks.left.open, "the emptied dock closed");
        assert_eq!(docks.right.panels, vec![PanelKind::Git, PanelKind::Projects]);
        assert_eq!(docks.side_of(PanelKind::Projects), Some(DockSide::Right));
    }
}
