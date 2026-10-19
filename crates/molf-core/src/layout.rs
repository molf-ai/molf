//! The window's windows and tabs against the sessions (W12, D79, D123):
//! the saved layout brought back at the start, the tabs of a host
//! whose list came reconciled with it, a host's tabs gone with it, and
//! where in the list a gap of a strip or a step of a tab stands. The model
//! itself is `molf_layout::Workspace`; what this adds is what the layout
//! decides about the sessions — and every strip follows the list's order.
//!
//! The window only: the phone has no windows. Opening and closing what the
//! model says, writing `windows.json`, and the terminals' views are the
//! window's to carry out.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

use molf_layout::{GroupId, ListEdge, Place, SessionId as Key, Space, Tab, WindowId, Workspace};
use serde::{Deserialize, Serialize};

use crate::{order::Order, sessions::Sessions};

/// This machine, in the window's numbering of hosts.
pub const LOCAL: u16 = 0;

/// What `windows.json` keeps (W12): the layout, nothing of any screen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Saved {
    /// The other hosts by the numbers the layout's sessions carry, as
    /// the run that wrote it numbered them: the next run numbers them anew
    /// and finds them by name.
    #[serde(default)]
    pub hosts: BTreeMap<u16, String>,
    /// The person's order of the list, across hosts (D210).
    #[serde(default)]
    pub order: Order<Key>,
    pub layout: Workspace,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// A new terminal on `host` in `cwd`, shown at `place` once its
    /// daemon has it.
    Spawn { host: u16, cwd: PathBuf, place: Place },
    /// The layout changed, or the window in front did.
    Changed { layout: bool },
}

/// How a change of the model came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub layout: bool,
    pub active: bool,
}

impl Outcome {
    fn effects(self) -> Vec<Effect> {
        if self.layout || self.active { vec![Effect::Changed { layout: self.layout }] } else { Vec::new() }
    }
}

/// What a host's list, come in, asks of the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnList {
    /// This machine's first: bring the saved layout back ([`Layout::restore`]).
    Restore,
    /// Its tabs follow what it has now ([`Layout::listed`]).
    Reconcile,
    /// Another host's before this machine's: the saved layout, when it
    /// comes back, reconciles it.
    Wait,
}

pub struct Layout {
    model: Workspace,
    /// The saved layout was brought back: the start is over.
    restored: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { model: Workspace::new(), restored: false }
    }
}

impl Layout {
    pub fn model(&self) -> &Workspace {
        &self.model
    }

    pub fn restored(&self) -> bool {
        self.restored
    }

    /// A list of `host` came; `here` — this machine's, whose first list
    /// starts the run's layout (W12).
    pub fn on_list(&self, here: bool) -> OnList {
        match (self.restored, here) {
            (true, _) => OnList::Reconcile,
            (false, true) => OnList::Restore,
            (false, false) => OnList::Wait,
        }
    }

    /// One model operation. Wherever a tab went, and however the list
    /// moved meanwhile, every strip shows its sessions in the list's order
    /// (D123).
    pub fn op<R>(&mut self, sessions: &Sessions<Key>, f: impl FnOnce(&mut Workspace) -> R) -> (R, Outcome) {
        let (revision, active) = (self.model.revision(), self.model.active_window());
        let result = f(&mut self.model);
        self.model.follow_order(|s| sessions.position(&s));
        // A broken invariant is a defect of the model, not of the person;
        // the tests are where it is caught, and a release build does not
        // walk the whole layout on every move of a border.
        #[cfg(debug_assertions)]
        if let Err(broken) = self.model.check() {
            panic!("the layout broke an invariant: {broken}");
        }
        let outcome =
            Outcome { layout: self.model.revision() != revision, active: self.model.active_window() != active };
        (result, outcome)
    }

