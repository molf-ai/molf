//! The rules of the window that stand between its layout and its list
//! (D259): what closing a tab does, where a new terminal opens, and what a
//! row dropped in a strip does to both. Neither automaton holds them alone
//! — a tab is the layout's, the session is the list's, the link to the
//! host is the host's — so they are here, read over both, and the window
//! carries out what they answer from its own thread.
//!
//! Not an automaton: nothing is kept here. Each rule reads `&Layout` and
//! `&Sessions` and says what to do; the changes are the automata's own
//! operations and events, which the window applies as it does any other.

use std::path::{Path, PathBuf};

use molf_layout::{GroupId, Place, SessionId as Key, TabId, WindowId};
use molf_proto::{CallError, RefusedReason};

use crate::{
    layout::{LOCAL, Layout},
    sessions::{self, Sessions},
};

/// What closing a tab does (D289).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Close {
    /// The tab goes; the session, if any, lives on out of sight: the list's
    /// tab, or one whose host is out of reach — without its daemon nothing
    /// can end.
    Hide,
    /// The session ends with its tab if only a shell at its prompt goes
    /// with it; otherwise the daemon refuses, and the tab only hides
    /// ([`close_refused`]). The daemon checks, not the window: it is the
    /// one that knows what runs, at the moment it would end it.
    Kill { session: Key, incarnation: u32 },
}

/// What a refused close is (D289).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseRefused {
    /// A program runs there: the tab hides and the program goes on.
    Hide,
    /// Anything else is said, as any refusal is.
    Say,
}

/// Closing `tab`.
pub fn close_tab(layout: &Layout, sessions: &Sessions<Key>, tab: TabId) -> Close {
    let session = layout.model().tab(tab).and_then(|t| t.session()).filter(|s| sessions.online(&s.host));
    match session.and_then(|s| Some((s, sessions.get(&s)?))) {
        Some((session, info)) => Close::Kill { session, incarnation: info.incarnation },
        None => Close::Hide,
    }
}

/// What the daemon's refusal of a close asks of the window.
pub fn close_refused(error: &CallError) -> CloseRefused {
    match error.reason() {
        Some(RefusedReason::ProgramRunning) => CloseRefused::Hide,
        _ => CloseRefused::Say,
    }
}

/// Where a terminal opens when nothing better is known: the daemon's home,
/// or the root, a folder that surely exists.
pub fn home_or_root(home: Option<&Path>) -> PathBuf {
    home.map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
}

/// The host of `window`'s tab in front (D201); this machine from an
/// empty window.
pub fn front_host(layout: &Layout, window: WindowId) -> u16 {
    layout.model().selected_session(window).map_or(LOCAL, |session| session.host)
}

/// Where a new terminal of `window` opens (S5, D201): on `on`, or on the
/// host of the tab in front; in that tab's live folder when it is on
/// that host, otherwise in the host's home — `home` says each
/// daemon's, as its hello did. The folder is not checked: it is on the
/// daemon's machine, and the daemon refuses one that is gone (DM9).
pub fn new_terminal(
    layout: &Layout,
    sessions: &Sessions<Key>,
    window: WindowId,
    on: Option<u16>,
    home: impl Fn(u16) -> Option<PathBuf>,
) -> (u16, PathBuf) {
    let front = front_host(layout, window);
    let host = on.unwrap_or(front);
    let live = (host == front)
        .then(|| layout.model().selected_session(window))
        .flatten()
        .and_then(|session| sessions.get(&session))
        .map(|info| info.cwd.as_path().to_path_buf());
    let cwd = live.unwrap_or_else(|| home_or_root(home(host).as_deref()));
    (host, cwd)
}

/// A row or a tab let go in a gap of a strip (D123).
#[derive(Debug, Clone)]
pub struct StripDrop {
    /// Where the tab goes: into the group, at the gap.
    pub place: Place,
    /// The row's move in the list, when it has one: a strip is the list
    /// laid on its side, so the gap is a place in the list.
    pub row: Option<sessions::Event<Key>>,
}

/// `moving` — the session of what was dragged, if any — let go in a gap of
/// `group`'s strip: before its `index`-th tab, or past the end. The place
/// in the list is read before anything moves (`Layout::slot`).
pub fn drop_in_strip(
    layout: &Layout,
    sessions: &Sessions<Key>,
    moving: Option<Key>,
    group: GroupId,
    index: usize,
) -> StripDrop {
    let row = moving
        .and_then(|moving| layout.slot(moving, group, index, sessions))
        .map(|(key, index)| sessions::Event::Place { key, index, among: None });
    StripDrop { place: Place::Group { group, index: Some(index) }, row }
}

#[cfg(test)]
mod tests {
    use molf_proto::{ErrorCode, Lifecycle, SessionId, SessionInfo, WirePath};

    use super::*;
    use crate::sessions::Event;

    fn info(id: u64, cwd: &str) -> SessionInfo {
        SessionInfo {
            id: SessionId(id),
            incarnation: 3,
            name: format!("s{id}"),
            user_name: None,
            cwd: WirePath::new(cwd),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Lifecycle::Running,
            agent: None,
            notice: None,
        }
    }

