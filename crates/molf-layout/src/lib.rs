//! The layout of every window (W1, D79).
//!
//! ```text
//! Workspace
//! └─ Window { id, number, bounds, list_share, root, active_group,
//!    │        space, parked: [Parked { space, root, active_group }] }
//!    └─ Node = Split { axis, children: [(Node, ratio)] }   // N-ary, ≥ 2 children
//!            | Group { tabs: [Tab], selected }
//!                      Tab { id, content: Session(id) | SessionList }
//! ```
//!
//! A window draws one tree, that of its space on view; the trees of its
//! other spaces are parked beside it (W13). Readers say which they mean:
//! what is drawn — the groups, the active tab, the places a tab can be put —
//! is the tree on view; what is owned — which sessions have a tab, whether a
//! window has any, the ids — is every tree.
//!
//! Every change is a method of [`Workspace`] that leaves the invariants of W2
//! intact — [`Workspace::check`] states them, and the tests run random
//! sequences of operations against it. The window draws this model and turns
//! gestures into these calls; it never edits the tree itself. That is the whole
//! point of the crate: in the archive the truth about the layout lived in two
//! places (our tab model and the dock's tree), and every defect the owner found
//! in the window was born where the two disagreed.
//!
//! Sessions are not the model's: a tab refers to one by id, the host's
//! and its daemon's. Which sessions
//! exist is the daemon's knowledge; the model only guarantees that a session
//! is shown by at most one tab across all windows, and that a window has at
//! most one session list.

mod geometry;
mod tree;

use serde::{Deserialize, Serialize};

pub use geometry::{Axis, Bounds, ListEdge, Point, Rect, Side, Zone, drop_zone};
pub use tree::{Child, Content, Group, Node, Split, Tab};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);
    };
}

/// A session: which host's daemon holds it, and that daemon's name for
/// it (spec/remote.md RM9). The model never makes one up, and knows
/// nothing of hosts beyond telling two of them apart: which number is
/// which machine is the window's to say.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct SessionId {
    pub host: u16,
    pub id: u64,
}

impl SessionId {
    pub const fn new(host: u16, id: u64) -> Self {
        Self { host, id }
    }
}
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
    /// The session already has a tab (W2), or the window its list: reveal
    /// that one instead.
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

/// A broken invariant of W2, as [`Workspace::check`] finds it. For developers
/// only: a layout that breaks one is a defect of the model or a damaged
/// `windows.json`, and the person is told that the file was set aside, not
/// which invariant it broke.
#[derive(Clone, PartialEq, Debug)]
pub enum Invalid {
    NoWindows,
    NoActiveWindow(WindowId),
    IdTwice(u64),
    /// Zero, or the number of another window too.
    WindowNumber(u32),
    NoActiveGroup {
        window: WindowId,
        group: GroupId,
    },
    EmptyWindow(WindowId),
    TwoLists(WindowId),
    ShownTwice(SessionId),
    IdNotBelowCounter {
        id: u64,
        next_id: u64,
    },
    EmptyGroupInSplit(GroupId),
    SelectedPastEnd(GroupId),
    TooFewChildren {
        split: SplitId,
        children: usize,
    },
    SameAxisAsParent(SplitId),
    Shares {
        split: SplitId,
        shares: Vec<f32>,
    },
    ListShare {
        window: WindowId,
        share: f32,
    },
    Bounds {
        window: WindowId,
        bounds: Bounds,
    },
    /// A space on view in the window is parked in it too, or two parked
    /// trees have one space.
    SpaceTwice(WindowId),
    /// A parked tree with no terminal, or with the session list in it.
    Parked(WindowId),
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Invalid::NoWindows => write!(f, "the layout has no windows"),
            Invalid::NoActiveWindow(window) => write!(f, "the active window {window:?} is not among the windows"),
            Invalid::IdTwice(id) => write!(f, "id {id} is used twice"),
            Invalid::WindowNumber(number) => write!(f, "window number {number} is zero or taken twice"),
            Invalid::NoActiveGroup { window, group } => {
                write!(f, "{group:?}, the active group of {window:?}, is not in its tree")
            }
            Invalid::EmptyWindow(window) => write!(f, "{window:?} has no tabs but is not the last window"),
            Invalid::TwoLists(window) => write!(f, "{window:?} shows the session list twice"),
            Invalid::ShownTwice(session) => write!(f, "{session:?} is shown by two tabs"),
            Invalid::IdNotBelowCounter { id, next_id } => write!(f, "id {id} is not below the counter {next_id}"),
            Invalid::EmptyGroupInSplit(group) => write!(f, "{group:?} is empty inside a split"),
            Invalid::SelectedPastEnd(group) => write!(f, "{group:?} selects past its last tab"),
            Invalid::TooFewChildren { split, children } => {
                write!(f, "{split:?} has {children} children, fewer than two")
            }
            Invalid::SameAxisAsParent(split) => write!(f, "{split:?} splits along the axis of its parent"),
            Invalid::Shares { split, shares } => {
                write!(f, "{split:?} has shares {shares:?}: not all positive, or not summing to 1")
            }
            Invalid::ListShare { window, share } => {
                write!(f, "{window:?} keeps a list width of {share}, not between 0 and 1")
            }
            Invalid::Bounds { window, bounds } => {
                write!(f, "{window:?} has bounds {bounds:?}: not finite, or of no size")
            }
            Invalid::SpaceTwice(window) => write!(f, "{window:?} keeps one space in two trees"),
            Invalid::Parked(window) => {
                write!(f, "{window:?} parks a tree with no terminal, or with the session list")
            }
        }
    }
}

impl std::error::Error for Invalid {}

/// Where a session is shown, as one window sees it (S1): the session list
/// draws each row by this.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Whereabouts {
    /// In no window.
    Hidden,
    /// In this window; `selected` when its tab is the selected one of the
    /// active group.
    Here { selected: bool },
    /// In another window, by that window's number.
    Elsewhere { number: u32 },
}

/// The share of the window the session list takes when it is shown at an
/// edge and has no width of its own yet: 264 of the 1100 pixels a new
/// window has (D333) — room for a project's name beside its buttons.
pub const LIST_SHARE: f32 = 0.24;

fn list_share() -> f32 {
    LIST_SHARE
}

/// A set of tabs a window shows one at a time (W13): a folder of the
/// session list on a host — a project or a repository by its root, or the
/// host's "Other" (`root: None`). The model knows nothing of projects:
/// which session belongs where is the window's to say, and a tab stays in
/// the space it was filed in whatever its session does since.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Space {
    pub host: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// A space of a window that is not on view, as it was left: its tree, its
/// active group, every selection in it. `space: None` holds the tabs not
/// sorted into a space yet (W13).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Parked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Space>,
    root: Node,
    active_group: GroupId,
}

impl Parked {
    pub fn root(&self) -> &Node {
        &self.root
    }

    fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.root.groups().flat_map(|g| g.tabs().iter())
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
    /// The width the session list had when it was last hidden from an edge,
    /// as a share of the window: showing it again puts it back as it was.
    #[serde(default = "list_share")]
    pub list_share: f32,
    /// A list alone fills the model's root, so geometry cannot recover
    /// its edge until a terminal arrives. Keep it across empty spaces.
    #[serde(default)]
    list_edge: ListEdge,
    root: Node,
    active_group: GroupId,
    /// The space on view (W13); `None` — not sorted into one: a layout
    /// written before spaces, a window before its first terminal's folder
    /// is known, every window with `sidebar.workspaces` off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    space: Option<Space>,
    /// The window's other spaces that have tabs, each as it was left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parked: Vec<Parked>,
}

impl Window {
    fn new(id: WindowId, number: u32, bounds: Option<Bounds>, group: Group) -> Self {
        Window {
            id,
            number,
            bounds,
            list_share: LIST_SHARE,
            list_edge: ListEdge::Left,
            active_group: group.id,
            root: Node::Group(group),
            space: None,
            parked: Vec::new(),
        }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    /// The space on view (W13); `None` when the window is not sorted.
    pub fn space(&self) -> Option<&Space> {
        self.space.as_ref()
    }

    pub fn list_edge(&self) -> ListEdge {
        let group = self.list_tab().and_then(|tab| self.root.group_of_tab(tab));
        self.rects().into_iter().find(|(id, rect)| Some(*id) == group && rect.w < 0.999).map_or(
            self.list_edge,
            |(_, rect)| {
                if rect.center().x > 0.5 { ListEdge::Right } else { ListEdge::Left }
            },
        )
    }

    /// The window's spaces not on view, as they were left.
    pub fn parked(&self) -> &[Parked] {
        &self.parked
    }

    /// The tree on view, then the parked ones.
    fn trees(&self) -> impl Iterator<Item = &Node> {
        std::iter::once(&self.root).chain(self.parked.iter().map(|p| &p.root))
    }

    /// Every tab the window owns, in the tree on view or a parked one.
    pub fn all_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.trees().flat_map(|tree| tree.groups().flat_map(|g| g.tabs().iter()))
    }

    /// The space of the tree that holds `tab`: `None` when the window has
    /// no such tab, `Some(None)` for an unsorted tree.
    pub fn space_of_tab(&self, tab: TabId) -> Option<Option<&Space>> {
        if self.root.group_of_tab(tab).is_some() {
            return Some(self.space.as_ref());
        }
        self.parked.iter().find(|p| p.root.group_of_tab(tab).is_some()).map(|p| p.space.as_ref())
    }

    /// A group of any of the window's trees.
    fn group_anywhere(&self, id: GroupId) -> Option<&Group> {
        self.trees().find_map(|tree| tree.group(id))
    }

    /// The terminal the window is about: the selected tab of the active
    /// group, or of the first group of terminals when the list is active.
    fn front_terminal(&self) -> Option<SessionId> {
        self.active()
            .selected()
            .and_then(Tab::session)
            .or_else(|| self.groups().filter(|g| !g.only_list()).find_map(|g| g.selected()?.session()))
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

    /// Every group, in the order they are drawn.
    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.root.groups()
    }

    /// The tabs on view.
    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.groups().flat_map(|g| g.tabs().iter())
    }

    /// No tab in any of its trees: a window with a project on view that has
    /// none, and tabs in another, is not empty (W13).
    pub fn is_empty(&self) -> bool {
        self.all_tabs().next().is_none()
    }

    /// The tab of this window's session list, if it is shown.
    pub fn list_tab(&self) -> Option<TabId> {
        self.tabs().find(|t| t.is_list()).map(|t| t.id)
    }

    /// How many terminals the window has, on view or parked; the list is not
    /// one.
    pub fn terminals(&self) -> usize {
        self.all_tabs().filter(|t| t.session().is_some()).count()
    }

    /// Every group's place in the unit square. Neighbours for keyboard focus
    /// are found here (W11), so pixels and minimum sizes do not enter into it.
    pub fn rects(&self) -> Vec<(GroupId, Rect)> {
        let mut out = Vec::new();
        self.root.rects(Rect::UNIT, &mut out);
        out
    }

    /// Everything but `bounds` (see `Workspace::revision`).
    fn same_layout(&self, other: &Window) -> bool {
        self.id == other.id
            && self.number == other.number
            // Bit for bit: any change of the share is a change of the
            // layout, however small.
            && self.list_share.to_bits() == other.list_share.to_bits()
            && self.list_edge == other.list_edge
            && self.root == other.root
            && self.active_group == other.active_group
            && self.space == other.space
            && self.parked == other.parked
    }

    /// The group next to `from` on `side`, by geometry rather than tree order
    /// (W11): the tree of `[[a / b] | c]` has no notion that `b` is left of `c`.
    pub fn neighbour(&self, from: GroupId, side: Side) -> Option<GroupId> {
        geometry::neighbour(&self.rects(), from, side)
    }
}

/// A tab taken out of the layout (`Workspace::take`), and the window that lost
/// its last terminal with it, if one did. The window is closed by `tidy` once
/// the operation is done, unless a terminal came back to it — which only the
/// operation knows, so this is handed to it rather than kept in the model.
struct Taken {
    tab: Tab,
    orphaned: Option<WindowId>,
    /// The space of the tree it was in: a tab carried into a window of its
    /// own brings it (W13).
    space: Option<Space>,
}

/// Where a tab came from when it was carried into a window of its own, so that
/// `DetachTab` in that window can take it back (W11).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Origin {
    window: WindowId,
    group: GroupId,
}

/// Read back through `RawWorkspace`: a file is taken in only if it keeps
/// every invariant, so a layout that holds together is all this type can be.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "RawWorkspace")]
pub struct Workspace {
    windows: Vec<Window>,
    active_window: WindowId,
    /// One counter for every id: tabs, groups, splits and windows are never
    /// reused within a layout, including across a restore.
    next_id: u64,
    /// See [`Workspace::revision`]. Not written down: it counts changes
    /// within one run, and a layout read back starts again from zero.
    #[serde(skip)]
    revision: u64,
}

/// How many changes led to a layout is not part of what the layout is.
impl PartialEq for Workspace {
    fn eq(&self, other: &Self) -> bool {
        self.windows == other.windows && self.active_window == other.active_window && self.next_id == other.next_id
    }
}

/// `windows.json` as written, before it is known to hold together.
#[derive(Deserialize)]
struct RawWorkspace {
    windows: Vec<Window>,
    active_window: WindowId,
    next_id: u64,
}

impl TryFrom<RawWorkspace> for Workspace {
    type Error = Invalid;

