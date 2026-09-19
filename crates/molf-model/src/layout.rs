//! The pane tree of one window.
//!
//! N-ary, not binary (paneflow's lesson: three-way splits in a binary tree get
//! uneven and drift on resize). Leaves are panes; a pane holds tabs and one
//! active tab. The tree knows nothing about what a tab is.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{PaneId, TabId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// Children side by side.
    Horizontal,
    /// Children stacked.
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub fn axis(self) -> Axis {
        match self {
            Direction::Left | Direction::Right => Axis::Horizontal,
            Direction::Up | Direction::Down => Axis::Vertical,
        }
    }

    fn after(self) -> bool {
        matches!(self, Direction::Right | Direction::Down)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    Split { axis: Axis, ratios: Vec<f32>, children: Vec<Node> },
    Pane { id: PaneId },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub tabs: Vec<TabId>,
    pub active: usize,
}

impl Pane {
    pub fn active_tab(&self) -> Option<TabId> {
        self.tabs.get(self.active).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x <= self.x + self.w && y <= self.y + self.h
    }
}

/// A gap between two siblings, for resizing. `path` addresses the split node
/// (child indices from the root), `index` the divider after child `index`.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    pub path: Vec<usize>,
    pub index: usize,
    pub axis: Axis,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    root: Node,
    panes: BTreeMap<PaneId, Pane>,
    next_pane: u64,
}

