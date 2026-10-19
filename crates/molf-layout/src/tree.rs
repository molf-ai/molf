//! The split tree of one window. Everything here keeps its shape local: the
//! workspace in `lib.rs` decides what moves where, and these helpers only
//! insert, remove and tidy up.

use serde::{Deserialize, Serialize};

use crate::{Axis, GroupId, Invalid, Origin, Rect, SessionId, Side, SplitId, TabId};

/// What a tab shows: a terminal session, or the session list of its window.
/// The list is a tab like any other so that it goes wherever a tab goes — an
/// edge, a split, a window of its own — and terminals go beside it and into
/// its group. A side panel outside the tree could do none of that (D84).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    Session(SessionId),
    SessionList,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    #[serde(flatten)]
    pub content: Content,
    /// Not written down: a tab restored from disk has nowhere it was
    /// "taken from" that still means anything.
    #[serde(skip)]
    pub(crate) origin: Option<Origin>,
}

/// Where a tab was taken from is a hint for `DetachTab` that the file does
/// not keep, not part of what the layout is: a layout read back from disk is
/// the layout that was written.
impl PartialEq for Tab {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.content == other.content
    }
}

impl Tab {
    /// The session this tab shows; `None` for the session list.
    pub fn session(&self) -> Option<SessionId> {
        match self.content {
            Content::Session(session) => Some(session),
            Content::SessionList => None,
        }
    }

    pub fn is_list(&self) -> bool {
        self.content == Content::SessionList
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    tabs: Vec<Tab>,
    selected: usize,
}

impl Group {
    pub(crate) fn new(id: GroupId) -> Self {
        Self { id, tabs: Vec::new(), selected: 0 }
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn selected(&self) -> Option<&Tab> {
        self.tabs.get(self.selected)
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// Only the session list: a terminal opened "here" goes beside such a
    /// group, not into it.
    pub fn only_list(&self) -> bool {
        !self.tabs.is_empty() && self.tabs.iter().all(Tab::is_list)
    }

    /// Insert at `index`, or after the selected tab, and select it.
    pub(crate) fn insert(&mut self, tab: Tab, index: Option<usize>) {
        let at = match index {
            Some(i) => i.min(self.tabs.len()),
            None if self.tabs.is_empty() => 0,
            None => self.selected + 1,
        };
        self.tabs.insert(at, tab);
        self.selected = at;
    }

    pub(crate) fn select(&mut self, tab: TabId) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == tab) {
            self.selected = i;
        }
    }

    /// Put `tab` at the end of the strip without selecting it — a tab filed
    /// into a project (W13) must not take the eye from the one in front —
    /// unless the strip was empty.
    pub(crate) fn append(&mut self, tab: Tab) {
        self.tabs.push(tab);
    }

    /// Move `tab` to `index` within the strip (or to the end), keeping it
    /// selected. `index` counts positions in the strip as it was before the
    /// move, so dropping a tab on the gap before itself leaves it in place.
    pub(crate) fn reorder(&mut self, tab: TabId, index: Option<usize>) {
        let Some(from) = self.tabs.iter().position(|t| t.id == tab) else { return };
        let moving = self.tabs.remove(from);
        let to = match index {
            Some(i) if i > from => (i - 1).min(self.tabs.len()),
            Some(i) => i.min(self.tabs.len()),
            None => self.tabs.len(),
        };
        self.tabs.insert(to, moving);
        self.selected = to;
    }

    /// The tabs in the order `rank` gives them: the list's tab first, then
    /// the ranked sessions by rank, then the unranked ones as they were.
    /// Stable, and the selected tab stays selected.
    /// Every tab's session through `rename`; the list's tab is no session.
    pub(crate) fn rename_sessions(&mut self, rename: &impl Fn(SessionId) -> SessionId) {
        for tab in &mut self.tabs {
            if let Content::Session(session) = &mut tab.content {
                *session = rename(*session);
            }
        }
    }

