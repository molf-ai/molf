//! The one owner of the layout: the model, the view of every session, and the
//! GPUI window of every model window. Every change goes through [`Shell::apply`],
//! which runs a model operation and then brings the GPUI windows in line with
//! the model — opening the ones it gained, closing the ones it lost. Nothing
//! else opens or closes a window, so "the tab is in two windows" has no place
//! to happen (F6 in the archive).

use std::collections::HashMap;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Global, WindowBounds, WindowHandle, WindowOptions, point, px, size,
};
use molf_layout::{SessionId, WindowId, Workspace};

use crate::{stub::Stub, view::WindowView};

/// A tab being dragged. Carried by GPUI's drag and kept here as well: a drop
/// outside every window is seen by a mouse-up listener, which GPUI does not
/// hand the drag's value (W7).
#[derive(Clone, Copy, Debug)]
pub struct TabDrag {
    pub tab: molf_layout::TabId,
}

pub struct Shell {
    pub model: Workspace,
    views: HashMap<SessionId, Entity<Stub>>,
    windows: HashMap<WindowId, WindowHandle<WindowView>>,
    pub drag: Option<TabDrag>,
    next_session: u64,
    ticking: bool,
}

#[derive(Clone)]
pub struct GlobalShell(pub Entity<Shell>);

impl Global for GlobalShell {}

pub fn shell(cx: &App) -> Entity<Shell> {
    cx.global::<GlobalShell>().0.clone()
}

/// Run `f` on the shell outside of whatever is being updated now. Every
/// gesture and command goes through here: a window handler runs inside its
/// window's update, and a window in its own update is out of GPUI's table —
/// touching it from there fails silently (W6).
pub fn later(cx: &mut App, f: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static) {
    cx.defer(move |cx| {
        let shell = shell(cx);
        shell.update(cx, f);
    });
}

impl Shell {
    pub fn start(sessions: usize, ticking: bool, cx: &mut App) -> Entity<Shell> {
        let shell = cx.new(|_| Shell {
            model: Workspace::new(),
            views: HashMap::new(),
            windows: HashMap::new(),
            drag: None,
            next_session: 0,
            ticking,
        });
        cx.set_global(GlobalShell(shell.clone()));
        shell.update(cx, |shell, cx| {
            for _ in 0..sessions {
                let session = shell.new_session(cx);
                let group = shell.model.windows()[0].active_group();
                shell.model.open(session, molf_layout::Place::Group { group, index: None }).expect("a fresh session");
            }
        });
        reconcile(cx);
        shell
    }

    pub fn view(&self, session: SessionId) -> Option<&Entity<Stub>> {
        self.views.get(&session)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn handle(&self, window: WindowId) -> Option<WindowHandle<WindowView>> {
        self.windows.get(&window).copied()
    }

    /// A session of the stand. In molf this is the daemon's `Spawn`.
    pub fn new_session(&mut self, cx: &mut App) -> SessionId {
        self.next_session += 1;
        let session = SessionId(self.next_session);
        self.views.insert(session, Stub::spawn(session, self.ticking, cx));
        session
    }

    /// Run one model operation and bring the windows in line with it.
    pub fn apply<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace) -> R) -> R {
        let result = f(&mut self.model);
        if let Err(broken) = self.model.check() {
            panic!("the layout broke an invariant: {broken}");
        }
        cx.notify();
        // Outside the shell's update: a window opening draws at once, and its
        // view reads the shell.
        cx.defer(reconcile);
        result
    }

    /// Which of our windows is under a point on the screen, other than
    /// `except`. Arithmetic over window bounds: it cannot know that someone
    /// else's window lies on top, and GPUI offers no system hit test.
    pub fn window_under(&self, x: f32, y: f32, except: WindowId, cx: &mut App) -> Option<WindowId> {
        self.windows.iter().filter(|(id, _)| **id != except).find_map(|(id, handle)| {
            let bounds = handle.update(cx, |_, window, _| window.bounds()).ok()?;
            let (bx, by) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            (x >= bx && x < bx + bw && y >= by && y < by + bh).then_some(*id)
        })
    }
}

/// Open a GPUI window for every model window that has none; close the GPUI
/// windows whose model window is gone. The model window exists before its
/// GPUI window is asked for, and the tab left its old place in the same model
/// call — which is the order of W6, kept by construction.
pub fn reconcile(cx: &mut App) {
    let shell = shell(cx);
    let (wanted, open): (Vec<(WindowId, Option<molf_layout::Bounds>)>, Vec<WindowId>) = {
        let s = shell.read(cx);
        (s.model.windows().iter().map(|w| (w.id, w.bounds)).collect(), s.windows.keys().copied().collect())
    };
    for (id, bounds) in &wanted {
        if open.contains(id) {
            continue;
        }
        let bounds = match bounds {
            Some(b) => Bounds { origin: point(px(b.x), px(b.y)), size: size(px(b.width), px(b.height)) },
            None => Bounds::centered(None, size(px(900.), px(600.)), cx),
        };
        let id = *id;
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        match cx.open_window(options, |window, cx| cx.new(|cx| WindowView::new(id, window, cx))) {
            Ok(handle) => {
                shell.update(cx, |s, _| s.windows.insert(id, handle));
            }
            Err(error) => eprintln!("window {id:?} did not open: {error}"),
        }
    }
    let gone: Vec<(WindowId, WindowHandle<WindowView>)> = shell.update(cx, |s, _| {
        let gone: Vec<WindowId> = s.windows.keys().filter(|id| !wanted.iter().any(|(w, _)| w == *id)).copied().collect();
        gone.into_iter().filter_map(|id| s.windows.remove(&id).map(|h| (id, h))).collect()
    });
    for (_, handle) in gone {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}
