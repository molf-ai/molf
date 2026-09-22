//! The layout of every window (W1, D79).
//!
//! ```text
//! Workspace
//! └─ Window { id, number, bounds, sidebar, root, active_group }
//!    └─ Node = Split { axis, children: [(Node, ratio)] }   // N-ary, ≥ 2 children
//!            | Group { tabs: [Tab], selected }
//!                      Tab { id, session }
//! ```
//!
//! Every change is a method of [`Workspace`] that leaves the invariants of W2
//! intact — [`Workspace::check`] states them, and the tests run random
//! sequences of operations against it. The window draws this model and turns
//! gestures into these calls; it never edits the tree itself. That is the whole
//! point of the crate: in the archive the truth about the layout lived in two
//! places (our tab model and the dock's tree), and every defect the owner found
//! in the window was born where the two disagreed.
//!
//! Sessions are not the model's: a tab refers to one by id. Which sessions
//! exist is the daemon's knowledge; the model only guarantees that a session
//! is shown by at most one tab across all windows.

mod geometry;
mod tree;

use serde::{Deserialize, Serialize};

use geometry::Distance as _;

pub use geometry::{Axis, Bounds, Rect, Side, Zone, drop_zone};
pub use tree::{Child, Group, Node, Split, Tab};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);
    };
}

id!(
    /// The daemon's name for a session. The model never makes one up.
    SessionId
);
id!(
    /// A tab's own id, the window's and not the daemon's (DM6).
    TabId
);
id!(WindowId);
id!(GroupId);
id!(SplitId);

