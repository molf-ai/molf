//! The layout as the window carries it out: what the layout
//! decides — the restore at the start, the reconcile after a list, where a
//! drop lands in the list — is `molf_core::layout`; here are
//! `windows.json` that keeps it, the views of the terminals, and
//! `reconcile`, which brings the GPUI windows in line with the model.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Task, WindowBounds, WindowOptions, point, px, size,
};
use molf_core::{
    layout::{Effect, Saved},
    order::Order,
    window,
};
use molf_layout::{GroupId, Place, SessionId, WindowId, Workspace};
use molf_platform::persist::{self, Loaded, Versioned, Writer};
use serde::{Deserialize, Serialize};

use crate::{
    gui::{
        shell::{Dragged, Shell, ShellEvent, shell},
        table::{HostId, Key},
        terminal::TerminalView,
        window::WindowView,
    },
    t,
};

/// `windows.json`: the saved layout, versioned. The fields of `Saved`
/// are spelled out rather than `#[serde(flatten)]`ed: flatten buffers the
/// document and loses the key types of maps: `hosts` with a key `"1"` would
/// not read as `u16`, and the file would be set aside on every start once
/// another host is in it.
#[derive(Serialize, Deserialize)]
struct WindowsState {
    version: u32,
    hosts: BTreeMap<u16, String>,
    order: Order<SessionId>,
    layout: Workspace,
}

impl WindowsState {
    fn new(saved: Saved) -> Self {
        let Saved { hosts, order, layout } = saved;
        Self { version: Self::VERSION, hosts, order, layout }
    }

    fn saved(self) -> Saved {
        Saved { hosts: self.hosts, order: self.order, layout: self.layout }
    }
}

impl Versioned for WindowsState {
    // Stays 1 until the first release: a change of shape before it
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
    /// The model and what it decides about the sessions.
    pub(in crate::gui) core: molf_core::layout::Layout,
    /// Made when `windows.json` is first read, not before: an empty layout
    /// written ahead of the saved one would replace it. Stays `None` when the
    /// file could be neither read nor set aside — and for a whole run
    /// without the daemon's list (`LinkState::NoSessionList`): the file is
    /// read only against that list, and a run that could not restore it has
    /// nothing to write but a layout without terminals over the saved one,
    /// which then waits for a run where the list comes.
    pub(in crate::gui) writer: Option<Writer>,
    /// The last write failed and that was said; said again only after one
    /// succeeds and another fails.
    pub(in crate::gui) write_failed: bool,
    pub(in crate::gui) windows: HashMap<WindowId, (AnyWindowHandle, Entity<WindowView>)>,
    /// Windows asked of GPUI and not open yet; dropping one takes the
    /// request back.
    pub(in crate::gui) opening: HashMap<WindowId, Task<()>>,
    /// Windows the platform says nobody can see.
    pub(in crate::gui) unseen: HashSet<WindowId>,
    pub(in crate::gui) drag: Option<Dragged>,
}

impl Layout {
    pub(in crate::gui) fn model(&self) -> &Workspace {
        self.core.model()
    }
}

impl Shell {
    pub fn model(&self) -> &Workspace {
        self.layout.model()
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
        self.layout.model().active_window()
    }

