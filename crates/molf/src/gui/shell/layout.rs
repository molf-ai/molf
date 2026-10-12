//! The layout (W12, D79): the model of every window, `windows.json` that
//! keeps it, its restore at the start and after a reconnect, and
//! `reconcile`, which brings the GPUI windows in line with the model.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, WindowBounds, WindowOptions, point, px, size,
};
use molf_core::order::Order;
use molf_layout::{GroupId, Place, Tab, WindowId, Workspace};
use molf_platform::persist::{self, Loaded, Versioned, Writer};
use serde::{Deserialize, Serialize};

use crate::{
    gui::{
        shell::{Dragged, Shell, ShellEvent, notices::show_notices, shell},
        table::{Computer, HERE, Key},
        terminal::TerminalView,
        window::WindowView,
    },
    t,
};

/// `windows.json` (W12): the layout, nothing of any screen.
#[derive(Serialize, Deserialize)]
struct WindowsState {
    pub(in crate::gui) version: u32,
    /// The other computers by the numbers the layout's sessions carry, as
    /// this run numbered them: the next run numbers them anew and finds
    /// them by name.
    #[serde(default)]
    pub(in crate::gui) computers: BTreeMap<u16, String>,
    /// The person's order of the list, across computers (D210).
    #[serde(default)]
    pub(in crate::gui) order: Order<Key>,
    pub(in crate::gui) layout: Workspace,
}

impl Versioned for WindowsState {
    // Stays 1 until the first release (D209): a change of shape before it
    // sets the old file aside instead of reading it.
    const VERSION: u32 = 1;
}

/// The writer of `windows.json`. A failure is said in the window by `save`,
/// the next time the layout changes; the log hears of it as it happens, which
/// is the only place the last write at quit can be heard of at all — no
/// window is left to say it in.
fn layout_writer(clearance: persist::Clearance) -> Writer {
    Writer::reporting(clearance, |error| {
        if let Some(error) = error {
            tracing::error!("windows.json not written: {error}");
        }
    })
}

/// The model of every window and the GPUI windows that draw it.
pub(in crate::gui) struct Layout {
    pub(in crate::gui) model: Workspace,
    /// Made when `windows.json` is first read, not before: an empty layout
    /// written ahead of the saved one would replace it. Stays `None` when the
    /// file could be neither read nor set aside (ST8) — and for a whole run
    /// without the daemon's list (`LinkState::NoSessionList`): the file is
    /// read only against that list, and a run that could not restore it has
    /// nothing to write but a layout without terminals over the saved one,
    /// which then waits for a run where the list comes.
    pub(in crate::gui) writer: Option<Writer>,
    /// The last write failed and that was said; said again only after one
    /// succeeds and another fails.
    pub(in crate::gui) write_failed: bool,
    pub(in crate::gui) windows: HashMap<WindowId, (AnyWindowHandle, Entity<WindowView>)>,
    pub(in crate::gui) drag: Option<Dragged>,
}

impl Shell {
    pub fn model(&self) -> &Workspace {
        &self.layout.model
    }

    pub fn handle(&self, window: WindowId) -> Option<AnyWindowHandle> {
        self.layout.windows.get(&window).map(|(handle, _)| *handle)
    }

    pub fn drag(&self) -> Option<Dragged> {
        self.layout.drag
    }

    /// A drag began; kept where a release outside every window can find it.
    pub fn begin_drag(&mut self, dragged: Dragged) {
        self.layout.drag = Some(dragged);
    }

    pub fn take_drag(&mut self) -> Option<Dragged> {
        self.layout.drag.take()
    }

    pub fn active_window(&self) -> WindowId {
        self.layout.model.active_window()
    }

