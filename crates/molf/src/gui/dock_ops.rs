//! What molf asks of the dock in the centre region: which group a tab is in,
//! which tab comes next, which group lies in a direction (W24).
//!
//! Directions are by geometry — the nearest group whose edge faces ours — and
//! not by the order of the split tree: in a 2×1+1 layout "right" from the
//! lower left pane is the pane on the right, not the pane above.

use std::collections::HashMap;

use gpui::{App, Bounds, Pixels, Window};
use gpui_component::dock::{DockArea, DockPlacement, InsertTarget, NodeId, PaneRef, PanelId};
use molf_keymap::registry::Direction;

pub struct Group {
    pub node: NodeId,
    pub panels: Vec<PanelId>,
    pub active: usize,
}

/// The centre group holding a panel.
pub fn group_of(dock: &DockArea, panel: PanelId) -> Option<Group> {
    let tree = dock.layout(DockPlacement::Center)?;
    let node = tree.find_panel_node(panel)?;
    match tree.find_node(node)?.kind() {
        PaneRef::Tabs { panels, active_ix } => Some(Group { node, panels: panels.to_vec(), active: active_ix }),
        _ => None,
    }
}

pub fn group_at(dock: &DockArea, node: NodeId) -> Option<Group> {
    match dock.layout(DockPlacement::Center)?.find_node(node)?.kind() {
        PaneRef::Tabs { panels, active_ix } => Some(Group { node, panels: panels.to_vec(), active: active_ix }),
        _ => None,
    }
}

/// Makes a panel the active tab of its group without moving it: the dock's
/// one verb is "move", so it is moved to where it already is.
pub fn activate(dock: &mut DockArea, panel: PanelId, window: &mut Window, cx: &mut gpui::Context<DockArea>) {
    let Some(group) = group_of(dock, panel) else { return };
    let Some(ix) = group.panels.iter().position(|p| *p == panel) else { return };
    dock.move_panel(panel, InsertTarget::Tabs { node: group.node, ix: Some(ix), activate: true }, window, cx);
    // Moving to the same slot selects the panel, but does not transfer the
    // keyboard focus from the old tab. A hidden terminal cannot dispatch keys.
    if let Some(panel) = dock.panel(panel) {
        window.focus(&panel.focus_handle(cx), cx);
    }
}

/// Moves a tab within its strip. `to` is an index into the strip as it is now.
pub fn reorder(dock: &mut DockArea, panel: PanelId, to: usize, window: &mut Window, cx: &mut gpui::Context<DockArea>) {
    let Some(group) = group_of(dock, panel) else { return };
    dock.move_panel(panel, InsertTarget::Tabs { node: group.node, ix: Some(to), activate: true }, window, cx);
}

/// The group that lies in a direction from `from`, judged by where the groups
/// actually are on screen.
pub fn neighbour<K: Copy + Eq + std::hash::Hash>(bounds: &HashMap<K, Bounds<Pixels>>, live: &[K], from: K, direction: Direction) -> Option<K> {
    let here = bounds.get(&from)?;
    let centre = |b: &Bounds<Pixels>| (f32::from(b.origin.x + b.size.width / 2.), f32::from(b.origin.y + b.size.height / 2.));
    let (left, right) = (f32::from(here.origin.x), f32::from(here.origin.x + here.size.width));
    let (top, bottom) = (f32::from(here.origin.y), f32::from(here.origin.y + here.size.height));
    let (cx_here, cy_here) = centre(here);
    live.iter()
        .filter(|node| **node != from)
        .filter_map(|node| bounds.get(node).map(|b| (*node, b)))
        .filter_map(|(node, other)| {
            let (o_left, o_right) = (f32::from(other.origin.x), f32::from(other.origin.x + other.size.width));
            let (o_top, o_bottom) = (f32::from(other.origin.y), f32::from(other.origin.y + other.size.height));
            let (ox, oy) = centre(other);
            // A pixel of slack: neighbours share a resize handle, not an edge.
            let slack = 2.0;
            // How far the facing edge is, and how far off-axis the centre is.
            let (gap, drift, overlaps) = match direction {
                Direction::Right => (o_left - right, (oy - cy_here).abs(), o_top < bottom && o_bottom > top),
                Direction::Left => (left - o_right, (oy - cy_here).abs(), o_top < bottom && o_bottom > top),
                Direction::Down => (o_top - bottom, (ox - cx_here).abs(), o_left < right && o_right > left),
                Direction::Up => (top - o_bottom, (ox - cx_here).abs(), o_left < right && o_right > left),
            };
            (gap >= -slack && overlaps).then_some((node, gap, drift))
        })
        .min_by(|a, b| (a.1, a.2).partial_cmp(&(b.1, b.2)).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(node, _, _)| node)
}

pub fn center_groups(dock: &DockArea) -> Vec<NodeId> {
    let Some(tree) = dock.layout(DockPlacement::Center) else { return Vec::new() };
    let mut out = Vec::new();
    tree.root().walk(&mut |node| {
        if matches!(node.kind(), PaneRef::Tabs { .. }) {
            out.push(node.id());
        }
    });
    out
}

pub fn placement(direction: Direction) -> gpui_component::Placement {
    match direction {
        Direction::Up => gpui_component::Placement::Top,
        Direction::Down => gpui_component::Placement::Bottom,
        Direction::Left => gpui_component::Placement::Left,
        Direction::Right => gpui_component::Placement::Right,
    }
}

/// What to focus to be "in" a group: its active panel.
pub fn group_focus(dock: &DockArea, node: NodeId, cx: &App) -> Option<gpui::FocusHandle> {
    let group = group_at(dock, node)?;
    let panel = group.panels.get(group.active).and_then(|id| dock.panel(*id))?;
    Some(panel.focus_handle(cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// Acceptance 7 of windowing: three groups, two stacked on the left and
    /// one tall on the right. "Right" from the lower left is the right one.
    #[test]
    fn right_of_the_lower_left_pane_is_the_pane_on_the_right_not_the_one_above() {
        let (upper, lower, tall) = (1u8, 2u8, 3u8);
        let bounds = HashMap::from([
            (upper, rect(0., 0., 400., 300.)),
            (lower, rect(0., 301., 400., 300.)),
            (tall, rect(401., 0., 400., 601.)),
        ]);
        let live = [upper, lower, tall];
        assert_eq!(neighbour(&bounds, &live, lower, Direction::Right), Some(tall));
        assert_eq!(neighbour(&bounds, &live, lower, Direction::Up), Some(upper));
        assert_eq!(neighbour(&bounds, &live, tall, Direction::Left), Some(upper), "the nearer centre wins a tie of gaps");
        assert_eq!(neighbour(&bounds, &live, upper, Direction::Left), None);
    }
}