    /// The first list of this machine's daemon came (W12): the saved layout
    /// back, renumbered by the hosts' names — `numbers` says what this
    /// run calls each — and the person's order with it; without the
    /// sessions this machine's daemon no longer has, and those of another
    /// host whose list came first. The tabs of a host not heard
    /// from yet wait for its list (it may be slow, or away). No file — one
    /// window, its session list shown, with a terminal where `molf` was
    /// started; `cwd` — `molf DIR` — a terminal there: in that window when
    /// nothing came back, in a new one beside the tabs that did.
    pub fn restore(
        &mut self,
        saved: Option<Saved>,
        numbers: &HashMap<String, u16>,
        sessions: &mut Sessions<Key>,
        (start_dir, cwd): (PathBuf, Option<PathBuf>),
        edge: ListEdge,
    ) -> Vec<Effect> {
        self.restored = true;
        let fresh = match saved {
            Some(saved) => {
                let numbers: HashMap<u16, u16> = saved
                    .hosts
                    .iter()
                    .filter_map(|(old, name)| Some((*old, *numbers.get(name)?)))
                    .chain([(LOCAL, LOCAL)])
                    .collect();
                let renumber = |s: &Key| numbers.get(&s.host).map(|c| Key::new(*c, s.id));
                sessions.apply(crate::sessions::Event::Restore(Order::new(
                    saved.order.keys().iter().filter_map(renumber).collect(),
                )));
                let mut layout = saved.layout;
                layout.renumber_sessions(|s| renumber(&s));
                // A project's tabs are kept by its host's number too (W13).
                layout.renumber_spaces(|host| numbers.get(&host).copied());
                // A host whose list is in keeps only the tabs of
                // sessions it has; one not heard from yet keeps them until
                // its list comes.
                let heard = |c: u16| c == LOCAL || sessions.online(&c);
                self.model = layout.restore(|s| !heard(s.host) || sessions.contains(&s));
                // Written down in an order the list may have left since.
                self.model.follow_order(|s| sessions.position(&s));
                false
            }
            None => true,
        };
        let mut out = vec![Effect::Changed { layout: true }];
        let window = self.model.windows()[0].id;
        if fresh {
            // The first window shows its session list; the moved-out ones
            // start without (W8).
            let _ = self.op(sessions, |ws| ws.show_list(window, edge));
        }
        // A new daemon starts with no sessions (DM13): the windows written
        // down keep their places, and the one left gets a shell rather than
        // stand empty. With `molf DIR` that shell is the one asked for, in
        // DIR: a second window beside an empty one is two windows for one
        // request — what a launcher bound to `molf DIR` did on a cold start.
        if fresh || self.model.sessions().is_empty() {
            out.push(Effect::Spawn { host: LOCAL, cwd: cwd.unwrap_or(start_dir), place: Place::Window(window) });
        } else if let Some(dir) = cwd {
            out.push(Effect::Spawn { host: LOCAL, cwd: dir, place: Place::NewWindow { bounds: None } });
        }
        out
    }

    /// `host`'s list came after the start: its sessions it no longer
    /// has lose their tabs. A new daemon here starts with no sessions
    /// (DM13): a window it left with no terminal gets a shell, as at a
    /// start; one the person had emptied themselves stays empty.
    pub fn listed(&mut self, host: u16, sessions: &Sessions<Key>, start_dir: PathBuf) -> Vec<Effect> {
        let gone: Vec<Key> =
            self.model.sessions().into_iter().filter(|s| s.host == host && !sessions.contains(s)).collect();
        let emptied = !gone.is_empty();
        let (_, outcome) = self.op(sessions, |ws| {
            for session in gone {
                ws.remove_session(session);
            }
        });
        let mut out = outcome.effects();
        if host == LOCAL && emptied && self.model.sessions().is_empty() {
            let window = self.model.active_window();
            out.push(Effect::Spawn { host: LOCAL, cwd: start_dir, place: Place::Window(window) });
        }
        out
    }

    /// A host out of the window: its tabs go — once the start is over;
    /// before it the layout is not this run's yet.
    pub fn dropped(&mut self, host: u16, sessions: &Sessions<Key>) -> Vec<Effect> {
        if !self.restored {
            return Vec::new();
        }
        let mine: Vec<Key> = self.model.sessions().into_iter().filter(|s| s.host == host).collect();
        let (_, outcome) = self.op(sessions, |ws| {
            for session in mine {
                ws.remove_session(session);
            }
        });
        outcome.effects()
    }