    /// Run one model operation, then — if it changed anything — bring the
    /// windows in line with it and write the layout down. An operation that
    /// changed nothing (a session with no tab gone, a tab selected again) is
    /// not news for the windows.
    pub fn apply<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace) -> R) -> R {
        let (revision, active) = (self.layout.model.revision(), self.layout.model.active_window());
        let result = f(&mut self.layout.model);
        // Wherever a tab went, and however the list moved meanwhile, every
        // strip shows its sessions in the list's order (D123).
        let table = &self.table;
        self.layout.model.follow_order(|s| table.position(s));
        // A broken invariant is a defect of the model, not of the person;
        // the tests are where it is caught, and a release build does not
        // walk the whole layout on every move of a border.
        #[cfg(debug_assertions)]
        if let Err(broken) = self.layout.model.check() {
            panic!("the layout broke an invariant: {broken}");
        }
        // Another window in front is no change of any layout, but it is of
        // what the person looks at: recency and "seen" follow it (S6, S10).
        let changed = self.layout.model.revision() != revision;
        if changed || self.layout.model.active_window() != active {
            self.after_layout_change(changed, cx);
        }
        result
    }

    /// Where a window is now: written down for the next start (W12), and no
    /// more — it changes no layout, so no window is told.
    pub fn set_bounds(&mut self, window: WindowId, bounds: molf_layout::Bounds, cx: &mut Context<Self>) {
        let moved = self.layout.model.window(window).is_some_and(|w| w.bounds != Some(bounds));
        if moved && self.layout.model.set_bounds(window, bounds).is_ok() {
            self.save(cx);
        }
    }

    /// Something dropped at `place` (W5, S2): into a group, beside it, or
    /// into a window. Where it stands in the strip is the list's to say.
    pub fn drop_at(&mut self, dragged: Dragged, place: Place, cx: &mut Context<Self>) {
        match dragged {
            Dragged::Tab(tab) => {
                let _ = self.apply(cx, |ws| ws.move_tab(tab, place));
            }
            Dragged::Session(session) => self.show_at(session, place, cx),
        }
    }

    /// Something let go in a gap of a strip: before its `index`-th tab, past
    /// the end after the last one, or with `on_line` on the line between the
    /// sections (D123). A strip is the list laid on its side, so the gap is
    /// a place in the list — that of the tab it was dropped before, in that
    /// tab's section; after the last tab, in its section; on the line, last
    /// among the pinned — and the drop is the row's move there. The session
    /// joins the group at the same time.
    pub fn drop_in_strip(
        &mut self,
        dragged: Dragged,
        group: GroupId,
        index: usize,
        on_line: bool,
        cx: &mut Context<Self>,
    ) {
        let slot = self.slot(dragged, group, index, on_line);
        self.drop_at(dragged, Place::Group { group, index: Some(index) }, cx);
        if let Some((session, at, pinned)) = slot {
            self.reorder(session, at, pinned, cx);
        }
    }

    /// The place in the list a gap of a strip stands for, before anything
    /// moves: the session, its index once it is taken out, and its section.
    /// `None` when there is nothing to move against — the list's tab, a
    /// tab dropped on itself, a strip with no other session.
    pub(in crate::gui) fn slot(
        &self,
        dragged: Dragged,
        group: GroupId,
        index: usize,
        on_line: bool,
    ) -> Option<(Key, usize, bool)> {
        let model = &self.layout.model;
        let moving = match dragged {
            Dragged::Tab(tab) => model.tab(tab)?.session()?,
            Dragged::Session(session) => session,
        };
        if !self.table.contains(moving) {
            return None;
        }
        let tabs = model.windows().iter().find_map(|w| w.group(group))?.tabs();
        let index = index.min(tabs.len());
        if !on_line && tabs.get(index).and_then(Tab::session) == Some(moving) {
            return None;
        }
        let others = |range: &[Tab]| -> Vec<Key> {
            range.iter().filter_map(Tab::session).filter(|s| *s != moving && self.table.contains(*s)).collect()
        };
        let (neighbour, after) = match others(&tabs[index..]).first() {
            Some(right) => (*right, false),
            None => (*others(&tabs[..index]).last()?, true),
        };
        let pinned = on_line || self.table.get(neighbour)?.pinned;
        let at = self.rank_without(moving, neighbour)?;
        Some((moving, if after { at + 1 } else { at }, pinned))
    }

    /// Where `of` stands in the list once `taken` is taken out: the index
    /// a move counts with.
    fn rank_without(&self, taken: Key, of: Key) -> Option<usize> {
        self.table.all().iter().filter(|(k, _)| *k != taken).position(|(k, _)| *k == of)
    }

    /// `MoveTabLeft` / `MoveTabRight` (D123): the selected tab steps past
    /// its neighbour in the strip, which is a step past it in the list. The
    /// line between the sections is a step of its own: a neighbour on the
    /// other side of it is not passed, the tab only crosses the line and
    /// stands at that end of the other section. At the end of the strip it
    /// stays; the list's tab does not move.
    pub fn shift_tab(&mut self, window: WindowId, delta: isize, cx: &mut Context<Self>) {
        let Some(group) = self.layout.model.window(window).map(molf_layout::Window::active) else { return };
        let tabs = group.tabs();
        let at = group.selected_index();
        let Some(moving) = tabs.get(at).and_then(Tab::session) else { return };
        let mine = |tab: &Tab| tab.session().filter(|s| self.table.contains(*s));
        let neighbour =
            if delta > 0 { tabs[at + 1..].iter().find_map(mine) } else { tabs[..at].iter().rev().find_map(mine) };
        let Some(neighbour) = neighbour else { return };
        let (Some(from), Some(to)) = (self.table.get(moving), self.table.get(neighbour)) else { return };
        let (pinned, same_side) = (to.pinned, from.pinned == to.pinned);
        let Some(rank) = self.rank_without(moving, neighbour) else { return };
        let after = (delta > 0) == same_side;
        self.reorder(moving, if after { rank + 1 } else { rank }, pinned, cx);
    }

    /// The keyboard into the terminal of `window`, even out of the list; with
    /// the list itself the active tab, the terminal last looked at there.
    pub fn focus_terminal(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let model = &self.layout.model;
        let on_list = model.selected_tab(window).and_then(|t| model.tab(t)).is_some_and(|t| t.is_list());
        if on_list && let Some(tab) = model.first_shown_in(window, self.table.recent().iter().copied()) {
            self.apply(cx, |ws| ws.select(tab)).ok();
        }
        cx.emit(ShellEvent::FocusTerminal(window));
    }

    /// Whether the person is looking at this session: its tab is the selected
    /// one of the active group of the active window (S10). Shown in a second,
    /// inactive group is not looking.
    pub fn in_front(&self, session: Key) -> bool {
        self.layout.model.front_session() == Some(session)
    }

    /// Looked at for real: on view in the window that has the desktop's focus
    /// (S10, S11). Another molf window in front does not count.
    pub(in crate::gui) fn in_front_focused(&self, session: Key, cx: &App) -> bool {
        self.in_front(session)
            && self.handle(self.layout.model.active_window()).is_some_and(|handle| cx.active_window() == Some(handle))
    }

    fn after_layout_change(&mut self, layout_changed: bool, cx: &mut Context<Self>) {
        // The session on view is the most recent one (S6), and its tab loses
        // its bell dot (T10).
        if let Some(session) = self.layout.model.front_session() {
            self.table.touch(session);
            self.table.silence(session);
        }
        self.mark_seen_if_looked_at(cx);
        self.save(cx);
        if layout_changed {
            cx.emit(ShellEvent::LayoutChanged);
        }
        cx.notify();
        // Outside the shell's update: a window opening draws at once, and its
        // view reads the shell.
        cx.defer(reconcile);
    }

    /// The layout to its writer, which serialises it on its own thread (A5).
    /// A failed write is said once, not on every change after it.
    pub(in crate::gui) fn save(&mut self, cx: &mut Context<Self>) {
        let Some(writer) = &self.layout.writer else { return };
        let failure = writer.last_error();
        let computers = self.lines.iter().filter_map(|(c, line)| Some((*c, line.origin.host()?.to_string()))).collect();
        writer.save_owned(WindowsState {
            version: WindowsState::VERSION,
            computers,
            order: self.table.order().clone(),
            layout: self.layout.model.clone(),
        });
        match failure {
            Some(reason) if !self.layout.write_failed => {
                self.layout.write_failed = true;
                self.notice(t!("state-not-saved", reason = reason), cx);
            }
            Some(_) => {}
            None => self.layout.write_failed = false,
        }
    }

    #[cfg(test)]
    pub(in crate::gui) fn flush_for_tests(&self) {
        self.flush();
    }

    pub(in crate::gui) fn flush(&self) {
        if let Some(writer) = &self.layout.writer {
            writer.flush();
        }
    }

    /// The edge the session list goes to when it is shown (`sidebar.side`).
    pub fn list_edge(&self) -> molf_layout::ListEdge {
        match self.settings().sidebar.side {
            molf_settings::gui::Side::Left => molf_layout::ListEdge::Left,
            molf_settings::gui::Side::Right => molf_layout::ListEdge::Right,
        }
    }

    /// The window a session's tab is in, or `None` when it is hidden.
    pub fn window_of_session(&self, session: Key) -> Option<WindowId> {
        self.layout.model.window_of(session)
    }

    /// The computer a new terminal of `window` goes to (D201): the one its
    /// active tab is on, this machine from an empty window.
    pub fn computer_for(&self, window: WindowId) -> Computer {
        self.layout.model.selected_session(window).map_or(HERE, |session| session.computer)
    }

    /// The folder a new terminal opens in, from where the person is (S5):
    /// the active tab's live folder, or home from an empty window.
    pub fn cwd_for(&self, window: WindowId) -> PathBuf {
        let computer = self.computer_for(window);
        self.layout
            .model
            .selected_session(window)
            .and_then(|session| self.session(session))
            // Not checked here: the folder is on the daemon's machine, and
            // the daemon refuses one that is gone (DM9, S5).
            .map(|info| info.cwd.as_path().to_path_buf())
            .unwrap_or_else(|| self.home_or_root(computer))
    }

    /// Show a session at `place`: a new tab if it has none, or its tab moved
    /// there if it has one.
    pub fn show_at(&mut self, session: Key, place: Place, cx: &mut Context<Self>) {
        self.ensure_view(session, cx);
        let id = session;
        self.apply(cx, |ws| match ws.tab_of(id) {
            Some(tab) => ws.move_tab(tab, place).map(|_| tab),
            None => ws.open(id, place),
        })
        .ok();
    }

    /// Bring a session into view (S2): select it where it is open; a hidden
    /// one opens in the active group of `window`. Either way the window that
    /// holds it then comes to the front — a click on a notification comes
    /// from outside molf, and a session shown behind other windows is not
    /// shown.
    pub fn reveal(&mut self, session: Key, window: WindowId, cx: &mut Context<Self>) {
        let id = session;
        match self.layout.model.tab_of(id) {
            Some(tab) => {
                self.apply(cx, |ws| ws.select(tab)).ok();
            }
            None => self.show_at(session, Place::Window(window), cx),
        }
        if let Some((window, _)) = self.layout.model.tab_of(id).and_then(|tab| self.layout.model.find_tab(tab))
            && let Some(handle) = self.handle(window)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    /// W12: the saved layout, minus the sessions this machine's daemon no
    /// longer has, and those of another computer whose list came first;
    /// the tabs of a computer not heard from yet wait for its list (it may
    /// be slow, or away). No file — one window with one terminal where `molf`
    /// was started.
    pub(in crate::gui) fn restore(&mut self, cx: &mut Context<Self>) {
        self.launch.restored = true;
        let path = self.dirs.windows_state_file();
        let saved = match persist::load::<WindowsState>(&path) {
            Loaded::Ok(state, clearance) => {
                self.layout.writer = Some(layout_writer(clearance));
                Some(state)
            }
            Loaded::Absent(clearance) => {
                self.layout.writer = Some(layout_writer(clearance));
                None
            }
            // Kept aside as evidence and said, and the start is a fresh one:
            // never a silent overwrite.
            Loaded::SetAside { kept_as, reason, clearance } => {
                self.layout.writer = Some(layout_writer(clearance));
                self.notice(t!("state-unusable", path = kept_as.display().to_string(), reason = reason), cx);
                None
            }
            // Neither read nor moved: it stays, and this run saves nothing
            // over it.
            Loaded::Kept { reason } => {
                self.notice(t!("state-untouchable", path = path.display().to_string(), reason = reason), cx);
                None
            }
        };
        // A file that breaks the layout's invariants is refused by reading
        // it, and set aside above like any other unusable file.
        let fresh = match saved {
            Some(state) => {
                // The file names computers by the numbers of the run that
                // wrote it; this run's numbers are found by name.
                let numbers: HashMap<u16, Computer> = state
                    .computers
                    .iter()
                    .filter_map(|(saved, name)| Some((*saved, self.computer_named(name)?)))
                    .chain([(HERE, HERE)])
                    .collect();
                let renumber = |s: &Key| numbers.get(&s.computer).map(|c| Key::new(*c, s.id));
                self.table.set_order(Order::new(state.order.keys().iter().filter_map(renumber).collect()));
                let mut layout = state.layout;
                layout.renumber_sessions(|s| numbers.get(&s.computer).map(|c| Key::new(*c, s.id)));
                // A computer whose list is in — this machine's, or another
                // whose list came before this one's — keeps only the tabs of
                // sessions it has; one not heard from yet keeps them until
                // its list comes (`on_snapshot`).
                let heard: HashSet<Computer> =
                    self.lines.keys().copied().filter(|c| *c == HERE || self.connected_to(*c)).collect();
                let table = &self.table;
                self.layout.model = layout.restore(|s| !heard.contains(&s.computer) || table.contains(s));
                // Written down in an order the list may have left since.
                self.layout.model.follow_order(|s| table.position(s));
                false
            }
            None => true,
        };
        for tab in self.layout.model.sessions() {
            self.ensure_view(tab, cx);
        }
        self.after_layout_change(true, cx);
        let window = self.layout.model.windows()[0].id;
        if fresh {
            // The first window shows its session list; the moved-out ones
            // start without (W8).
            let edge = self.list_edge();
            self.apply(cx, |ws| ws.show_list(window, edge)).ok();
        }
        // A new daemon starts with no sessions (DM13): the windows written
        // down keep their places, and the one left gets a shell rather than
        // stand empty.
        if fresh || self.layout.model.sessions().is_empty() {
            self.spawn_at(HERE, self.launch.start_dir.clone(), Place::Window(window), cx);
        }
        if let Some(dir) = self.launch.cwd.take() {
            self.spawn_at(HERE, dir, Place::NewWindow { bounds: None }, cx);
        }
    }

    /// Without a daemon there is still a window, saying why.
    pub(in crate::gui) fn show_first_window(&mut self, cx: &mut Context<Self>) {
        if self.layout.windows.is_empty() {
            cx.defer(reconcile);
        }
    }

    /// After a reconnect every subscription is made again. Sessions the daemon
    /// no longer has lose their tabs; a new run means new processes, which the
    /// views learn from the incarnations in the snapshot (PR7).
    pub(in crate::gui) fn reconcile_after_reconnect(&mut self, computer: Computer, cx: &mut Context<Self>) {
        let table = &self.table;
        let gone: Vec<Key> = self
            .layout
            .model
            .sessions()
            .into_iter()
            .filter(|s| s.computer == computer && !table.contains(*s))
            .collect();
        self.views.retain(|id, _| id.computer != computer || table.contains(*id));
        let emptied = !gone.is_empty();
        self.apply(cx, |ws| {
            for session in gone {
                ws.remove_session(session);
            }
        });
        // A new daemon here starts with no sessions (DM13): a window it left
        // with no terminal gets a shell, as at a start. One the person had
        // emptied themselves stays empty.
        if computer == HERE && emptied && self.layout.model.sessions().is_empty() {
            let window = self.layout.model.active_window();
            self.spawn_at(HERE, self.launch.start_dir.clone(), Place::Window(window), cx);
        }
        for tab in self.layout.model.sessions().into_iter().filter(|s| s.computer == computer) {
            self.ensure_view(tab, cx);
        }
        let look = self.look(cx);
        for (id, (view, _)) in self.views.iter().filter(|(k, _)| k.computer == computer) {
            let info = self.table.get(*id).cloned();
            view.update(cx, |view, cx| {
                if let Some(info) = info {
                    view.set_info(info, cx);
                }
                view.set_look(look.clone(), cx);
                view.connection_changed(true, cx);
            });
        }
    }
}