    fn try_from(raw: RawWorkspace) -> Result<Self, Invalid> {
        let mut ws =
            Workspace { windows: raw.windows, active_window: raw.active_window, next_id: raw.next_id, revision: 0 };
        // A counter behind the ids in the file is mended rather than refused:
        // moving it forward costs nothing and keeps new ids unique.
        ws.next_id = ws.next_id.max(ws.max_id() + 1);
        ws.check()?;
        Ok(ws)
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspace {
    /// One empty window: what there is before the first terminal.
    pub fn new() -> Self {
        let mut ws = Self { windows: Vec::new(), active_window: WindowId(0), next_id: 1, revision: 0 };
        let group = Group::new(GroupId(ws.alloc()));
        let id = WindowId(ws.alloc());
        ws.windows.push(Window::new(id, 1, None, group));
        ws.active_window = id;
        ws
    }

    /// Run one operation and move the revision if a window came out of it
    /// different. Comparing is simpler and surer than deciding at every exit
    /// of every operation whether it changed anything, and a layout is a few
    /// windows of a few tabs: the copy costs nothing beside a frame.
    fn change<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.windows.clone();
        let result = f(self);
        let same =
            before.len() == self.windows.len() && before.iter().zip(&self.windows).all(|(a, b)| a.same_layout(b));
        if !same {
            self.revision += 1;
        }
        result
    }

    fn alloc(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    // ── Reading ─────────────────────────────────────────────────────────

    /// Moves whenever an operation changes the layout of a window — its
    /// tree, its tabs, which of them is selected, which group is active, the
    /// width its list comes back at — and only then. Where a window stands on
    /// the screen (`set_bounds`) and which window has the desktop's focus
    /// (`set_active_window`) are not its layout: they are news from the
    /// desktop, and a window that puts the keyboard where the model says on
    /// every move of this counter must not do so on them — that takes the
    /// keyboard from whatever has it, a dialog included. By how much it moves
    /// says nothing.
    pub fn revision(&self) -> u64 {
        self.revision
    }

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

    /// The window and group that hold `tab`, in the tree on view or a
    /// parked one.
    pub fn find_tab(&self, tab: TabId) -> Option<(WindowId, GroupId)> {
        self.windows.iter().find_map(|w| w.trees().find_map(|tree| tree.group_of_tab(tab)).map(|g| (w.id, g)))
    }

    /// The window that holds `tab`, on view or parked.
    fn window_of_tab(&self, tab: TabId) -> Option<WindowId> {
        self.windows.iter().find(|w| w.all_tabs().any(|t| t.id == tab)).map(|w| w.id)
    }

    pub fn tab(&self, tab: TabId) -> Option<&Tab> {
        self.windows.iter().flat_map(|w| w.all_tabs()).find(|t| t.id == tab)
    }

    /// The tab that shows `session`, if one does, on view or parked.
    pub fn tab_of(&self, session: SessionId) -> Option<TabId> {
        self.windows.iter().flat_map(|w| w.all_tabs()).find(|t| t.session() == Some(session)).map(|t| t.id)
    }

    /// The window a tab of `session` is in, or `None` when it is hidden.
    pub fn window_of(&self, session: SessionId) -> Option<WindowId> {
        self.window_showing(session).map(|w| w.id)
    }

    fn window_showing(&self, session: SessionId) -> Option<&Window> {
        self.windows.iter().find(|w| w.all_tabs().any(|t| t.session() == Some(session)))
    }

    /// Where `session` is shown, as the window `here` sees it; a tab in a
    /// space not on view is here, and not selected.
    pub fn whereabouts(&self, session: SessionId, here: WindowId) -> Whereabouts {
        match self.window_showing(session) {
            None => Whereabouts::Hidden,
            Some(w) if w.id == here => Whereabouts::Here { selected: self.selected_session(here) == Some(session) },
            Some(w) => Whereabouts::Elsewhere { number: w.number },
        }
    }

    /// The window numbered `number` (W8), as `MoveTabToWindow` names it.
    pub fn window_numbered(&self, number: u32) -> Option<&Window> {
        self.windows.iter().find(|w| w.number == number)
    }

    /// The first of `sessions` that has a tab on view in `window`: with the
    /// sessions newest first, the tab last looked at there.
    pub fn first_shown_in(&self, window: WindowId, sessions: impl IntoIterator<Item = SessionId>) -> Option<TabId> {
        let w = self.window(window)?;
        sessions.into_iter().find_map(|s| w.tabs().find(|t| t.session() == Some(s)).map(|t| t.id))
    }

    pub fn find_group(&self, group: GroupId) -> Option<WindowId> {
        self.windows.iter().find(|w| w.group(group).is_some()).map(|w| w.id)
    }

    /// The selected tab of the active group of `window`.
    pub fn selected_tab(&self, window: WindowId) -> Option<TabId> {
        self.window(window)?.active().selected().map(|t| t.id)
    }

    /// The session of the selected tab of the active group of `window`;
    /// `None` when that is the list, or nothing.
    pub fn selected_session(&self, window: WindowId) -> Option<SessionId> {
        self.window(window)?.active().selected()?.session()
    }

    /// The session the person is looking at (S10): the selected one of the
    /// active window. A session shown in a second, inactive group is not.
    pub fn front_session(&self) -> Option<SessionId> {
        self.selected_session(self.active_window)
    }

    /// Every session that has a tab, on view or parked, in window and tree
    /// order.
    pub fn sessions(&self) -> Vec<SessionId> {
        self.windows.iter().flat_map(|w| w.all_tabs()).filter_map(Tab::session).collect()
    }

    /// Whether a window holds terminals not sorted into a space (W13): its
    /// tree on view while it has none, or the parked tree of those.
    pub fn has_unsorted(&self) -> bool {
        self.windows.iter().any(|w| {
            (w.space.is_none() && w.tabs().any(|t| t.session().is_some())) || w.parked.iter().any(|p| p.space.is_none())
        })
    }

    // ── Tabs ────────────────────────────────────────────────────────────

    /// Show `session` in a new tab at `place`; the tab is selected and its
    /// group becomes active.
    pub fn open(&mut self, session: SessionId, place: Place) -> Result<TabId, Error> {
        self.change(|ws| {
            if let Some(existing) = ws.tab_of(session) {
                return Err(Error::AlreadyShown(existing));
            }
            ws.validate(place)?;
            let tab = Tab { id: TabId(ws.alloc()), content: Content::Session(session), origin: None };
            let id = tab.id;
            ws.put(tab, place);
            // The first tab opened into a new window from an empty last window
            // leaves that window empty and no longer last.
            ws.tidy(None);
            Ok(id)
        })
    }

    /// Carry `tab` to `place` (W1). The same tab arrives: its view is not
    /// rebuilt and not detached from the daemon (W3). A move that would leave
    /// nothing changed — a lone tab to the edge of its own group — is a no-op.
    pub fn move_tab(&mut self, tab: TabId, place: Place) -> Result<(), Error> {
        self.change(|ws| {
            let (from_window, from_group) = ws.find_tab(tab).ok_or(Error::NoSuchTab(tab))?;
            ws.validate(place)?;
            // A window has one session list: another window's stays where it is.
            if ws.tab(tab).is_some_and(Tab::is_list)
                && let Some(to) = ws.window_of_place(place)
                && to != from_window
                && let Some(existing) = ws.window(to).and_then(Window::list_tab)
            {
                return Err(Error::AlreadyShown(existing));
            }
            let lone =
                ws.window(from_window).and_then(|w| w.group_anywhere(from_group)).is_some_and(|g| g.tabs().len() == 1);
            match place {
                Place::Group { group, index } if group == from_group => {
                    let window = ws.window_mut(from_window)?;
                    let g = window.root.group_mut(group).expect("found above");
                    g.reorder(tab, index);
                    window.active_group = group;
                    ws.active_window = from_window;
                    return Ok(());
                }
                Place::Edge { group, .. } if group == from_group && lone => return Ok(()),
                // A tab parked in this window is not on view: it goes the
                // generic way below, whose `put(Place::Window)` gives the list
                // standing alone its own width beside the first terminal. The
                // shortcut would split the list and the terminal half and half.
                Place::Window(window)
                    if window == from_window && ws.window(window).is_some_and(|w| w.group(from_group).is_some()) =>
                {
                    let active = ws.window(window).expect("validated").active_group;
                    if active == from_group {
                        return Ok(());
                    }
                    return ws.move_tab(tab, ws.terminal_place(window));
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
            // The only terminal of a window carried into a window of its own is
            // the window moving: its session list goes along, where it stood.
            let carried_list = match place {
                Place::NewWindow { .. } if ws.tab(tab).is_some_and(|t| t.session().is_some()) => {
                    let w = ws.window(from_window).expect("found above");
                    w.list_tab()
                        .filter(|_| w.terminals() == 1)
                        .map(|list| (list, ws.list_edge(from_window), w.list_share))
                }
                _ => None,
            };
            let Taken { tab: mut moving, orphaned, space } = ws.take(tab).expect("found above");
            moving.origin = origin;
            ws.put(moving, place);
            // Carried into a window of its own, a tab brings its space (W13):
            // a project's terminal torn off is that project's window.
            if let Place::NewWindow { .. } = place {
                let to = ws.active_window;
                ws.window_mut(to).expect("just made").space = space;
            }
            if let Some((list, edge, share)) = carried_list {
                let to = ws.active_window;
                let list = ws.take(list).expect("the list is in its window").tab;
                let w = ws.window_mut(to).expect("just made");
                w.list_share = share;
                ws.place_list(to, list, edge);
                ws.active_window = to;
            }
            ws.tidy(orphaned);
            Ok(())
        })
    }

    /// Hide `tab`: it leaves the layout, the session lives and stays in the
    /// list (W3). Returns what it showed.
    pub fn close_tab(&mut self, tab: TabId) -> Result<Content, Error> {
        self.change(|ws| {
            if ws.tab(tab).is_some_and(Tab::is_list) {
                let (window, _) = ws.find_tab(tab).ok_or(Error::NoSuchTab(tab))?;
                ws.hide_list(window)?;
                return Ok(Content::SessionList);
            }
            let Taken { tab: taken, orphaned, .. } = ws.take(tab).ok_or(Error::NoSuchTab(tab))?;
            ws.tidy(orphaned);
            Ok(taken.content)
        })
    }

    // ── The session list ────────────────────────────────────────────────

    /// Show the session list of `window` at its `edge`, as wide as it was
    /// when last hidden; already shown, it is selected where it is. The
    /// active group stays: showing the list does not move the keyboard.
    pub fn show_list(&mut self, window: WindowId, edge: ListEdge) -> Result<TabId, Error> {
        self.change(|ws| {
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            if let Some(tab) = w.list_tab() {
                let group = w.root.group_of_tab(tab).expect("the tab is in this window");
                ws.window_mut(window)?.root.group_mut(group).expect("found").select(tab);
                return Ok(tab);
            }
            let tab = Tab { id: TabId(ws.alloc()), content: Content::SessionList, origin: None };
            let id = tab.id;
            ws.place_list(window, tab, edge);
            Ok(id)
        })
    }

    /// Put the list's tab at the `edge` of `window`, `list_share` wide; into
    /// an empty window it fills it.
    fn place_list(&mut self, window: WindowId, tab: Tab, edge: ListEdge) {
        let (gid, sid) = (GroupId(self.alloc()), SplitId(self.alloc()));
        let w = self.window_mut(window).expect("validated");
        w.list_edge = edge;
        if let Node::Group(g) = &mut w.root
            && g.tabs().is_empty()
        {
            g.insert(tab, None);
            return;
        }
        let mut group = Group::new(gid);
        group.insert(tab, None);
        let share = w.list_share.clamp(0.05, 0.9);
        let side = edge.side();
        w.root.wrap(sid, side.axis(), Node::Group(group), share, side.is_after());
        w.root.normalize();
    }

    /// The edge the list of `window` stands nearer to.
    fn list_edge(&self, window: WindowId) -> ListEdge {
        self.window(window).expect("validated").list_edge()
    }

    /// `ToggleSidebar`: the list of `window` hidden when it is shown, and
    /// shown at `edge` when it is not.
    pub fn toggle_list(&mut self, window: WindowId, edge: ListEdge) -> Result<(), Error> {
        match self.window(window).ok_or(Error::NoSuchWindow(window))?.list_tab() {
            Some(_) => self.hide_list(window),
            None => self.show_list(window, edge).map(drop),
        }
    }

    /// Hide the session list of `window`; a window left with nothing closes,
    /// unless it is the last (W2). Its width is kept for the next show when
    /// it stood the full height of the window at an edge.
    pub fn hide_list(&mut self, window: WindowId) -> Result<(), Error> {
        self.change(|ws| {
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            let Some(tab) = w.list_tab() else { return Ok(()) };
            let group = w.root.group_of_tab(tab).expect("the tab is in this window");
            let edge =
                w.rects().into_iter().find(|(g, _)| *g == group).map(|(_, r)| r).filter(|r| r.h > 0.999 && r.w < 0.999);
            if let Some(rect) = edge {
                ws.window_mut(window)?.list_share = rect.w;
            }
            // The list is no terminal: taking it orphans nothing.
            ws.take(tab);
            ws.tidy(None);
            Ok(())
        })
    }

    /// Where a terminal opened "in this window" goes: the active group,
    /// unless that group holds only the session list. Then the nearest group
    /// with terminals takes it — a click into the list must not make the next
    /// terminal a split of its own — and with none, it goes beside the list,
    /// on the side away from the window's edge the list stands at.
    fn terminal_place(&self, window: WindowId) -> Place {
        let w = self.window(window).expect("validated");
        let group = w.active_group;
        if !w.active().only_list() {
            return Place::Group { group, index: None };
        }
        let rects = w.rects();
        let from = rects.iter().find(|(g, _)| *g == group).map(|(_, r)| *r).expect("the active group has a place");
        let nearest = rects
            .iter()
            .filter(|(g, _)| w.group(*g).is_some_and(|g| !g.only_list()))
            .min_by(|(_, a), (_, b)| a.center().distance(from.center()).total_cmp(&b.center().distance(from.center())))
            .map(|(g, _)| *g);
        match nearest {
            Some(group) => Place::Group { group, index: None },
            None => {
                Place::Edge { group, side: if w.list_edge() == ListEdge::Right { Side::Left } else { Side::Right } }
            }
        }
    }

    fn window_of_place(&self, place: Place) -> Option<WindowId> {
        match place {
            Place::Group { group, .. } | Place::Edge { group, .. } => self.find_group(group),
            Place::Window(window) => Some(window),
            Place::NewWindow { .. } => None,
        }
    }

    /// Every strip in the order of the session list (D123): a strip is the
    /// list laid on its side, showing the sessions open in its group. The
    /// list's tab stands first; a session the list does not rank keeps its
    /// place after the ranked ones. The model does not know the list — the
    /// daemon does — so whoever does asks for this after every change of
    /// either. A strip already in order is no change.
    pub fn follow_order(&mut self, rank: impl Fn(SessionId) -> Option<usize>) {
        self.change(|ws| {
            for window in &mut ws.windows {
                window.root.visit_groups_mut(&mut |group| group.sort_by_rank(&rank));
                for parked in &mut window.parked {
                    parked.root.visit_groups_mut(&mut |group| group.sort_by_rank(&rank));
                }
            }
        })
    }

    /// The session is gone at the daemon (DM10): its tab, if any, goes too.
    pub fn remove_session(&mut self, session: SessionId) -> Option<TabId> {
        self.change(|ws| {
            let tab = ws.tab_of(session)?;
            let orphaned = ws.take(tab).and_then(|taken| taken.orphaned);
            ws.tidy(orphaned);
            Some(tab)
        })
    }

    /// Select `tab` in its group, make the group active and its window the
    /// active one. A tab in a space not on view brings its space (W13).
    pub fn select(&mut self, tab: TabId) -> Result<(), Error> {
        self.change(|ws| {
            let window = ws.window_of_tab(tab).ok_or(Error::NoSuchTab(tab))?;
            let space = ws.window(window).and_then(|w| w.space_of_tab(tab)).map(|space| space.cloned());
            if let Some(space) = space
                && ws.window(window).is_some_and(|w| w.space != space)
            {
                ws.switch_space(window, space)?;
            }
            let (window, group) = ws.find_tab(tab).ok_or(Error::NoSuchTab(tab))?;
            let w = ws.window_mut(window)?;
            w.root.group_mut(group).expect("found above").select(tab);
            w.active_group = group;
            ws.active_window = window;
            Ok(())
        })
    }

    pub fn focus_group(&mut self, group: GroupId) -> Result<(), Error> {
        self.change(|ws| {
            let window = ws.find_group(group).ok_or(Error::NoSuchGroup(group))?;
            ws.window_mut(window)?.active_group = group;
            ws.active_window = window;
            Ok(())
        })
    }

    /// `ActivateTab { n }`, counted from 1 in the active group; nine is the
    /// last tab however many there are, as in browsers. A number past the end,
    /// or zero, does nothing.
    pub fn activate_nth(&mut self, window: WindowId, n: usize) -> Result<(), Error> {
        self.change(|ws| {
            let tabs = ws.window(window).ok_or(Error::NoSuchWindow(window))?.active().tabs();
            let index = if n == 9 { tabs.len().checked_sub(1) } else { n.checked_sub(1) };
            let tab = index.and_then(|i| tabs.get(i)).map(|t| t.id);
            match tab {
                Some(tab) => ws.select(tab),
                None => Ok(()),
            }
        })
    }

    /// `NextTab` / `PreviousTab`: round the active group.
    pub fn cycle(&mut self, window: WindowId, delta: isize) -> Result<(), Error> {
        self.change(|ws| {
            let group = ws.window(window).ok_or(Error::NoSuchWindow(window))?.active();
            let len = group.tabs().len();
            if len == 0 {
                return Ok(());
            }
            let next = (group.selected_index() as isize + delta).rem_euclid(len as isize) as usize;
            let tab = group.tabs()[next].id;
            ws.select(tab)
        })
    }

    /// `FocusPane { dir }`: the geometric neighbour becomes active.
    pub fn focus(&mut self, window: WindowId, side: Side) -> Result<(), Error> {
        self.change(|ws| {
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            if let Some(next) = w.neighbour(w.active_group, side) {
                ws.window_mut(window)?.active_group = next;
            }
            Ok(())
        })
    }

    /// `MoveTabToPane { dir }`: the selected tab goes to the neighbour on that
    /// side; with no neighbour there, it splits off to that side (W11).
    pub fn move_to_pane(&mut self, window: WindowId, side: Side) -> Result<(), Error> {
        self.change(|ws| {
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            let Some(tab) = w.active().selected().map(|t| t.id) else { return Ok(()) };
            let from = w.active_group;
            let place = match w.neighbour(from, side) {
                Some(group) => Place::Group { group, index: None },
                None => Place::Edge { group: from, side },
            };
            ws.move_tab(tab, place)
        })
    }

    /// `DetachTab`: the selected tab gets a window of its own. In a window
    /// with one terminal there is nothing to detach from, so the terminal
    /// goes back to where it was taken from, if there is anywhere (W11).
    ///
    /// The session list does not count as a tab here: detaching the only
    /// terminal of `[terminal | list]` would carry the list along (`move_tab`)
    /// and close the old window — the same window again under a new id.
    pub fn detach(&mut self, window: WindowId, bounds: Option<Bounds>) -> Result<(), Error> {
        self.change(|ws| {
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            let Some(tab) = w.active().selected().map(|t| t.id) else { return Ok(()) };
            let terminal = ws.tab(tab).is_some_and(|t| t.session().is_some());
            if terminal && ws.reattach_target(window).is_some() {
                return ws.reattach(window);
            }
            // A terminal stays behind, or the window would only move — one
            // parked in another space too (W13).
            let stays = w.all_tabs().any(|t| t.id != tab && t.session().is_some());
            if stays {
                return ws.move_tab(tab, Place::NewWindow { bounds });
            }
            Ok(())
        })
    }

    /// The window's only terminal back to where it came from
    /// ([`reattach_target`](Self::reattach_target)), whatever tab is selected:
    /// the arrow in the window's strip means the terminal, and with the list
    /// selected `DetachTab` would take the list out instead. Nothing to do
    /// without a target.
    pub fn reattach(&mut self, window: WindowId) -> Result<(), Error> {
        self.change(|ws| {
            let Some(target) = ws.reattach_target(window) else { return Ok(()) };
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            let Some(tab) = w.all_tabs().find(|t| t.session().is_some()).map(|t| t.id) else { return Ok(()) };
            ws.move_tab(tab, target)
        })
    }

    /// Where the only terminal of `window` goes back to (W22, P17 in the
    /// archive): the group it was taken from, while it is there; else the
    /// oldest other window. `None` with more terminals than one, or with no
    /// other window. Not written down: after a restart only the fallback is
    /// left, as in the archive.
    pub fn reattach_target(&self, window: WindowId) -> Option<Place> {
        let w = self.window(window)?;
        if w.terminals() != 1 {
            return None;
        }
        let tab = w.all_tabs().find(|t| t.session().is_some())?;
        match tab.origin {
            Some(origin)
                if origin.window != window
                    && self.window(origin.window).is_some_and(|w| w.group(origin.group).is_some()) =>
            {
                Some(Place::Group { group: origin.group, index: None })
            }
            _ => self.windows.iter().filter(|w| w.id != window).min_by_key(|w| w.id).map(|w| Place::Window(w.id)),
        }
    }

    // ── Spaces (W13) ────────────────────────────────────────────────────

    /// `window` shows the tree of `to`, as it was left, or an empty island
    /// when it has none; the tree on view is parked as it is, unless it is
    /// left with no tab. The session list belongs to the window, not to a
    /// space: it comes back at the edge it stood at, as wide as it was —
    /// one that stood in a group of terminals comes back at its edge.
    /// Already on `to`, the window only becomes the active one.
    pub fn switch_space(&mut self, window: WindowId, to: Option<Space>) -> Result<(), Error> {
        self.change(|ws| {
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            if w.space == to {
                ws.active_window = window;
                return Ok(());
            }
            // Out as `hide_list` takes it, its width kept when it stood the
            // full height of the window at an edge.
            let list = match w.list_tab() {
                Some(tab) => {
                    let edge = ws.list_edge(window);
                    let group = w.root.group_of_tab(tab).expect("the tab is in this window");
                    let rect = w.rects().into_iter().find(|(g, _)| *g == group).map(|(_, r)| r);
                    if let Some(rect) = rect.filter(|r| r.h > 0.999 && r.w < 0.999) {
                        ws.window_mut(window)?.list_share = rect.w;
                    }
                    // Removing a group normally gives its width to its
                    // neighbour. A sidebar is outside the island: parking
                    // it must preserve the island's relative split widths.
                    let shares = match &ws.window(window).expect("validated").root {
                        Node::Split(split) if split.axis == Axis::Horizontal => split
                            .children
                            .iter()
                            .position(|child| matches!(&child.node, Node::Group(g) if g.id == group && g.only_list()))
                            .map(|index| {
                                split
                                    .children
                                    .iter()
                                    .enumerate()
                                    .filter(|(i, _)| *i != index)
                                    .map(|(_, child)| child.ratio)
                                    .collect::<Vec<_>>()
                            }),
                        _ => None,
                    };
                    let tab = ws.take(tab).expect("the list is in this window").tab;
                    if let Some(shares) = shares.filter(|shares| shares.len() > 1)
                        && let Node::Split(split) = &mut ws.window_mut(window)?.root
                    {
                        let total: f32 = shares.iter().sum();
                        for (child, share) in split.children.iter_mut().zip(shares) {
                            child.ratio = share / total;
                        }
                    }
                    Some((tab, edge))
                }
                None => None,
            };
            let fresh = GroupId(ws.alloc());
            let w = ws.window_mut(window)?;
            let (root, active) = match w.parked.iter().position(|p| p.space == to) {
                Some(i) => {
                    let parked = w.parked.remove(i);
                    (parked.root, parked.active_group)
                }
                None => (Node::Group(Group::new(fresh)), fresh),
            };
            let old_root = std::mem::replace(&mut w.root, root);
            let old_active = std::mem::replace(&mut w.active_group, active);
            let old_space = std::mem::replace(&mut w.space, to);
            if old_root.groups().any(|g| !g.tabs().is_empty()) {
                w.parked.push(Parked { space: old_space, root: old_root, active_group: old_active });
            }
            if let Some((list, edge)) = list {
                ws.place_list(window, list, edge);
            }
            ws.active_window = window;
            Ok(())
        })
    }

    /// Show `session` in `window`'s tree of `space`: on view, as `open` at
    /// the window does; parked, in the active group of that tree — made
    /// when there is none — and selected there, quietly: neither the space
    /// on view nor the active window changes. A terminal asked for in a
    /// project arrives in it after the person went to another (W13).
    pub fn open_in(&mut self, session: SessionId, window: WindowId, space: Option<Space>) -> Result<TabId, Error> {
        self.change(|ws| {
            if let Some(existing) = ws.tab_of(session) {
                return Err(Error::AlreadyShown(existing));
            }
            let w = ws.window(window).ok_or(Error::NoSuchWindow(window))?;
            if w.space == space {
                return ws.open(session, Place::Window(window));
            }
            let tab = Tab { id: TabId(ws.alloc()), content: Content::Session(session), origin: None };
            let id = tab.id;
            ws.park(window, space, tab, true);
            Ok(id)
        })
    }

    /// Every window's terminals that are not sorted into a space yet, into
    /// the space `space_of` says each session's folder is (W13). A window
    /// with none on view takes the space of its terminal in front — and
    /// waits, unsorted, while that one's folder is not known; with no
    /// terminal in front, of the first it knows. That tree keeps its splits,
    /// the others' tabs go to their spaces, one group each in the order they
    /// stood, and those `space_of` does not know yet wait apart until it
    /// does. A tab once sorted is never sorted again: membership stays where
    /// it was put.
    pub fn sort_spaces(&mut self, space_of: impl Fn(SessionId) -> Option<Space>) {
        self.change(|ws| {
            let active = ws.active_window;
            let ids: Vec<WindowId> = ws.windows.iter().map(|w| w.id).collect();
            for window in ids {
                ws.sort_window(window, &space_of);
            }
            ws.active_window = active;
        })
    }

    fn sort_window(&mut self, window: WindowId, space_of: &impl Fn(SessionId) -> Option<Space>) {
        let w = self.window(window).expect("listed");
        if w.space.is_none() {
            let terminals: Vec<SessionId> = w.tabs().filter_map(Tab::session).collect();
            // The terminal in front decides. While its folder is not known
            // (its host has not listed yet) the tree waits whole: another
            // terminal's project would take the view and carry the front one
            // and its splits off into parked trees, a group each.
            let own = match w.front_terminal() {
                Some(front) => space_of(front),
                None => terminals.iter().copied().find_map(space_of),
            };
            if let Some(own) = own {
                let leaving: Vec<(TabId, Option<Space>)> = w
                    .tabs()
                    .filter_map(|t| Some((t.id, space_of(t.session()?))))
                    .filter(|(_, space)| space.as_ref() != Some(&own))
                    .collect();
                let w = self.window_mut(window).expect("listed");
                w.space = Some(own.clone());
                // A tree of its own space parked meanwhile joins it.
                if let Some(i) = w.parked.iter().position(|p| p.space.as_ref() == Some(&own)) {
                    let parked = w.parked.remove(i);
                    for tab in parked.root.into_tabs() {
                        self.append_live(window, tab);
                    }
                }
                for (tab, space) in leaving {
                    let taken = self.take(tab).expect("on view here").tab;
                    self.file(window, space, taken);
                }
            }
        }
        let w = self.window(window).expect("listed");
        let known: Vec<(TabId, Space)> = w
            .parked
            .iter()
            .filter(|p| p.space.is_none())
            .flat_map(|p| p.tabs())
            .filter_map(|t| Some((t.id, space_of(t.session()?)?)))
            .collect();
        for (tab, space) in known {
            let taken = self.take(tab).expect("parked here").tab;
            self.file(window, Some(space), taken);
        }
    }

    /// `sidebar.workspaces` off: every window's tabs on view in one tree,
    /// the parked ones at the end of a group of terminals there.
    pub fn merge_spaces(&mut self) {
        self.change(|ws| {
            let active = ws.active_window;
            let ids: Vec<WindowId> = ws.windows.iter().map(|w| w.id).collect();
            for window in ids {
                let w = ws.window_mut(window).expect("listed");
                w.space = None;
                for parked in std::mem::take(&mut w.parked) {
                    for tab in parked.root.into_tabs() {
                        ws.append_live(window, tab);
                    }
                }
            }
            ws.active_window = active;
        })
    }

    /// `tab`, in no tree, into `window`'s tree of `space`: on view or
    /// parked, at the end of its active group, not selected.
    fn file(&mut self, window: WindowId, space: Option<Space>, tab: Tab) {
        if self.window(window).is_some_and(|w| w.space == space) {
            self.append_live(window, tab);
        } else {
            self.park(window, space, tab, false);
        }
    }

    /// `tab` at the end of a group of terminals on view in `window`: the
    /// active group unless it is the list's alone, else the first group of
    /// terminals; with none, beside the list, as a new terminal goes.
    fn append_live(&mut self, window: WindowId, tab: Tab) {
        let w = self.window_mut(window).expect("validated");
        let group = match w.active().only_list() {
            false => Some(w.active_group),
            true => w.groups().find(|g| !g.only_list()).map(|g| g.id),
        };
        match group {
            Some(group) => w.root.group_mut(group).expect("found").append(tab),
            None => {
                let active = self.active_window;
                self.put(tab, Place::Window(window));
                self.active_window = active;
            }
        }
    }

    /// `tab` into the parked tree of `space` in `window`, made of one group
    /// when there is none; selected there with `select`.
    fn park(&mut self, window: WindowId, space: Option<Space>, tab: Tab, select: bool) {
        let fresh = GroupId(self.alloc());
        let w = self.window_mut(window).expect("validated");
        let i = match w.parked.iter().position(|p| p.space == space) {
            Some(i) => i,
            None => {
                w.parked.push(Parked { space, root: Node::Group(Group::new(fresh)), active_group: fresh });
                w.parked.len() - 1
            }
        };
        let parked = &mut w.parked[i];
        let group = parked.root.group_mut(parked.active_group).expect("the active group is in its tree");
        match select {
            true => group.insert(tab, None),
            false => group.append(tab),
        }
    }

    // ── Windows and splits ──────────────────────────────────────────────

    /// Close `window`: its tabs are hidden, their sessions live (W9). Returns
    /// the sessions that lost their tab. The last window is not closed here.
    pub fn close_window(&mut self, window: WindowId) -> Result<Vec<SessionId>, Error> {
        self.change(|ws| {
            let index = ws.windows.iter().position(|w| w.id == window).ok_or(Error::NoSuchWindow(window))?;
            if ws.windows.len() == 1 {
                return Err(Error::LastWindow);
            }
            let closed = ws.windows.remove(index);
            if ws.active_window == window {
                ws.active_window = ws.windows.last().expect("another window").id;
            }
            // Every space's tabs are hidden with it (W9, W13).
            Ok(closed.all_tabs().filter_map(Tab::session).collect())
        })
    }

    /// Move the border after child `boundary` of `split` by `delta`, a
    /// fraction of the split's extent. Neither side shrinks below `min`.
    pub fn resize(&mut self, split: SplitId, boundary: usize, delta: f32, min: f32) -> Result<(), Error> {
        self.change(|ws| {
            let s = ws.windows.iter_mut().find_map(|w| w.root.split_mut(split)).ok_or(Error::NoSuchSplit(split))?;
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
        })
    }

    /// Put the border after child `boundary` of `split` at `at`, a fraction
    /// of the split's extent from its start: where the pointer is while the
    /// border is dragged. Neither side shrinks below `min`, as in `resize`.
    pub fn set_boundary(&mut self, split: SplitId, boundary: usize, at: f32, min: f32) -> Result<(), Error> {
        let s = self.windows.iter().find_map(|w| w.root.split(split)).ok_or(Error::NoSuchSplit(split))?;
        let now: f32 = s.children.iter().take(boundary + 1).map(|c| c.ratio).sum();
        self.resize(split, boundary, at - now, min)
    }

    /// Where `window` is now. Bounds that are not finite or have no size
    /// are not kept: they are no place to put a window back at, and the ones
    /// it had are the better hint.
    pub fn set_bounds(&mut self, window: WindowId, bounds: Bounds) -> Result<(), Error> {
        let w = self.window_mut(window)?;
        if bounds.is_usable() {
            w.bounds = Some(bounds);
        }
        Ok(())
    }

    // ── Restore ─────────────────────────────────────────────────────────

    /// A layout read back from `windows.json` (W12), with the tabs of
    /// sessions the daemon no longer has taken out. A file that breaks the
    /// invariants never gets this far: reading it fails (`RawWorkspace`), and
    /// the caller starts from a fresh layout rather than draw a tree nobody
    /// can reason about.
    pub fn restore(mut self, alive: impl Fn(SessionId) -> bool) -> Self {
        let dead: Vec<SessionId> = self.sessions().into_iter().filter(|s| !alive(*s)).collect();
        for session in dead {
            self.remove_session(session);
        }
        self
    }

    /// The sessions under new names: a layout written by a run that
    /// numbered the hosts otherwise (`windows.json`). A session `rename`
    /// has no name for loses its tab, as a dead one does in `restore`.
    pub fn renumber_sessions(&mut self, rename: impl Fn(SessionId) -> Option<SessionId>) {
        let lost: Vec<SessionId> = self.sessions().into_iter().filter(|s| rename(*s).is_none()).collect();
        for session in lost {
            self.remove_session(session);
        }
        let rename = |s: SessionId| rename(s).unwrap_or(s);
        self.change(|ws| {
            for window in &mut ws.windows {
                window.root.visit_groups_mut(&mut |group| group.rename_sessions(&rename));
                for parked in &mut window.parked {
                    parked.root.visit_groups_mut(&mut |group| group.rename_sessions(&rename));
                }
            }
        })
    }

    /// The spaces under their hosts' new names, as the sessions are
    /// (`renumber_sessions`, W12, W13): a space of a host `rename` has no
    /// name for is no space any more — its tabs, those of other hosts put
    /// there by hand, become unsorted.
    pub fn renumber_spaces(&mut self, rename: impl Fn(u16) -> Option<u16>) {
        let rekey = |space: Option<Space>| space.and_then(|s| Some(Space { host: rename(s.host)?, root: s.root }));
        self.change(|ws| {
            let ids: Vec<WindowId> = ws.windows.iter().map(|w| w.id).collect();
            for window in ids {
                let w = ws.window_mut(window).expect("listed");
                w.space = rekey(w.space.take());
                for parked in std::mem::take(&mut w.parked) {
                    let space = rekey(parked.space.clone());
                    let w = ws.window_mut(window).expect("listed");
                    if w.space != space && w.parked.iter().all(|p| p.space != space) {
                        w.parked.push(Parked { space, ..parked });
                        continue;
                    }
                    // Two trees under one space now: the second joins the first.
                    for tab in parked.root.into_tabs() {
                        ws.file(window, space.clone(), tab);
                    }
                }
            }
        })
    }

    fn max_id(&self) -> u64 {
        let mut max = self.active_window.0;
        for w in &self.windows {
            max = max.max(w.id.0).max(w.active_group.0);
            w.root.visit_ids(&mut |id| max = max.max(id));
            for parked in &w.parked {
                max = max.max(parked.active_group.0);
                parked.root.visit_ids(&mut |id| max = max.max(id));
            }
        }
        max
    }

    // ── Invariants (W2) ─────────────────────────────────────────────────

    /// Every invariant of W2, and the values a window keeps beside its tree;
    /// `Err` names the first one broken.
    pub fn check(&self) -> Result<(), Invalid> {
        if self.windows.is_empty() {
            return Err(Invalid::NoWindows);
        }
        if self.window(self.active_window).is_none() {
            return Err(Invalid::NoActiveWindow(self.active_window));
        }
        let mut sessions = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        let mut numbers = std::collections::HashSet::new();
        for w in &self.windows {
            if !ids.insert(w.id.0) {
                return Err(Invalid::IdTwice(w.id.0));
            }
            if w.number == 0 || !numbers.insert(w.number) {
                return Err(Invalid::WindowNumber(w.number));
            }
            // The width the list comes back at becomes a ratio of the tree.
            if !(w.list_share > 0.0 && w.list_share < 1.0) {
                return Err(Invalid::ListShare { window: w.id, share: w.list_share });
            }
            if let Some(bounds) = w.bounds
                && !bounds.is_usable()
            {
                return Err(Invalid::Bounds { window: w.id, bounds });
            }
            w.root.check(None, true, &mut ids)?;
            if w.group(w.active_group).is_none() {
                return Err(Invalid::NoActiveGroup { window: w.id, group: w.active_group });
            }
            if w.is_empty() && self.windows.len() > 1 {
                return Err(Invalid::EmptyWindow(w.id));
            }
            if w.tabs().filter(|t| t.is_list()).count() > 1 {
                return Err(Invalid::TwoLists(w.id));
            }
            // Every space once in a window: the one on view, then each
            // parked; a parked tree has a terminal and never the list,
            // which stays with the tree on view (W13).
            let mut spaces = vec![w.space.as_ref()];
            for parked in &w.parked {
                if spaces.contains(&parked.space.as_ref()) {
                    return Err(Invalid::SpaceTwice(w.id));
                }
                spaces.push(parked.space.as_ref());
                parked.root.check(None, true, &mut ids)?;
                if parked.root.group(parked.active_group).is_none() {
                    return Err(Invalid::NoActiveGroup { window: w.id, group: parked.active_group });
                }
                if parked.tabs().next().is_none() || parked.tabs().any(Tab::is_list) {
                    return Err(Invalid::Parked(w.id));
                }
            }
            for session in w.all_tabs().filter_map(Tab::session) {
                if !sessions.insert(session) {
                    return Err(Invalid::ShownTwice(session));
                }
            }
        }
        if let Some(&id) = ids.iter().max()
            && id >= self.next_id
        {
            return Err(Invalid::IdNotBelowCounter { id, next_id: self.next_id });
        }
        Ok(())
    }

    // ── The two halves of every move ────────────────────────────────────

    /// `place` while it is there, else the active window. A place chosen
    /// when a terminal was asked for may be gone by the time the daemon
    /// answers; then the terminal goes where the person is now.
    pub fn still_valid(&self, place: Place) -> Place {
        match self.validate(place) {
            Ok(()) => place,
            Err(_) => Place::Window(self.active_window),
        }
    }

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
            Place::Edge { group, .. }
                if self.windows.iter().any(|w| w.group(group).is_some_and(|g| g.tabs().is_empty())) =>
            {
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
                w.root.insert_beside(group, side, new, sid).expect("validated: the group is in this window");
                w.root.normalize();
                w.active_group = gid;
                self.active_window = window;
            }
            Place::Window(window) => {
                let place = self.terminal_place(window);
                // The list alone fills the window: the first terminal beside
                // it takes all but the list's own width, not half.
                let alone = matches!(self.window(window).map(|w| &w.root), Some(Node::Group(_)));
                self.put(tab, place);
                if alone && matches!(place, Place::Edge { .. }) {
                    let w = self.window_mut(window).expect("validated");
                    let share = w.list_share.clamp(0.05, 0.9);
                    if let Node::Split(split) = &mut w.root {
                        for child in &mut split.children {
                            let list = matches!(&child.node, Node::Group(g) if g.only_list());
                            child.ratio = if list { share } else { 1.0 - share };
                        }
                    }
                }
            }
            Place::NewWindow { bounds } => {
                let (gid, wid) = (GroupId(self.alloc()), WindowId(self.alloc()));
                let mut group = Group::new(gid);
                group.insert(tab, None);
                // An empty window is about to close (`tidy`): its number is
                // free, so the tab that carries the only window away keeps 1.
                let taken = |n: u32| self.windows.iter().any(|w| w.number == n && !w.is_empty());
                let number = (1..).find(|n| !taken(*n)).expect("a free number");
                // The new window starts without its session list (W8).
                let bounds = bounds.filter(Bounds::is_usable);
                self.windows.push(Window::new(wid, number, bounds, group));
                self.active_window = wid;
            }
        }
        debug_assert!(self.find_tab(id).is_some());
    }

    /// A window left without tabs closes, unless it is the last one (W2).
    /// This runs after the tab has arrived, not when it leaves: carrying the
    /// only tab of the only window into a new window must not find the old
    /// one "last" and keep it.
    ///
    /// A window whose last terminal left closes as well, even with its list
    /// still in it: the list is every window's, and a window kept only for it
    /// is one more to close by hand (W25 in the archive). A window made for
    /// the list alone lost no terminal and stays.
    ///
    /// `orphaned` is the window whose last terminal the operation took out, if
    /// it did (`Taken`); it closes unless a terminal came back to it.
    fn tidy(&mut self, orphaned: Option<WindowId>) {
        while self.windows.len() > 1 {
            let gone = self
                .windows
                .iter()
                .find(|w| w.is_empty() || orphaned == Some(w.id) && w.terminals() == 0)
                .map(|w| w.id);
            let Some(gone) = gone else { break };
            let _ = self.close_window(gone);
        }
    }

    /// Take a tab out of the layout. A group left empty leaves the tree; a
    /// parked tree left with nothing leaves the window (W13). The window's
    /// tree on view keeps its only group, empty: whether the window goes is
    /// decided by `tidy` once the tab has arrived where it is going.
    fn take(&mut self, tab: TabId) -> Option<Taken> {
        let window = self.window_of_tab(tab)?;
        let w = self.window_mut(window).ok()?;
        w.list_edge = w.list_edge();
        let (taken, space) = if w.root.group_of_tab(tab).is_some() {
            let (taken, _) = w.root.take_tab(&mut w.active_group, tab)?;
            (taken, w.space.clone())
        } else {
            let i = w.parked.iter().position(|p| p.root.group_of_tab(tab).is_some())?;
            let parked = &mut w.parked[i];
            let (taken, emptied) = parked.root.take_tab(&mut parked.active_group, tab)?;
            let space = parked.space.clone();
            if emptied {
                w.parked.remove(i);
            }
            (taken, space)
        };
        let orphaned = (taken.session().is_some() && w.terminals() == 0).then_some(window);
        Some(Taken { tab: taken, orphaned, space })
    }
}