    /// The place in the list a gap of a strip stands for (D123), before
    /// anything moves: the session, its index once it is taken out, and its
    /// section — that of the tab it was dropped before, in that tab's
    /// section; after the last tab, in its section; on the line, last among
    /// the pinned. `None` when there is nothing to move against — the
    /// list's tab, a tab dropped on itself, a strip with no other session.
    pub fn slot(
        &self,
        moving: Key,
        group: GroupId,
        index: usize,
        on_line: bool,
        sessions: &Sessions<Key>,
    ) -> Option<(Key, usize, bool)> {
        if !sessions.contains(&moving) {
            return None;
        }
        let tabs = self.model.windows().iter().find_map(|w| w.group(group))?.tabs();
        let index = index.min(tabs.len());
        if !on_line && tabs.get(index).and_then(Tab::session) == Some(moving) {
            return None;
        }
        let others = |range: &[Tab]| -> Vec<Key> {
            range.iter().filter_map(Tab::session).filter(|s| *s != moving && sessions.contains(s)).collect()
        };
        let (neighbour, after) = match others(&tabs[index..]).first() {
            Some(right) => (*right, false),
            None => (*others(&tabs[..index]).last()?, true),
        };
        let pinned = on_line || sessions.get(&neighbour)?.pinned;
        let at = rank_without(sessions, moving, neighbour)?;
        Some((moving, if after { at + 1 } else { at }, pinned))
    }

    /// `MoveTabLeft` / `MoveTabRight` (D123): the selected tab of `window`
    /// steps past its neighbour in the strip, which is a step past it in
    /// the list. The line between the sections is a step of its own: a
    /// neighbour on the other side of it is not passed, the tab only
    /// crosses the line and stands at that end of the other section. At
    /// the end of the strip it stays.
    pub fn shift(&self, window: WindowId, delta: isize, sessions: &Sessions<Key>) -> Option<(Key, usize, bool)> {
        let group = self.model.window(window)?.active();
        let tabs = group.tabs();
        let at = group.selected_index();
        let moving = tabs.get(at).and_then(Tab::session)?;
        let mine = |tab: &Tab| tab.session().filter(|s| sessions.contains(s));
        let neighbour =
            if delta > 0 { tabs[at + 1..].iter().find_map(mine) } else { tabs[..at].iter().rev().find_map(mine) }?;
        let (from, to) = (sessions.get(&moving)?, sessions.get(&neighbour)?);
        let (pinned, same_side) = (to.pinned, from.pinned == to.pinned);
        let rank = rank_without(sessions, moving, neighbour)?;
        let after = (delta > 0) == same_side;
        Some((moving, if after { rank + 1 } else { rank }, pinned))
    }

    /// The terminals not sorted into a project yet, into the one their
    /// folder is in now (W13): `space_of` says it, `None` while a session's
    /// host has not said where it is. Cheap when there is nothing to sort.
    pub fn sort(&mut self, sessions: &Sessions<Key>, space_of: impl Fn(Key) -> Option<Space>) -> Outcome {
        if !self.model.has_unsorted() {
            return Outcome { layout: false, active: false };
        }
        self.op(sessions, |ws| ws.sort_spaces(space_of)).1
    }

    /// Where a window is now: no change of any layout, so no window is
    /// told. Whether it moved.
    pub fn set_bounds(&mut self, window: WindowId, bounds: molf_layout::Bounds) -> bool {
        let moved = self.model.window(window).is_some_and(|w| w.bounds != Some(bounds));
        moved && self.model.set_bounds(window, bounds).is_ok()
    }

    /// The saved layout as `windows.json` keeps it, with the hosts
    /// named.
    pub fn saved(&self, hosts: BTreeMap<u16, String>, order: Order<Key>) -> Saved {
        Saved { hosts, order, layout: self.model.clone() }
    }
}

/// Where `of` stands in the list once `taken` is taken out: the index a
/// move counts with.
fn rank_without(sessions: &Sessions<Key>, taken: Key, of: Key) -> Option<usize> {
    sessions.arranged().iter().filter(|k| **k != taken).position(|k| *k == of)
}

#[cfg(test)]
mod tests {
    use molf_proto::{Lifecycle, SessionId, SessionInfo, WirePath};

    use super::*;
    use crate::sessions::Event;