    /// One window, this machine's sessions 1 and 2 and host 4's
    /// session 1, each with a tab, the last opened in front.
    fn window() -> (Layout, Sessions<Key>, WindowId) {
        let mut sessions = Sessions::default();
        sessions.apply(Event::Listed(LOCAL, vec![info(1, "/here/one"), info(2, "/here/two")]));
        sessions.apply(Event::Online(LOCAL, true));
        sessions.apply(Event::Listed(4, vec![info(1, "/far/one")]));
        sessions.apply(Event::Online(4, true));
        let mut layout = Layout::default();
        let window = layout.model().windows()[0].id;
        let _ = layout.op(&sessions, |ws| {
            for key in [Key::new(LOCAL, 1), Key::new(LOCAL, 2), Key::new(4, 1)] {
                ws.open(key, Place::Window(window)).unwrap();
            }
        });
        (layout, sessions, window)
    }

    fn tab(layout: &Layout, key: Key) -> TabId {
        layout.model().tab_of(key).unwrap()
    }

    fn homes(host: u16) -> Option<PathBuf> {
        (host == 4).then(|| PathBuf::from("/home/far"))
    }

    /// D289, D244: a tab ends its session — asking the daemon to, only if
    /// idle — unless its host is out of reach; the list's tab only closes.
    #[test]
    fn a_closed_tab_ends_its_session_unless_it_lives_on() {
        let (layout, mut sessions, _) = window();
        let one = Key::new(LOCAL, 1);
        assert_eq!(close_tab(&layout, &sessions, tab(&layout, one)), Close::Kill { session: one, incarnation: 3 });
        let far = Key::new(4, 1);
        sessions.apply(Event::Online(4, false));
        assert_eq!(close_tab(&layout, &sessions, tab(&layout, far)), Close::Hide, "out of reach");
        let mut layout = layout;
        let window = layout.model().windows()[0].id;
        let (list, _) = layout.op(&sessions, |ws| ws.show_list(window, molf_layout::ListEdge::Left).unwrap());
        assert_eq!(close_tab(&layout, &sessions, list), Close::Hide, "the list's tab");
    }

    /// D289: a program running hides the tab; any other refusal is said.
    #[test]
    fn a_program_running_hides_the_tab() {
        let busy = CallError::refused(RefusedReason::ProgramRunning);
        assert_eq!(close_refused(&busy), CloseRefused::Hide);
        let gone = CallError::new(ErrorCode::NoSuchSession);
        assert_eq!(close_refused(&gone), CloseRefused::Say);
    }

    /// S5, D201: a new terminal opens where the person is — the host
    /// and the live folder of the tab in front; on another host, in its
    /// home; with no home known, at the root; from an empty window, this
    /// machine.
    #[test]
    fn a_new_terminal_opens_where_the_person_is() {
        let (mut layout, sessions, window) = window();
        assert_eq!(new_terminal(&layout, &sessions, window, None, homes), (4, PathBuf::from("/far/one")));
        assert_eq!(new_terminal(&layout, &sessions, window, Some(4), homes), (4, PathBuf::from("/far/one")));
        assert_eq!(new_terminal(&layout, &sessions, window, Some(LOCAL), homes), (LOCAL, PathBuf::from("/")));
        let _ = layout.op(&sessions, |ws| ws.select(ws.tab_of(Key::new(LOCAL, 2)).unwrap()));
        assert_eq!(new_terminal(&layout, &sessions, window, None, homes), (LOCAL, PathBuf::from("/here/two")));
        assert_eq!(new_terminal(&layout, &sessions, window, Some(4), homes), (4, PathBuf::from("/home/far")));

        let empty = Layout::default();
        let window = empty.model().windows()[0].id;
        assert_eq!(front_host(&empty, window), LOCAL);
        assert_eq!(new_terminal(&empty, &sessions, window, None, homes), (LOCAL, PathBuf::from("/")));
    }

    /// D123: a tab let go in a gap goes into the group there, and its row
    /// to the place in the list the gap stands for; a tab dropped on itself
    /// moves no row.
    #[test]
    fn a_drop_in_a_strip_moves_the_tab_and_the_row() {
        let (layout, sessions, window) = window();
        let group = layout.model().window(window).unwrap().active_group();
        let tabs = layout.model().window(window).unwrap().active().tabs().len();
        let far = Key::new(4, 1);
        let drop = drop_in_strip(&layout, &sessions, Some(far), group, tabs - 3);
        assert_eq!(drop.place, Place::Group { group, index: Some(tabs - 3) });
        assert!(matches!(drop.row, Some(Event::Place { key, index: 0, among: None }) if key == far));
        let drop = drop_in_strip(&layout, &sessions, Some(far), group, tabs - 1);
        assert!(drop.row.is_none(), "on itself");
        assert!(drop_in_strip(&layout, &sessions, None, group, 0).row.is_none(), "nothing of the list");
    }
}