    pub(crate) fn sort_by_rank(&mut self, rank: &impl Fn(SessionId) -> Option<usize>) {
        let key = |tab: &Tab| match tab.session() {
            None => (0, 0),
            Some(session) => match rank(session) {
                Some(rank) => (1, rank),
                None => (2, 0),
            },
        };
        if self.tabs.is_sorted_by_key(key) {
            return;
        }
        let selected = self.selected().map(|t| t.id);
        self.tabs.sort_by_key(key);
        if let Some(selected) = selected {
            self.select(selected);
        }
    }

    /// Remove a tab. When it was the selected one, the tab that slides into
    /// its place is selected — the right neighbour, or the left at the end.
    pub(crate) fn remove(&mut self, tab: TabId) -> Option<Tab> {
        let i = self.tabs.iter().position(|t| t.id == tab)?;
        let taken = self.tabs.remove(i);
        if i < self.selected || self.selected >= self.tabs.len() {
            self.selected = self.selected.saturating_sub(1);
        }
        Some(taken)
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Child {
    pub node: Node,
    /// This child's share of the split's extent; the shares of a split sum
    /// to 1.
    pub ratio: f32,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Split {
    pub id: SplitId,
    pub axis: Axis,
    pub children: Vec<Child>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    Split(Split),
    Group(Group),
}

/// Ratios are compared with this much slack: they are sums of floats.
const SLACK: f32 = 1e-3;

impl Node {
    pub fn group(&self, id: GroupId) -> Option<&Group> {
        match self {
            Node::Group(g) => (g.id == id).then_some(g),
            Node::Split(s) => s.children.iter().find_map(|c| c.node.group(id)),
        }
    }

    pub(crate) fn group_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        match self {
            Node::Group(g) => (g.id == id).then_some(g),
            Node::Split(s) => s.children.iter_mut().find_map(|c| c.node.group_mut(id)),
        }
    }

    pub fn split(&self, id: SplitId) -> Option<&Split> {
        match self {
            Node::Group(_) => None,
            Node::Split(s) if s.id == id => Some(s),
            Node::Split(s) => s.children.iter().find_map(|c| c.node.split(id)),
        }
    }

    pub(crate) fn split_mut(&mut self, id: SplitId) -> Option<&mut Split> {
        match self {
            Node::Group(_) => None,
            Node::Split(s) => {
                if s.id == id {
                    return Some(s);
                }
                s.children.iter_mut().find_map(|c| c.node.split_mut(id))
            }
        }
    }

    pub(crate) fn group_of_tab(&self, tab: TabId) -> Option<GroupId> {
        match self {
            Node::Group(g) => g.tabs.iter().any(|t| t.id == tab).then_some(g.id),
            Node::Split(s) => s.children.iter().find_map(|c| c.node.group_of_tab(tab)),
        }
    }

    /// Every group of the tree, left to right and top to bottom as drawn.
    pub(crate) fn groups(&self) -> impl Iterator<Item = &Group> {
        let mut stack = vec![self];
        std::iter::from_fn(move || {
            while let Some(node) = stack.pop() {
                match node {
                    Node::Group(g) => return Some(g),
                    // Reversed onto the stack, so the first child comes off first.
                    Node::Split(s) => stack.extend(s.children.iter().rev().map(|c| &c.node)),
                }
            }
            None
        })
    }

    /// Every tab of the tree, in the order the groups are drawn: what a
    /// tree merged into another brings (W13).
    pub(crate) fn into_tabs(self) -> Vec<Tab> {
        match self {
            Node::Group(g) => g.tabs,
            Node::Split(s) => s.children.into_iter().flat_map(|c| c.node.into_tabs()).collect(),
        }
    }

    /// Every group's place in the unit square.
    pub(crate) fn unit_rects(&self) -> Vec<(GroupId, Rect)> {
        let mut out = Vec::new();
        self.rects(Rect::UNIT, &mut out);
        out
    }

    /// Take `tab` out of this tree, whose active group is `active`. A group
    /// left empty leaves the tree, and the focus goes to the group that grew
    /// into its place; the tree's only group stays, empty — `true` then: the
    /// tree has no tab left.
    pub(crate) fn take_tab(&mut self, active: &mut GroupId, tab: TabId) -> Option<(Tab, bool)> {
        let group = self.group_of_tab(tab)?;
        let g = self.group_mut(group)?;
        let taken = g.remove(tab)?;
        if !g.tabs.is_empty() {
            return Some((taken, false));
        }
        if matches!(self, Node::Group(_)) {
            return Some((taken, true));
        }
        // Where the groups stood before the tree changed: the focus goes by that.
        let rects = (*active == group).then(|| self.unit_rects());
        self.remove_group(group);
        self.normalize();
        if let Some(rects) = rects {
            // The group nearest to the one that went takes the focus: that is
            // the one that grew into its place.
            let gone = rects.iter().find(|(g, _)| *g == group).map(|(_, r)| r.center()).expect("it was there");
            *active = rects
                .iter()
                .filter(|(g, _)| self.group(*g).is_some())
                .min_by(|(_, a), (_, b)| a.center().distance(gone).total_cmp(&b.center().distance(gone)))
                .map(|(g, _)| *g)
                .expect("a split has another group");
        }
        Some((taken, false))
    }

    pub(crate) fn visit_groups_mut(&mut self, f: &mut impl FnMut(&mut Group)) {
        match self {
            Node::Group(g) => f(g),
            Node::Split(s) => s.children.iter_mut().for_each(|c| c.node.visit_groups_mut(f)),
        }
    }

    pub(crate) fn visit_ids(&self, f: &mut impl FnMut(u64)) {
        match self {
            Node::Group(g) => {
                f(g.id.0);
                g.tabs.iter().for_each(|t| f(t.id.0));
            }
            Node::Split(s) => {
                f(s.id.0);
                s.children.iter().for_each(|c| c.node.visit_ids(f));
            }
        }
    }

    pub(crate) fn rects(&self, area: Rect, out: &mut Vec<(GroupId, Rect)>) {
        match self {
            Node::Group(g) => out.push((g.id, area)),
            Node::Split(s) => {
                let mut offset = 0.0;
                for child in &s.children {
                    child.node.rects(area.part(s.axis, offset, child.ratio), out);
                    offset += child.ratio;
                }
            }
        }
    }

    /// Put `new` beside the group `target`, on `side`. A split along the
    /// same axis takes it as one more child, halving the target's share; any
    /// other place wraps the target in a new split of two halves. With no
    /// such group in this tree, `new` comes back.
    pub(crate) fn insert_beside(&mut self, target: GroupId, side: Side, new: Group, id: SplitId) -> Result<(), Group> {
        match self {
            Node::Group(g) if g.id == target => {
                self.wrap(id, side.axis(), Node::Group(new), 0.5, side.is_after());
                Ok(())
            }
            Node::Group(_) => Err(new),
            Node::Split(s) => {
                let is_target = |c: &Child| matches!(&c.node, Node::Group(g) if g.id == target);
                if s.axis == side.axis()
                    && let Some(i) = s.children.iter().position(is_target)
                {
                    let half = s.children[i].ratio / 2.0;
                    s.children[i].ratio = half;
                    let at = if side.is_after() { i + 1 } else { i };
                    s.children.insert(at, Child { node: Node::Group(new), ratio: half });
                    return Ok(());
                }
                let mut new = new;
                for child in &mut s.children {
                    match child.node.insert_beside(target, side, new, id) {
                        Ok(()) => return Ok(()),
                        Err(back) => new = back,
                    }
                }
                Err(new)
            }
        }
    }

    /// Wrap this node in a new split of two: `fresh` goes after it or before
    /// it and takes `share` of the extent. The split is put in this node's
    /// place first and the node moved into it after, so that no placeholder
    /// node ever stands in the tree.
    pub(crate) fn wrap(&mut self, id: SplitId, axis: Axis, fresh: Node, share: f32, after: bool) {
        let mut old = Node::Split(Split { id, axis, children: vec![Child { node: fresh, ratio: share }] });
        std::mem::swap(self, &mut old);
        let Node::Split(split) = self else { unreachable!("a split was just put here") };
        split.children.insert(if after { 0 } else { 1 }, Child { node: old, ratio: 1.0 - share });
    }

    /// Take the group out of the tree. Its share goes to the sibling that
    /// grows into its place — the one before it, or after it when it was
    /// first — so that no other border moves (tmux does the same; paneflow
    /// spreads it over every sibling and Zed resets them all to equal).
    pub(crate) fn remove_group(&mut self, target: GroupId) -> bool {
        let Node::Split(s) = self else { return false };
        if let Some(i) = s.children.iter().position(|c| matches!(&c.node, Node::Group(g) if g.id == target)) {
            let gone = s.children.remove(i);
            let heir = if i > 0 { i - 1 } else { 0 };
            s.children[heir].ratio += gone.ratio;
            return true;
        }
        s.children.iter_mut().any(|c| c.node.remove_group(target))
    }

    /// The shape W2 asks for: no split with fewer than two children, no split
    /// inside a split of the same axis, shares that sum to 1. Flattening a
    /// same-axis child multiplies its shares by its own, so nothing on screen
    /// moves: an N-ary tree splits in three without the crooked thirds of a
    /// binary one (the lesson of paneflow, which does not flatten).
    pub(crate) fn normalize(&mut self) {
        let Node::Split(s) = self else { return };
        for child in &mut s.children {
            child.node.normalize();
        }
        let axis = s.axis;
        let mut flat = Vec::with_capacity(s.children.len());
        for child in s.children.drain(..) {
            match child.node {
                Node::Split(inner) if inner.axis == axis => flat
                    .extend(inner.children.into_iter().map(|c| Child { node: c.node, ratio: c.ratio * child.ratio })),
                node => flat.push(Child { node, ratio: child.ratio }),
            }
        }
        s.children = flat;
        let sum: f32 = s.children.iter().map(|c| c.ratio).sum();
        if sum > 0.0 && sum.is_finite() {
            s.children.iter_mut().for_each(|c| c.ratio /= sum);
        } else {
            let n = s.children.len() as f32;
            s.children.iter_mut().for_each(|c| c.ratio = 1.0 / n);
        }
        if s.children.len() == 1 {
            *self = s.children.pop().expect("one child").node;
        }
    }

    pub(crate) fn check(
        &self,
        parent: Option<Axis>,
        root: bool,
        ids: &mut std::collections::HashSet<u64>,
    ) -> Result<(), Invalid> {
        match self {
            Node::Group(g) => {
                if !ids.insert(g.id.0) {
                    return Err(Invalid::IdTwice(g.id.0));
                }
                if g.tabs.is_empty() && !root {
                    return Err(Invalid::EmptyGroupInSplit(g.id));
                }
                if !g.tabs.is_empty() && g.selected >= g.tabs.len() {
                    return Err(Invalid::SelectedPastEnd(g.id));
                }
                for t in &g.tabs {
                    if !ids.insert(t.id.0) {
                        return Err(Invalid::IdTwice(t.id.0));
                    }
                }
                Ok(())
            }
            Node::Split(s) => {
                if !ids.insert(s.id.0) {
                    return Err(Invalid::IdTwice(s.id.0));
                }
                if s.children.len() < 2 {
                    return Err(Invalid::TooFewChildren { split: s.id, children: s.children.len() });
                }
                if parent == Some(s.axis) {
                    return Err(Invalid::SameAxisAsParent(s.id));
                }
                let sum: f32 = s.children.iter().map(|c| c.ratio).sum();
                if (sum - 1.0).abs() > SLACK || s.children.iter().any(|c| c.ratio.is_nan() || c.ratio <= 0.0) {
                    return Err(Invalid::Shares { split: s.id, shares: s.children.iter().map(|c| c.ratio).collect() });
                }
                s.children.iter().try_for_each(|c| c.node.check(Some(s.axis), false, ids))
            }
        }
    }
}