    fn info(id: u64) -> SessionInfo {
        SessionInfo {
            id: SessionId(id),
            incarnation: 1,
            name: format!("s{id}"),
            user_name: None,
            cwd: WirePath::new("/"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Lifecycle::Running,
            agent: None,
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
        }
    }

    fn sessions(host: u16, ids: &[u64]) -> Sessions<Key> {
        let mut sessions = Sessions::default();
        sessions.apply(Event::Listed(host, ids.iter().map(|id| info(*id)).collect()));
        sessions.apply(Event::Online(host, true));
        sessions
    }

    fn launch() -> (PathBuf, Option<PathBuf>) {
        (PathBuf::from("/start"), None)
    }

    fn spawns(effects: &[Effect]) -> usize {
        effects.iter().filter(|e| matches!(e, Effect::Spawn { .. })).count()
    }

    /// No file: one window with its list and a terminal where molf began.
    #[test]
    fn a_fresh_start_is_one_window_with_a_terminal() {
        let mut layout = Layout::default();
        let mut s = sessions(LOCAL, &[]);
        assert_eq!(layout.on_list(false), OnList::Wait, "a far list before this machine's");
        assert_eq!(layout.on_list(true), OnList::Restore);
        let effects = layout.restore(None, &HashMap::new(), &mut s, launch(), ListEdge::Left);
        assert_eq!(spawns(&effects), 1);
        assert!(layout.restored());
        assert_eq!(layout.on_list(true), OnList::Reconcile, "once a run");
        assert_eq!(layout.model().windows().len(), 1);
    }

    /// The saved layout renumbered by name: a far host heard from keeps
    /// only what it has; one not heard from keeps its tabs for its list.
    #[test]
    fn a_saved_layout_comes_back_renumbered() {
        let mut saved = Layout::default();
        let window = saved.model().windows()[0].id;
        let mut both = sessions(LOCAL, &[1]);
        both.apply(Event::Listed(5, vec![info(7), info(8)]));
        let _ = saved.op(&both, |ws| {
            ws.open(Key::new(LOCAL, 1), Place::Window(window)).unwrap();
            ws.open(Key::new(5, 7), Place::Window(window)).unwrap();
            ws.open(Key::new(5, 8), Place::Window(window)).unwrap();
        });
        let file = saved.saved(BTreeMap::from([(5, "devbox".to_string())]), Order::default());

        // This run calls devbox 2, and its list has not come.
        let mut layout = Layout::default();
        let mut s = sessions(LOCAL, &[1]);
        let numbers = HashMap::from([("devbox".to_string(), 2)]);
        let effects = layout.restore(Some(file), &numbers, &mut s, launch(), ListEdge::Left);
        assert_eq!(spawns(&effects), 0, "tabs came back");
        assert_eq!(layout.model().sessions().len(), 3);
        assert!(layout.model().sessions().contains(&Key::new(2, 8)));

        // Its list comes without session 8.
        s.apply(Event::Listed(2, vec![info(7)]));
        s.apply(Event::Online(2, true));
        let effects = layout.listed(2, &s, PathBuf::from("/start"));
        assert_eq!(effects, [Effect::Changed { layout: true }]);
        assert!(!layout.model().sessions().contains(&Key::new(2, 8)));
    }

    /// W13: a project's tabs come back under its host's number of this
    /// run; the project of a host this run does not have is no project —
    /// its tabs of other hosts wait unsorted.
    #[test]
    fn spaces_are_renumbered_with_their_hosts() {
        let far = |host| Some(Space { host, root: Some("/srv/app".into()) });
        let mut saved = Layout::default();
        let window = saved.model().windows()[0].id;
        let mut both = sessions(LOCAL, &[1, 2]);
        both.apply(Event::Listed(5, vec![info(7)]));
        let _ = saved.op(&both, |ws| {
            ws.open(Key::new(LOCAL, 1), Place::Window(window)).unwrap();
            ws.sort_spaces(|_| Some(Space { host: LOCAL, root: None }));
            ws.open_in(Key::new(5, 7), window, far(5)).unwrap();
            ws.open_in(Key::new(LOCAL, 2), window, far(6)).unwrap();
        });
        let hosts = BTreeMap::from([(5, "devbox".to_string()), (6, "gone".to_string())]);
        let file = saved.saved(hosts, Order::default());

        let mut layout = Layout::default();
        let mut s = sessions(LOCAL, &[1, 2]);
        let numbers = HashMap::from([("devbox".to_string(), 2)]);
        layout.restore(Some(file), &numbers, &mut s, launch(), ListEdge::Left);
        let w = &layout.model().windows()[0];
        let parked: Vec<_> = w.parked().iter().map(|p| p.space.clone()).collect();
        assert!(parked.contains(&far(2)), "devbox's project under its new number: {parked:?}");
        assert!(parked.contains(&None), "a gone host's project: its tab unsorted");
        assert!(layout.model().has_unsorted());
        layout.model().check().unwrap();
    }

    /// `molf DIR`: with nothing to come back to its terminal is the one
    /// window's, in DIR; beside tabs that came back it is a new window.
    #[test]
    fn molf_dir_opens_one_window_more_only_beside_tabs() {
        let dir = || (PathBuf::from("/start"), Some(PathBuf::from("/work")));
        let mut layout = Layout::default();
        let mut s = sessions(LOCAL, &[]);
        let effects = layout.restore(None, &HashMap::new(), &mut s, dir(), ListEdge::Left);
        let window = layout.model().windows()[0].id;
        let spawned: Vec<_> = effects.iter().filter(|e| matches!(e, Effect::Spawn { .. })).collect();
        assert_eq!(
            spawned,
            [&Effect::Spawn { host: LOCAL, cwd: PathBuf::from("/work"), place: Place::Window(window) }]
        );

        let mut saved = Layout::default();
        let mut s = sessions(LOCAL, &[1]);
        let first = saved.model().windows()[0].id;
        let _ = saved.op(&s, |ws| ws.open(Key::new(LOCAL, 1), Place::Window(first)));
        let file = saved.saved(BTreeMap::new(), Order::default());
        let mut layout = Layout::default();
        let effects = layout.restore(Some(file), &HashMap::new(), &mut s, dir(), ListEdge::Left);
        let spawned: Vec<_> = effects.iter().filter(|e| matches!(e, Effect::Spawn { .. })).collect();
        assert_eq!(
            spawned,
            [&Effect::Spawn { host: LOCAL, cwd: PathBuf::from("/work"), place: Place::NewWindow { bounds: None } }]
        );
    }

    /// A new daemon here with none of the sessions: the window it left
    /// empty gets a shell.
    #[test]
    fn a_new_daemon_gives_an_emptied_window_a_shell() {
        let mut layout = Layout::default();
        let mut s = sessions(LOCAL, &[1]);
        layout.restore(None, &HashMap::new(), &mut s, launch(), ListEdge::Left);
        let window = layout.model().windows()[0].id;
        let _ = layout.op(&s, |ws| ws.open(Key::new(LOCAL, 1), Place::Window(window)));
        s.apply(Event::Listed(LOCAL, vec![]));
        assert_eq!(spawns(&layout.listed(LOCAL, &s, PathBuf::from("/start"))), 1);
    }

    /// A gap of a strip is a place in the list: before the tab dropped
    /// before, in its section; past the last, after it.
    #[test]
    fn a_gap_of_a_strip_is_a_place_in_the_list() {
        let mut layout = Layout::default();
        let mut s = sessions(LOCAL, &[1, 2, 3]);
        layout.restore(None, &HashMap::new(), &mut s, launch(), ListEdge::Left);
        let window = layout.model().windows()[0].id;
        let _ = layout.op(&s, |ws| {
            for id in [1, 2, 3] {
                ws.open(Key::new(LOCAL, id), Place::Window(window)).unwrap();
            }
        });
        let group = layout.model().window(window).unwrap().active_group();
        let tabs = layout.model().window(window).unwrap().active().tabs().len();
        let k = |id| Key::new(LOCAL, id);
        // The list's tab is first in the strip: the first session tab is at 1.
        let first = tabs - 3;
        assert_eq!(layout.slot(k(3), group, first, false, &s), Some((k(3), 0, false)));
        assert_eq!(layout.slot(k(1), group, tabs, false, &s), Some((k(1), 2, false)));
        assert_eq!(layout.slot(k(1), group, first, false, &s), None, "dropped on itself");
    }
}