    /// Run one model operation, then — if it changed anything — bring the
    /// windows in line with it and write the layout down. An operation that
    /// changed nothing (a session with no tab gone, a tab selected again) is
    /// not news for the windows.
    pub fn apply<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace) -> R) -> R {
        let (result, outcome) = self.layout.core.op(self.table.sessions(), f);
        // Another window in front is no change of any layout, but it is of
        // what the person looks at: recency and "seen" follow it.
        if outcome.layout || outcome.active {
            self.after_layout_change(outcome.layout, cx);
        }
        result
    }

    /// What the layout's core said, in its order.
    fn carry_out_layout(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for effect in effects {
            match effect {
                Effect::Spawn { host, cwd, place } => self.spawn_at(host, cwd, place, cx),
                Effect::Changed { layout } => self.after_layout_change(layout, cx),
            }
        }
    }

    /// Where a window is now: written down for the next start, and no
    /// more — it changes no layout, so no window is told.
    pub fn set_bounds(&mut self, window: WindowId, bounds: molf_layout::Bounds, cx: &mut Context<Self>) {
        if self.layout.core.set_bounds(window, bounds) {
            self.save(cx);
        }
    }

    /// Something dropped at `place`: into a group, beside it, or
    /// into a window. Where it stands in the strip is the list's to say.
    pub fn drop_at(&mut self, dragged: Dragged, place: Place, cx: &mut Context<Self>) {
        match dragged {
            Dragged::Tab(tab) => {
                let _ = self.apply(cx, |ws| ws.move_tab(tab, place));
            }
            Dragged::Session(session) => self.show_at(session, place, cx),
        }
    }

    /// Something let go in a gap of a strip: before its `index`-th tab, or
    /// past the end after the last one. A strip is the list laid on
    /// its side, so the gap is a place in the list — that of the tab it was
    /// dropped before, or after the last tab — and the drop is the row's
    /// move there. The session joins the group at the same time.
    pub fn drop_in_strip(&mut self, dragged: Dragged, group: GroupId, index: usize, cx: &mut Context<Self>) {
        let moving = match dragged {
            Dragged::Tab(tab) => self.model().tab(tab).and_then(|t| t.session()),
            Dragged::Session(session) => Some(session),
        };
        let drop = window::drop_in_strip(&self.layout.core, self.table.sessions(), moving, group, index);
        self.drop_at(dragged, drop.place, cx);
        if let Some(row) = drop.row {
            let changes = self.table.arrange(row);
            self.carry_out_table(changes, cx);
        }
    }

    /// `MoveTabLeft` / `MoveTabRight`: the selected tab steps past
    /// its neighbour in the strip — a step in the list
    /// (`molf_core::layout::Layout::shift`).
    pub fn shift_tab(&mut self, window: WindowId, delta: isize, cx: &mut Context<Self>) {
        if let Some((moving, at)) = self.layout.core.shift(window, delta, self.table.sessions()) {
            self.reorder(moving, at, cx);
        }
    }

    /// The keyboard into the terminal of `window`, even out of the list; with
    /// the list itself the active tab, the terminal last looked at there.
    pub fn focus_terminal(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let model = self.layout.model();
        let on_list = model.selected_tab(window).and_then(|t| model.tab(t)).is_some_and(|t| t.is_list());
        if on_list && let Some(tab) = model.first_shown_in(window, self.table.recent().iter().copied()) {
            self.apply(cx, |ws| ws.select(tab)).ok();
        }
        cx.emit(ShellEvent::FocusTerminal(window));
    }

    /// Whether the person is looking at this session: its tab is the selected
    /// one of the active group of the active window. Shown in a second,
    /// inactive group is not looking.
    pub fn in_front(&self, session: Key) -> bool {
        self.layout.model().front_session() == Some(session)
    }

    /// Looked at for real: on view in the window that has the desktop's focus.
    /// Another molf window in front does not count.
    pub(in crate::gui) fn in_front_focused(&self, session: Key, cx: &App) -> bool {
        self.in_front(session)
            && self.handle(self.layout.model().active_window()).is_some_and(|handle| cx.active_window() == Some(handle))
    }

    /// A window went out of sight or came back: its tabs let go of
    /// their screens, or take them again.
    pub(in crate::gui) fn set_window_visible(&mut self, window: WindowId, visible: bool, cx: &mut Context<Self>) {
        let changed = if visible { self.layout.unseen.remove(&window) } else { self.layout.unseen.insert(window) };
        if changed {
            cx.defer(reconcile);
        }
    }

    fn after_layout_change(&mut self, layout_changed: bool, cx: &mut Context<Self>) {
        // The session on view is the most recent one, and its tab loses
        // its bell dot.
        if let Some(session) = self.layout.model().front_session() {
            self.table.touch(session);
            self.table.silence(session);
        }
        self.mark_seen_if_looked_at(cx);
        self.pictures_after_layout(cx);
        self.save(cx);
        if layout_changed {
            cx.emit(ShellEvent::LayoutChanged);
        }
        cx.notify();
        // Outside the shell's update: a window opening draws at once, and its
        // view reads the shell.
        cx.defer(reconcile);
    }

    /// The layout to its writer, which serialises it on its own thread.
    /// A failed write is said once, not on every change after it.
    pub(in crate::gui) fn save(&mut self, cx: &mut Context<Self>) {
        let Some(writer) = &self.layout.writer else { return };
        let failure = writer.last_error();
        // A host still on trial is not the window's yet.
        let hosts = self
            .links
            .iter()
            .filter(|(_, link)| !link.core.trial())
            .filter_map(|(c, link)| Some((*c, link.reach.destination()?.to_string())))
            .collect();
        let saved = self.layout.core.saved(hosts, self.table.order().clone());
        writer.save_owned(WindowsState::new(saved));
        // True until a write passes again: what the person needs to know
        // while it lasts, not a toast at every change of a tab (AC11).
        match failure {
            Some(reason) if !self.layout.write_failed => {
                self.layout.write_failed = true;
                self.put(crate::gui::activity::layout_entry(t!("state-not-saved", reason = reason), false), cx);
            }
            Some(_) => {}
            None if self.layout.write_failed => {
                self.layout.write_failed = false;
                self.dismiss(&crate::gui::activity::Source::Config(molf_core::activity::ConfigFile::Layout), cx);
            }
            None => {}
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
        self.layout.model().window_of(session)
    }

    /// The host a new terminal of `window` goes to: the one its
    /// active tab is on, this machine from an empty window.
    pub fn host_for(&self, window: WindowId) -> HostId {
        window::front_host(&self.layout.core, window)
    }

    /// The folder a new terminal opens in, from where the person is.
    #[cfg(test)]
    pub fn cwd_for(&self, window: WindowId) -> PathBuf {
        self.new_terminal_at(window, None).1
    }

    /// Where a new terminal of `window` opens: on `on`, or on
    /// the host of the tab in front, and in which folder
    /// (`molf_core::window::new_terminal`).
    pub fn new_terminal_at(&self, window: WindowId, on: Option<HostId>) -> (HostId, PathBuf) {
        let home = |host| {
            let link = self.links.get(&host)?;
            Some(link.machine.home.as_ref()?.as_path().to_path_buf())
        };
        window::new_terminal(&self.layout.core, self.table.sessions(), window, on, home)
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

    /// Bring a session into view: select it where it is open; a hidden
    /// one opens in the active group of `window`. Either way the window that
    /// holds it then comes to the front — a click on a notification comes
    /// from outside molf, and a session shown behind other windows is not
    /// shown.
    pub fn reveal(&mut self, session: Key, window: WindowId, cx: &mut Context<Self>) {
        let id = session;
        match self.layout.model().tab_of(id) {
            Some(tab) => {
                self.apply(cx, |ws| ws.select(tab)).ok();
            }
            None => self.show_at(session, Place::Window(window), cx),
        }
        if let Some((window, _)) = self.layout.model().tab_of(id).and_then(|tab| self.layout.model().find_tab(tab))
            && let Some(handle) = self.handle(window)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    /// The saved layout, minus the sessions this machine's daemon no
    /// longer has, and those of another host whose list came first;
    /// the tabs of a host not heard from yet wait for its list (it may
    /// be slow, or away). No file — one window with one terminal where `molf`
    /// was started.
    pub(in crate::gui) fn restore(&mut self, cx: &mut Context<Self>) {
        let path = self.dirs.windows_state_file();
        let saved = match persist::load::<WindowsState>(&path) {
            Loaded::Ok(state, clearance) => {
                self.layout.writer = Some(layout_writer(clearance));
                Some(state.saved())
            }
            Loaded::Absent(clearance) => {
                self.layout.writer = Some(layout_writer(clearance));
                None
            }
            // Kept aside as evidence and said, and the start is a fresh one:
            // never a silent overwrite.
            Loaded::SetAside { kept_as, reason, clearance } => {
                self.layout.writer = Some(layout_writer(clearance));
                let said = t!("state-unusable", path = kept_as.display().to_string(), reason = reason);
                self.put(crate::gui::activity::layout_entry(said, true), cx);
                None
            }
            // Neither read nor moved: it stays, and this run saves nothing
            // over it.
            Loaded::Kept { reason } => {
                let said = t!("state-untouchable", path = path.display().to_string(), reason = reason);
                self.put(crate::gui::activity::layout_entry(said, false), cx);
                None
            }
        };
        // The file names hosts by the numbers of the run that wrote it;
        // this run's numbers are found by name.
        let numbers: HashMap<String, HostId> = self
            .links
            .iter()
            .filter(|(_, link)| !link.core.trial())
            .filter_map(|(c, link)| Some((link.reach.destination()?.to_string(), *c)))
            .collect();
        let launch = (self.launch.start_dir.clone(), self.launch.cwd.take());
        let edge = self.list_edge();
        let effects = self.table.restore_layout(&mut self.layout.core, saved, &numbers, launch, edge);
        for tab in self.layout.model().sessions() {
            self.ensure_view(tab, cx);
        }
        self.carry_out_layout(effects, cx);
    }

    /// Without a daemon there is still a window, saying why.
    pub(in crate::gui) fn show_first_window(&mut self, cx: &mut Context<Self>) {
        if self.layout.windows.is_empty() {
            cx.defer(reconcile);
        }
    }

    /// After a reconnect every subscription is made again. Sessions the daemon
    /// no longer has lose their tabs; a new run means new processes, which the
    /// views learn from the incarnations in the snapshot.
    pub(in crate::gui) fn reconcile_after_reconnect(&mut self, host: HostId, cx: &mut Context<Self>) {
        let effects = self.layout.core.listed(host, self.table.sessions(), self.launch.start_dir.clone());
        let table = &self.table;
        self.views.retain(|id, _| id.host != host || table.contains(*id));
        self.pictures_named(cx);
        self.carry_out_layout(effects, cx);
        for tab in self.layout.model().sessions().into_iter().filter(|s| s.host == host) {
            self.ensure_view(tab, cx);
        }
        let look = self.look(cx);
        for (id, (view, _)) in self.views.iter().filter(|(k, _)| k.host == host) {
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

    /// A host out of the window: its tabs with it.
    pub(in crate::gui) fn drop_tabs_of(&mut self, host: HostId, cx: &mut Context<Self>) {
        let effects = self.layout.core.dropped(host, self.table.sessions());
        self.carry_out_layout(effects, cx);
    }
}

/// Open a GPUI window for every model window that has none, then close the
/// GPUI windows whose model window is gone ([`settle`]). GPUI opens a window
/// after this returns, so closing waits for it: a window's only tab dragged
/// out into a new one leaves no moment without a window, at which GPUI would
/// end the process.
pub fn reconcile(cx: &mut App) {
    let shell = shell(cx);
    let missing: Vec<(WindowId, Option<molf_layout::Bounds>)> = shell.update(cx, |s, _| {
        let layout = &mut s.layout;
        let model = layout.core.model();
        layout.opening.retain(|id, _| model.window(*id).is_some());
        let known = |id| layout.windows.contains_key(&id) || layout.opening.contains_key(&id);
        model.windows().iter().filter(|w| !known(w.id)).map(|w| (w.id, w.bounds)).collect()
    });
    for (id, bounds) in missing {
        let opening = open(id, bounds, cx);
        shell.update(cx, |s, _| s.layout.opening.insert(id, opening));
    }
    settle(cx);
}

/// The GPUI window of the model's window `id`. It is written down as it is
/// built, in the same step of GPUI's that opens it: there is no open window
/// the shell does not know of.
fn open(id: WindowId, bounds: Option<molf_layout::Bounds>, cx: &mut App) -> Task<()> {
    let bounds = match bounds {
        Some(b) => Bounds { origin: point(px(b.x), px(b.y)), size: size(px(b.width), px(b.height)) },
        None => Bounds::centered(None, size(px(1100.), px(700.)), cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some("molf".to_string()),
        ..Default::default()
    };
    // The Kit wraps the view in its `Root`, which hosts the widget
    // library's layers — dialogs, notifications, menus, tooltips.
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        let view = cx.new(|cx| WindowView::new(id, window, cx));
        let opened = (window.window_handle(), view.clone());
        shell(cx).update(cx, |s, _| s.layout.windows.insert(id, opened));
        view
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            shell(cx).update(cx, |s, _| s.layout.opening.remove(&id));
            if let Err(error) = opened {
                tracing::error!("window {id:?} did not open: {error}");
            }
            settle(cx);
        });
    })
}

/// The rest of [`reconcile`], once no window is on its way: close the ones
/// the model lost, and tell every view whether it is on view.
fn settle(cx: &mut App) {
    let shell = shell(cx);
    if !shell.read(cx).layout.opening.is_empty() {
        return;
    }
    let gone: Vec<AnyWindowHandle> = shell.update(cx, |s, _| {
        let model = s.layout.core.model();
        s.layout.windows.extract_if(|id, _| model.window(*id).is_none()).map(|(_, (handle, _))| handle).collect()
    });
    for handle in gone {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    // A tab that is gone stops costing screens at once, one behind another
    // tab after a while; shown again, its view attaches on its first frame.
    let views: Vec<(Entity<TerminalView>, bool, bool)> = {
        let s = shell.read(cx);
        let placed: HashSet<Key> = s.layout.model().sessions().into_iter().collect();
        let unseen: HashSet<Key> = s
            .layout
            .unseen
            .iter()
            .filter_map(|id| s.layout.model().window(*id))
            .flat_map(|w| w.tabs().filter_map(molf_layout::Tab::session))
            .collect();
        let shown: HashSet<Key> =
            s.layout.model().shown().into_iter().filter(|session| !unseen.contains(session)).collect();
        s.views.iter().map(|(id, (view, _))| (view.clone(), placed.contains(id), shown.contains(id))).collect()
    };
    for (view, placed, shown) in views {
        view.update(cx, |view, cx| {
            view.set_on_view(shown, cx);
            if !placed {
                view.detach(cx);
            }
        });
    }
    // A toast said before the first window opened is said now.
    crate::gui::activity::toast::show(cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file of a run with another host in it: the key `"1"` reads
    /// as a number, and what is read writes back the same.
    #[test]
    fn windows_json_with_another_host_reads_back() {
        let text = r#"{
          "version": 1,
          "hosts": { "1": "rednite" },
          "order": [],
          "layout": {
            "windows": [{
              "id": 2, "number": 1,
              "bounds": { "x": 0.0, "y": 0.0, "width": 800.0, "height": 600.0 },
              "list_share": 0.22,
              "root": { "kind": "group", "id": 7, "tabs": [
                { "id": 6, "session": { "host": 1, "id": 42 } }
              ], "selected": 0 },
              "active_group": 7
            }],
            "active_window": 2,
            "next_id": 9
          }
        }"#;
        let state: WindowsState = serde_json::from_str(text).expect("windows.json reads");
        let saved = state.saved();
        assert_eq!(saved.hosts.get(&1).map(String::as_str), Some("rednite"));
        let again: WindowsState =
            serde_json::from_slice(&serde_json::to_vec(&WindowsState::new(saved.clone())).unwrap()).unwrap();
        assert_eq!(again.hosts, saved.hosts);
    }
}