impl Tree {
    pub fn new() -> Self {
        let id = PaneId(1);
        let mut panes = BTreeMap::new();
        panes.insert(id, Pane { tabs: Vec::new(), active: 0 });
        Self { root: Node::Pane { id }, panes, next_pane: 2 }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.get(&id)
    }

    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.get_mut(&id)
    }

    pub fn first_pane(&self) -> PaneId {
        self.panes_in_order()[0]
    }

    /// Leaves left to right, top to bottom — the order a keyboard cycles them.
    pub fn panes_in_order(&self) -> Vec<PaneId> {
        fn walk(node: &Node, out: &mut Vec<PaneId>) {
            match node {
                Node::Pane { id } => out.push(*id),
                Node::Split { children, .. } => children.iter().for_each(|c| walk(c, out)),
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    pub fn tabs(&self) -> Vec<TabId> {
        self.panes_in_order().into_iter().flat_map(|p| self.panes[&p].tabs.clone()).collect()
    }

    pub fn pane_of(&self, tab: TabId) -> Option<PaneId> {
        self.panes.iter().find(|(_, pane)| pane.tabs.contains(&tab)).map(|(id, _)| *id)
    }

    pub fn insert_tab(&mut self, pane: PaneId, tab: TabId, at: Option<usize>) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let index = at.unwrap_or(p.tabs.len()).min(p.tabs.len());
        p.tabs.insert(index, tab);
        p.active = index;
    }

    /// Take a tab out. An emptied pane disappears and its siblings take the
    /// room (W9) — unless it is the last pane, which stays, empty.
    pub fn remove_tab(&mut self, tab: TabId) -> Option<PaneId> {
        let pane = self.pane_of(tab)?;
        let p = self.panes.get_mut(&pane)?;
        let index = p.tabs.iter().position(|t| *t == tab)?;
        p.tabs.remove(index);
        if p.active >= p.tabs.len() {
            p.active = p.tabs.len().saturating_sub(1);
        } else if p.active > index {
            p.active -= 1;
        }
        if p.tabs.is_empty() && self.panes.len() > 1 {
            self.close_pane(pane);
        }
        Some(pane)
    }

    pub fn set_active(&mut self, pane: PaneId, tab: TabId) {
        if let Some(p) = self.panes.get_mut(&pane)
            && let Some(index) = p.tabs.iter().position(|t| *t == tab)
        {
            p.active = index;
        }
    }

    pub fn cycle_tab(&mut self, pane: PaneId, forward: bool) -> Option<TabId> {
        let p = self.panes.get_mut(&pane)?;
        if p.tabs.is_empty() {
            return None;
        }
        let n = p.tabs.len();
        p.active = if forward { (p.active + 1) % n } else { (p.active + n - 1) % n };
        p.active_tab()
    }

    /// Put a new pane next to `pane` on the given side. If the parent already
    /// splits along that axis, the new pane becomes one more sibling — this is
    /// what keeps a three-way split even.
    pub fn split(&mut self, pane: PaneId, direction: Direction) -> Option<PaneId> {
        self.panes.get(&pane)?;
        let new_id = PaneId(self.next_pane);
        self.next_pane += 1;
        self.panes.insert(new_id, Pane { tabs: Vec::new(), active: 0 });

        let axis = direction.axis();
        let after = direction.after();
        let root = std::mem::replace(&mut self.root, Node::Pane { id: PaneId(0) });
        self.root = split_in(root, pane, new_id, axis, after, true);
        Some(new_id)
    }

    pub fn close_pane(&mut self, pane: PaneId) {
        if self.panes.len() <= 1 {
            return;
        }
        self.panes.remove(&pane);
        let root = std::mem::replace(&mut self.root, Node::Pane { id: PaneId(0) });
        self.root = remove_pane(root, pane).unwrap_or(Node::Pane { id: self.first_pane_after_removal() });
    }

    fn first_pane_after_removal(&self) -> PaneId {
        *self.panes.keys().next().expect("at least one pane remains")
    }

    /// Where every pane and every divider is, given the area the tree fills.
    pub fn layout(&self, area: Rect, gap: f32) -> (Vec<(PaneId, Rect)>, Vec<Divider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        place(&self.root, area, gap, &mut Vec::new(), &mut panes, &mut dividers);
        (panes, dividers)
    }

    /// The pane beside `pane` in a direction, by geometry rather than by tree
    /// order (W14): the nearest one whose edge faces ours and overlaps it.
    pub fn neighbor(&self, pane: PaneId, direction: Direction, area: Rect) -> Option<PaneId> {
        let (rects, _) = self.layout(area, 0.0);
        let (_, from) = rects.iter().find(|(id, _)| *id == pane)?;
        let mut best: Option<(f32, PaneId)> = None;
        for (id, rect) in &rects {
            if *id == pane {
                continue;
            }
            let (distance, overlaps) = match direction {
                Direction::Left => (from.x - (rect.x + rect.w), spans_overlap(from.y, from.h, rect.y, rect.h)),
                Direction::Right => (rect.x - (from.x + from.w), spans_overlap(from.y, from.h, rect.y, rect.h)),
                Direction::Up => (from.y - (rect.y + rect.h), spans_overlap(from.x, from.w, rect.x, rect.w)),
                Direction::Down => (rect.y - (from.y + from.h), spans_overlap(from.x, from.w, rect.x, rect.w)),
            };
            if distance < -0.5 || !overlaps {
                continue;
            }
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, *id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Move a divider by a fraction of the split's extent.
    pub fn resize(&mut self, path: &[usize], index: usize, delta: f32) {
        let mut node = &mut self.root;
        for step in path {
            match node {
                Node::Split { children, .. } => match children.get_mut(*step) {
                    Some(child) => node = child,
                    None => return,
                },
                Node::Pane { .. } => return,
            }
        }
        if let Node::Split { ratios, .. } = node
            && index + 1 < ratios.len()
        {
            let min = 0.05;
            let delta = delta.clamp(min - ratios[index], ratios[index + 1] - min);
            ratios[index] += delta;
            ratios[index + 1] -= delta;
        }
    }
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

fn spans_overlap(a: f32, a_len: f32, b: f32, b_len: f32) -> bool {
    a < b + b_len - 0.5 && b < a + a_len - 0.5
}

fn split_in(node: Node, target: PaneId, new_id: PaneId, axis: Axis, after: bool, _root: bool) -> Node {
    match node {
        Node::Pane { id } if id == target => {
            let children = if after {
                vec![Node::Pane { id }, Node::Pane { id: new_id }]
            } else {
                vec![Node::Pane { id: new_id }, Node::Pane { id }]
            };
            Node::Split { axis, ratios: vec![0.5, 0.5], children }
        }
        Node::Pane { id } => Node::Pane { id },
        Node::Split { axis: own, mut ratios, mut children } => {
            let position = children.iter().position(|c| matches!(c, Node::Pane { id } if *id == target));
            match position {
                Some(i) if own == axis => {
                    // One more sibling: the target gives half of its room.
                    let half = ratios[i] / 2.0;
                    ratios[i] = half;
                    let insert_at = if after { i + 1 } else { i };
                    ratios.insert(insert_at, half);
                    children.insert(insert_at, Node::Pane { id: new_id });
                    Node::Split { axis: own, ratios, children }
                }
                _ => {
                    let children = children
                        .into_iter()
                        .map(|c| split_in(c, target, new_id, axis, after, false))
                        .collect();
                    Node::Split { axis: own, ratios, children }
                }
            }
        }
    }
}

/// Remove a pane; a split left with one child is replaced by that child.
fn remove_pane(node: Node, target: PaneId) -> Option<Node> {
    match node {
        Node::Pane { id } if id == target => None,
        Node::Pane { id } => Some(Node::Pane { id }),
        Node::Split { axis, ratios, children } => {
            let mut kept = Vec::new();
            let mut kept_ratios = Vec::new();
            for (child, ratio) in children.into_iter().zip(ratios) {
                if let Some(child) = remove_pane(child, target) {
                    kept.push(child);
                    kept_ratios.push(ratio);
                }
            }
            match kept.len() {
                0 => None,
                1 => kept.pop(),
                _ => {
                    let total: f32 = kept_ratios.iter().sum();
                    let ratios = kept_ratios.into_iter().map(|r| r / total).collect();
                    Some(Node::Split { axis, ratios, children: kept })
                }
            }
        }
    }
}

fn place(
    node: &Node,
    area: Rect,
    gap: f32,
    path: &mut Vec<usize>,
    panes: &mut Vec<(PaneId, Rect)>,
    dividers: &mut Vec<Divider>,
) {
    match node {
        Node::Pane { id } => panes.push((*id, area)),
        Node::Split { axis, ratios, children } => {
            let n = children.len();
            let total_gap = gap * (n.saturating_sub(1)) as f32;
            let extent = match axis {
                Axis::Horizontal => area.w,
                Axis::Vertical => area.h,
            } - total_gap;
            let mut offset = 0.0;
            for (i, (child, ratio)) in children.iter().zip(ratios).enumerate() {
                let size = extent * ratio;
                let rect = match axis {
                    Axis::Horizontal => Rect { x: area.x + offset, y: area.y, w: size, h: area.h },
                    Axis::Vertical => Rect { x: area.x, y: area.y + offset, w: area.w, h: size },
                };
                path.push(i);
                place(child, rect, gap, path, panes, dividers);
                path.pop();
                offset += size;
                if i + 1 < n {
                    let rect = match axis {
                        Axis::Horizontal => Rect { x: area.x + offset, y: area.y, w: gap, h: area.h },
                        Axis::Vertical => Rect { x: area.x, y: area.y + offset, w: area.w, h: gap },
                    };
                    dividers.push(Divider { path: path.clone(), index: i, axis: *axis, rect });
                    offset += gap;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect { x: 0.0, y: 0.0, w: 1000.0, h: 600.0 }
    }

    #[test]
    fn splitting_twice_the_same_way_gives_three_even_siblings() {
        let mut tree = Tree::new();
        let first = tree.first_pane();
        tree.insert_tab(first, TabId(1), None);
        let second = tree.split(first, Direction::Right).unwrap();
        let third = tree.split(second, Direction::Right).unwrap();
        assert_eq!(tree.panes_in_order(), vec![first, second, third]);
        let (rects, dividers) = tree.layout(area(), 0.0);
        let widths: Vec<f32> = rects.iter().map(|(_, r)| r.w).collect();
        // The second pane gave half of its half: 500 / 250 / 250 — even is
        // "each split halves the pane it came from", not thirds.
        assert_eq!(widths, vec![500.0, 250.0, 250.0]);
        assert_eq!(dividers.len(), 2);
        assert_eq!(dividers[1].path, Vec::<usize>::new());
    }

    #[test]
    fn closing_the_last_tab_of_a_pane_removes_the_pane_and_collapses_the_split() {
        let mut tree = Tree::new();
        let first = tree.first_pane();
        tree.insert_tab(first, TabId(1), None);
        let second = tree.split(first, Direction::Down).unwrap();
        tree.insert_tab(second, TabId(2), None);
        assert_eq!(tree.remove_tab(TabId(2)), Some(second));
        assert_eq!(tree.panes_in_order(), vec![first]);
        assert!(matches!(tree.root(), Node::Pane { .. }));
    }

    #[test]
    fn the_last_pane_stays_even_when_empty() {
        let mut tree = Tree::new();
        let first = tree.first_pane();
        tree.insert_tab(first, TabId(1), None);
        tree.remove_tab(TabId(1));
        assert_eq!(tree.panes_in_order(), vec![first]);
    }

    #[test]
    fn neighbours_are_found_by_geometry() {
        let mut tree = Tree::new();
        let a = tree.first_pane();
        let b = tree.split(a, Direction::Right).unwrap();
        let c = tree.split(b, Direction::Down).unwrap();
        assert_eq!(tree.neighbor(a, Direction::Right, area()), Some(b));
        assert_eq!(tree.neighbor(c, Direction::Left, area()), Some(a));
        assert_eq!(tree.neighbor(b, Direction::Down, area()), Some(c));
        assert_eq!(tree.neighbor(a, Direction::Left, area()), None);
    }

    #[test]
    fn a_divider_moves_within_limits() {
        let mut tree = Tree::new();
        let a = tree.first_pane();
        tree.split(a, Direction::Right);
        tree.resize(&[], 0, 0.2);
        let (rects, _) = tree.layout(area(), 0.0);
        assert!((rects[0].1.w - 700.0).abs() < 0.01);
        tree.resize(&[], 0, 5.0);
        let (rects, _) = tree.layout(area(), 0.0);
        assert!((rects[1].1.w - 50.0).abs() < 0.01, "clamped at the minimum");
    }

    #[test]
    fn the_tree_round_trips_through_json() {
        let mut tree = Tree::new();
        let a = tree.first_pane();
        tree.insert_tab(a, TabId(7), None);
        tree.split(a, Direction::Right);
        let text = serde_json::to_string(&tree).unwrap();
        let back: Tree = serde_json::from_str(&text).unwrap();
        assert_eq!(back, tree);
    }
}