/// Where a tab goes: the targets of `move_tab { to }` in W1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    /// Into a group's strip, at `index` or after its selected tab.
    Group { group: GroupId, index: Option<usize> },
    /// A new group beside `group`, on `side` (W5: the outer quarter).
    Edge { group: GroupId, side: Side },
    /// A window of its own.
    NewWindow { bounds: Option<Bounds> },
    /// The active group of another window (W5: dropped over it).
    Window(WindowId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Error {
    NoSuchTab(TabId),
    NoSuchGroup(GroupId),
    NoSuchWindow(WindowId),
    NoSuchSplit(SplitId),
    /// The session already has a tab (W2): reveal that one instead.
    AlreadyShown(TabId),
    /// The last window is not closed by the model: closing it is quitting
    /// the window process, and the layout is kept for the next start (W9).
    LastWindow,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Error {}

/// The side panel with the session list (W10): not part of the tree.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Sidebar {
    pub visible: bool,
    pub width: f32,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self { visible: true, width: 240.0 }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Window {
    pub id: WindowId,
    /// The smallest number no other window had when this one opened (W8), not
    /// a counter over the process's life: a counter gave `molf — 7` to the
    /// second window of the day (F5 in the archive).
    pub number: u32,
    /// Where the window last was, in screen pixels; `None` until the window
    /// reports it. Only a hint: on Wayland the compositor places windows.
    pub bounds: Option<Bounds>,
    pub sidebar: Sidebar,
    root: Node,
    active_group: GroupId,
}

impl Window {
    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn active_group(&self) -> GroupId {
        self.active_group
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.root.group(id)
    }

    /// The group that keyboard commands act on.
    pub fn active(&self) -> &Group {
        self.root.group(self.active_group).expect("the active group is in the tree (W2)")
    }

    pub fn groups(&self) -> Vec<&Group> {
        let mut out = Vec::new();
        self.root.collect_groups(&mut out);
        out
    }

    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.groups().into_iter().flat_map(|g| g.tabs().iter())
    }

    pub fn is_empty(&self) -> bool {
        self.tabs().next().is_none()
    }

    /// Every group's place in the unit square. Neighbours for keyboard focus
    /// are found here (W11), so pixels and minimum sizes do not enter into it.
    pub fn rects(&self) -> Vec<(GroupId, Rect)> {
        let mut out = Vec::new();
        self.root.rects(Rect::UNIT, &mut out);
        out
    }

    /// The group next to `from` on `side`, by geometry rather than tree order
    /// (W11): the tree of `[[a / b] | c]` has no notion that `b` is left of `c`.
    pub fn neighbour(&self, from: GroupId, side: Side) -> Option<GroupId> {
        geometry::neighbour(&self.rects(), from, side)
    }
}

/// Where a tab came from when it was carried into a window of its own, so that
/// `DetachTab` in that window can take it back (W11).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Origin {
    window: WindowId,
    group: GroupId,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Workspace {
    windows: Vec<Window>,
    active_window: WindowId,
    /// One counter for every id: tabs, groups, splits and windows are never
    /// reused within a layout, including across a restore.
    next_id: u64,
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspace {
    /// One empty window: what there is before the first terminal.
    pub fn new() -> Self {
        let mut ws = Self { windows: Vec::new(), active_window: WindowId(0), next_id: 1 };
        let group = Group::new(GroupId(ws.alloc()));
        let id = WindowId(ws.alloc());
        ws.windows.push(Window {
            id,
            number: 1,
            bounds: None,
            sidebar: Sidebar::default(),
            active_group: group.id,
            root: Node::Group(group),
        });
        ws.active_window = id;
        ws
    }

    fn alloc(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    // ── Reading ─────────────────────────────────────────────────────────

    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    fn window_mut(&mut self, id: WindowId) -> Result<&mut Window, Error> {
        self.windows.iter_mut().find(|w| w.id == id).ok_or(Error::NoSuchWindow(id))
    }

    /// The window that last had focus; commands without a window of their
    /// own (a session shown from a notification) land here.
    pub fn active_window(&self) -> WindowId {
        self.active_window
    }

    pub fn set_active_window(&mut self, id: WindowId) -> Result<(), Error> {
        self.window_mut(id)?;
        self.active_window = id;
        Ok(())
    }

    /// The window and group that show `tab`.
    pub fn find_tab(&self, tab: TabId) -> Option<(WindowId, GroupId)> {
        self.windows.iter().find_map(|w| w.root.group_of_tab(tab).map(|g| (w.id, g)))
    }

    pub fn tab(&self, tab: TabId) -> Option<&Tab> {
        let (window, group) = self.find_tab(tab)?;
        self.window(window)?.group(group)?.tabs().iter().find(|t| t.id == tab)
    }

    /// The tab that shows `session`, if one does.
    pub fn tab_of(&self, session: SessionId) -> Option<TabId> {
        self.windows.iter().flat_map(|w| w.tabs()).find(|t| t.session == session).map(|t| t.id)
    }

    pub fn find_group(&self, group: GroupId) -> Option<WindowId> {
        self.windows.iter().find(|w| w.group(group).is_some()).map(|w| w.id)
    }

    /// The selected tab of the active group of `window`.
    pub fn selected_tab(&self, window: WindowId) -> Option<TabId> {
        self.window(window)?.active().selected().map(|t| t.id)
    }

    /// Every session that has a tab, in window and tree order.
    pub fn sessions(&self) -> Vec<SessionId> {
        self.windows.iter().flat_map(|w| w.tabs()).map(|t| t.session).collect()
    }

    // ── Tabs ────────────────────────────────────────────────────────────

    /// Show `session` in a new tab at `place`; the tab is selected and its
    /// group becomes active.
    pub fn open(&mut self, session: SessionId, place: Place) -> Result<TabId, Error> {
        if let Some(existing) = self.tab_of(session) {
            return Err(Error::AlreadyShown(existing));
        }
        self.validate(place)?;
        let tab = Tab { id: TabId(self.alloc()), session, origin: None };
        let id = tab.id;
        self.put(tab, place);
        // The first tab opened into a new window from an empty last window
        // leaves that window empty and no longer last.
        self.tidy();
        Ok(id)
    }

    /// Carry `tab` to `place` (W1). The same tab arrives: its view is not
    /// rebuilt and not detached from the daemon (W3). A move that would leave
    /// nothing changed — a lone tab to the edge of its own group — is a no-op.
    pub fn move_tab(&mut self, tab: TabId, place: Place) -> Result<(), Error> {
        let (from_window, from_group) = self.find_tab(tab).ok_or(Error::NoSuchTab(tab))?;
        self.validate(place)?;
        let lone = self.window(from_window).and_then(|w| w.group(from_group)).is_some_and(|g| g.tabs().len() == 1);
        match place {
            Place::Group { group, index } if group == from_group => {
                let window = self.window_mut(from_window)?;
                let g = window.root.group_mut(group).expect("found above");
                g.reorder(tab, index);
                window.active_group = group;
                self.active_window = from_window;
                return Ok(());
            }
            Place::Edge { group, .. } if group == from_group && lone => return Ok(()),
            Place::Window(window) if window == from_window => {
                let active = self.window(window).expect("validated").active_group;
                if active == from_group {
                    return Ok(());
                }
                return self.move_tab(tab, Place::Group { group: active, index: None });
            }
            _ => {}
        }
        // Carrying a lone tab into a window of its own is moving the window:
        // it remembers where it came from only if that place outlives the move.
        let origin = match place {
            Place::NewWindow { .. } if !lone => Some(Origin { window: from_window, group: from_group }),
            _ => None,
        };
        // The target is made first and the tab taken out after (W6); in the
        // model both happen in one call, so the order only matters for which
        // group survives: a lone tab dropped on the edge of another group
        // must not collapse its own group before the target is found.
        let mut moving = self.take(tab).expect("found above");
        moving.origin = origin;
        self.put(moving, place);
        self.tidy();
        Ok(())
    }

    /// Hide `tab`: it leaves the layout, the session lives and stays in the
    /// list (W3). Returns the session it showed.
    pub fn close_tab(&mut self, tab: TabId) -> Result<SessionId, Error> {
        let taken = self.take(tab).ok_or(Error::NoSuchTab(tab))?;
        self.tidy();
        Ok(taken.session)
    }

    /// The session is gone at the daemon (DM10): its tab, if any, goes too.
    pub fn remove_session(&mut self, session: SessionId) -> Option<TabId> {
        let tab = self.tab_of(session)?;
        self.take(tab);
        self.tidy();
        Some(tab)
    }

    /// Select `tab` in its group, make the group active and its window the
    /// active one.
    pub fn select(&mut self, tab: TabId) -> Result<(), Error> {
        let (window, group) = self.find_tab(tab).ok_or(Error::NoSuchTab(tab))?;
        let w = self.window_mut(window)?;
        w.root.group_mut(group).expect("found above").select(tab);
        w.active_group = group;
        self.active_window = window;
        Ok(())
    }

    pub fn focus_group(&mut self, group: GroupId) -> Result<(), Error> {
        let window = self.find_group(group).ok_or(Error::NoSuchGroup(group))?;
        self.window_mut(window)?.active_group = group;
        self.active_window = window;
        Ok(())
    }

    /// `ActivateTab { n }`, counted from 1 in the active group. A number past
    /// the end does nothing.
    pub fn activate_nth(&mut self, window: WindowId, n: usize) -> Result<(), Error> {
        let tab = self.window(window).ok_or(Error::NoSuchWindow(window))?.active().tabs().get(n.wrapping_sub(1)).map(|t| t.id);
        match tab {
            Some(tab) => self.select(tab),
            None => Ok(()),
        }
    }

    /// `NextTab` / `PreviousTab`: round the active group.
    pub fn cycle(&mut self, window: WindowId, delta: isize) -> Result<(), Error> {
        let group = self.window(window).ok_or(Error::NoSuchWindow(window))?.active();
        let len = group.tabs().len();
        if len == 0 {
            return Ok(());
        }
        let next = (group.selected_index() as isize + delta).rem_euclid(len as isize) as usize;
        let tab = group.tabs()[next].id;
        self.select(tab)
    }

    /// `MoveTabLeft` / `MoveTabRight`: the selected tab moves inside its strip
    /// and stops at the ends.
    pub fn shift(&mut self, window: WindowId, delta: isize) -> Result<(), Error> {
        let w = self.window_mut(window)?;
        let group = w.active_group;
        let g = w.root.group_mut(group).expect("active group");
        if !g.tabs().is_empty() {
            let to = (g.selected_index() as isize + delta).clamp(0, g.tabs().len() as isize - 1) as usize;
            g.shift_selected(to);
        }
        Ok(())
    }

    /// `FocusPane { dir }`: the geometric neighbour becomes active.
    pub fn focus(&mut self, window: WindowId, side: Side) -> Result<(), Error> {
        let w = self.window(window).ok_or(Error::NoSuchWindow(window))?;
        if let Some(next) = w.neighbour(w.active_group, side) {
            self.window_mut(window)?.active_group = next;
        }
        Ok(())
    }

    /// `MoveTabToPane { dir }`: the selected tab goes to the neighbour on that
    /// side; with no neighbour there, it splits off to that side (W11).
    pub fn move_to_pane(&mut self, window: WindowId, side: Side) -> Result<(), Error> {
        let w = self.window(window).ok_or(Error::NoSuchWindow(window))?;
        let Some(tab) = w.active().selected().map(|t| t.id) else { return Ok(()) };
        let from = w.active_group;
        let place = match w.neighbour(from, side) {
            Some(group) => Place::Group { group, index: None },
            None => Place::Edge { group: from, side },
        };
        self.move_tab(tab, place)
    }

    /// `DetachTab`: the selected tab gets a window of its own. In a window
    /// with one tab there is nothing to detach from, so the tab goes back to
    /// where it was taken from, if that group is still there (W11).
    pub fn detach(&mut self, window: WindowId, bounds: Option<Bounds>) -> Result<(), Error> {
        let w = self.window(window).ok_or(Error::NoSuchWindow(window))?;
        let Some(tab) = w.active().selected().map(|t| t.id) else { return Ok(()) };
        if w.tabs().count() > 1 {
            return self.move_tab(tab, Place::NewWindow { bounds });
        }
        let origin = self.tab(tab).and_then(|t| t.origin);
        match origin {
            Some(origin) if self.window(origin.window).is_some_and(|w| w.group(origin.group).is_some()) => {
                self.move_tab(tab, Place::Group { group: origin.group, index: None })
            }
            _ => Ok(()),
        }
    }

    // ── Windows and splits ──────────────────────────────────────────────

    /// Close `window`: its tabs are hidden, their sessions live (W9). Returns
    /// the sessions that lost their tab. The last window is not closed here.
    pub fn close_window(&mut self, window: WindowId) -> Result<Vec<SessionId>, Error> {
        let index = self.windows.iter().position(|w| w.id == window).ok_or(Error::NoSuchWindow(window))?;
        if self.windows.len() == 1 {
            return Err(Error::LastWindow);
        }
        let closed = self.windows.remove(index);
        if self.active_window == window {
            self.active_window = self.windows.last().expect("another window").id;
        }
        Ok(closed.tabs().map(|t| t.session).collect())
    }

    /// Move the border after child `boundary` of `split` by `delta`, a
    /// fraction of the split's extent. Neither side shrinks below `min`.
    pub fn resize(&mut self, split: SplitId, boundary: usize, delta: f32, min: f32) -> Result<(), Error> {
        let s = self.windows.iter_mut().find_map(|w| w.root.split_mut(split)).ok_or(Error::NoSuchSplit(split))?;
        if boundary + 1 >= s.children.len() || !delta.is_finite() {
            return Ok(());
        }
        let (a, b) = (s.children[boundary].ratio, s.children[boundary + 1].ratio);
        // A share of zero would be a group nobody can see or grab again.
        let min = min.max(0.01).min((a + b) / 2.0);
        // `min ≤ (a + b) / 2` makes the range non-empty, up to rounding.
        let (lo, hi) = (min - a, b - min);
        let d = delta.clamp(lo.min(hi), hi);
        s.children[boundary].ratio = a + d;
        s.children[boundary + 1].ratio = b - d;
        Ok(())
    }

    pub fn set_bounds(&mut self, window: WindowId, bounds: Bounds) -> Result<(), Error> {
        self.window_mut(window)?.bounds = Some(bounds);
        Ok(())
    }

    pub fn set_sidebar(&mut self, window: WindowId, sidebar: Sidebar) -> Result<(), Error> {
        self.window_mut(window)?.sidebar = sidebar;
        Ok(())
    }

    // ── Restore ─────────────────────────────────────────────────────────

    /// A layout read back from `windows.json` (W12), with the tabs of
    /// sessions the daemon no longer has taken out. A layout that breaks the
    /// invariants is refused: the caller starts from a fresh one rather than
    /// draw a tree nobody can reason about.
    pub fn restore(mut self, alive: impl Fn(SessionId) -> bool) -> Result<Self, String> {
        // Ids must stay unique after the restore, whatever the file says.
        self.next_id = self.next_id.max(self.max_id() + 1);
        let dead: Vec<SessionId> = self.sessions().into_iter().filter(|s| !alive(*s)).collect();
        for session in dead {
            self.remove_session(session);
        }
        self.check()?;
        Ok(self)
    }

    fn max_id(&self) -> u64 {
        let mut max = self.active_window.0;
        for w in &self.windows {
            max = max.max(w.id.0).max(w.active_group.0);
            w.root.visit_ids(&mut |id| max = max.max(id));
        }
        max
    }

    // ── Invariants (W2) ─────────────────────────────────────────────────

    /// Every invariant of W2; `Err` names the first one broken.
    pub fn check(&self) -> Result<(), String> {
        if self.windows.is_empty() {
            return Err("no windows".into());
        }
        if self.window(self.active_window).is_none() {
            return Err(format!("active window {:?} is not a window", self.active_window));
        }
        let mut sessions = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        let mut numbers = std::collections::HashSet::new();
        for w in &self.windows {
            if !ids.insert(w.id.0) {
                return Err(format!("id {} used twice", w.id.0));
            }
            if w.number == 0 || !numbers.insert(w.number) {
                return Err(format!("window number {} is zero or taken", w.number));
            }
            w.root.check(None, true, &mut ids)?;
            if w.group(w.active_group).is_none() {
                return Err(format!("{:?}: active group {:?} is not in the tree", w.id, w.active_group));
            }
            if w.is_empty() && self.windows.len() > 1 {
                return Err(format!("{:?} has no tabs but is not the last window", w.id));
            }
            for tab in w.tabs() {
                if !sessions.insert(tab.session) {
                    return Err(format!("{:?} is shown by two tabs", tab.session));
                }
            }
        }
        if let Some(max) = ids.iter().max()
            && *max >= self.next_id
        {
            return Err(format!("id {max} is not below the counter {}", self.next_id));
        }
        Ok(())
    }

    // ── The two halves of every move ────────────────────────────────────

    fn validate(&self, place: Place) -> Result<(), Error> {
        match place {
            Place::Group { group, .. } | Place::Edge { group, .. } => {
                self.find_group(group).map(|_| ()).ok_or(Error::NoSuchGroup(group))
            }
            Place::Window(window) => self.window(window).map(|_| ()).ok_or(Error::NoSuchWindow(window)),
            Place::NewWindow { .. } => Ok(()),
        }
    }

    /// Put a tab that is in no group at `place`, selected, in the active group
    /// of the active window. `place` is valid (`validate`), and stays valid
    /// after `take` of the moving tab: a group that loses its last tab is only
    /// removed from the tree when that is not where the tab is going (see `take`).
    fn put(&mut self, tab: Tab, place: Place) {
        let id = tab.id;
        match place {
            Place::Group { group, index } => {
                let window = self.find_group(group).expect("validated");
                let w = self.window_mut(window).expect("found");
                w.root.group_mut(group).expect("found").insert(tab, index);
                w.active_group = group;
                self.active_window = window;
            }
            Place::Edge { group, .. } if self.windows.iter().any(|w| w.group(group).is_some_and(|g| g.tabs().is_empty())) => {
                // Beside an empty window's empty group there is nothing to
                // split from: the tab simply fills it.
                self.put(tab, Place::Group { group, index: None });
            }
            Place::Edge { group, side } => {
                let window = self.find_group(group).expect("validated");
                let (gid, sid) = (GroupId(self.alloc()), SplitId(self.alloc()));
                let mut new = Group::new(gid);
                new.insert(tab, None);
                let w = self.window_mut(window).expect("found");
                w.root.insert_beside(group, side, new, sid);
                w.root.normalize();
                w.active_group = gid;
                self.active_window = window;
            }
            Place::Window(window) => {
                let group = self.window(window).expect("validated").active_group;
                self.put(tab, Place::Group { group, index: None });
            }
            Place::NewWindow { bounds } => {
                let (gid, wid) = (GroupId(self.alloc()), WindowId(self.alloc()));
                let mut group = Group::new(gid);
                group.insert(tab, None);
                // An empty window is about to close (`tidy`): its number is
                // free, so the tab that carries the only window away keeps 1.
                let taken = |n: u32| self.windows.iter().any(|w| w.number == n && !w.is_empty());
                let number = (1..).find(|n| !taken(*n)).expect("a free number");
                // The new window starts with its session list folded (W8).
                let sidebar = Sidebar { visible: false, ..Sidebar::default() };
                self.windows.push(Window { id: wid, number, bounds, sidebar, root: Node::Group(group), active_group: gid });
                self.active_window = wid;
            }
        }
        debug_assert!(self.find_tab(id).is_some());
    }

    /// A window left without tabs closes, unless it is the last one (W2).
    /// This runs after the tab has arrived, not when it leaves: carrying the
    /// only tab of the only window into a new window must not find the old
    /// one "last" and keep it.
    fn tidy(&mut self) {
        while self.windows.len() > 1 {
            let Some(empty) = self.windows.iter().find(|w| w.is_empty()).map(|w| w.id) else { break };
            let _ = self.close_window(empty);
        }
    }

    /// Take a tab out of the layout. A group left empty leaves the tree.
    fn take(&mut self, tab: TabId) -> Option<Tab> {
        let (window, group) = self.find_tab(tab)?;
        let rects = self.window(window)?.rects();
        let w = self.window_mut(window).ok()?;
        let g = w.root.group_mut(group)?;
        let taken = g.remove(tab)?;
        if !g.tabs().is_empty() {
            return Some(taken);
        }
        if matches!(w.root, Node::Group(_)) {
            // The window's only group is empty; whether the window goes is
            // decided by `tidy` once the tab has arrived where it is going.
            return Some(taken);
        }
        w.root.remove_group(group);
        w.root.normalize();
        if w.active_group == group {
            // The group nearest to the one that went takes the focus: that is
            // the one that grew into its place.
            let gone = rects.iter().find(|(g, _)| *g == group).map(|(_, r)| r.center()).expect("it was there");
            let groups = w.groups().iter().map(|g| g.id).collect::<Vec<_>>();
            w.active_group = rects
                .iter()
                .filter(|(g, _)| groups.contains(g))
                .min_by(|(_, a), (_, b)| a.center().distance(gone).total_cmp(&b.center().distance(gone)))
                .map(|(g, _)| *g)
                .expect("a split has another group");
        }
        Some(taken)
    }
}