/// Open a GPUI window for every model window that has none; close the GPUI
/// windows whose model window is gone. The model window exists before its
/// GPUI window is asked for, and the tab left its old place in the same model
/// call — the order of W6, kept by construction.
pub fn reconcile(cx: &mut App) {
    let shell = shell(cx);
    let (wanted, open): (Vec<(WindowId, Option<molf_layout::Bounds>)>, HashSet<WindowId>) = {
        let s = shell.read(cx);
        (
            s.layout.model.windows().iter().map(|w| (w.id, w.bounds)).collect(),
            s.layout.windows.keys().copied().collect(),
        )
    };
    for (id, bounds) in &wanted {
        if open.contains(id) {
            continue;
        }
        let bounds = match bounds {
            Some(b) => Bounds { origin: point(px(b.x), px(b.y)), size: size(px(b.width), px(b.height)) },
            None => Bounds::centered(None, size(px(1100.), px(700.)), cx),
        };
        let id = *id;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("molf".to_string()),
            ..Default::default()
        };
        // The Kit wraps the view in its `Root`, which hosts the widget
        // library's layers — dialogs, notifications, menus, tooltips.
        match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| WindowView::new(id, window, cx))) {
            Ok((handle, view)) => {
                shell.update(cx, |s, _| s.layout.windows.insert(id, (handle, view)));
            }
            Err(error) => tracing::error!("window {id:?} did not open: {error}"),
        }
    }
    let gone: Vec<AnyWindowHandle> = shell.update(cx, |s, _| {
        let gone: Vec<WindowId> =
            s.layout.windows.keys().filter(|id| !wanted.iter().any(|(w, _)| w == *id)).copied().collect();
        gone.into_iter().filter_map(|id| s.layout.windows.remove(&id)).map(|(handle, _)| handle).collect()
    });
    for handle in gone {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    // A hidden tab stops costing screens; shown again, its view attaches on
    // its first frame (DM8).
    let hidden: Vec<Entity<TerminalView>> = {
        let s = shell.read(cx);
        let shown: HashSet<Key> = s.layout.model.sessions().into_iter().collect();
        s.views.iter().filter(|(id, _)| !shown.contains(*id)).map(|(_, (view, _))| view.clone()).collect()
    };
    for view in hidden {
        view.update(cx, |view, cx| view.detach(cx));
    }
    // A notice said before the first window opened is said now.
    show_notices(cx);
}
