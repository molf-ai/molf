//! The rules of the window that stand between its layout and its list
//! (D259): what closing a tab does, where a new terminal opens, and what a
//! row dropped in a strip does to both. Neither automaton holds them alone
//! — a tab is the layout's, the session and its pin are the list's, the
//! link to the host is the host's — so they are here, read over
//! both, and the window carries out what they answer from its own thread.
//!
//! Not an automaton: nothing is kept here. Each rule reads `&Layout` and
//! `&Sessions` and says what to do; the changes are the automata's own
//! operations and events, which the window applies as it does any other.

use std::path::{Path, PathBuf};

use molf_layout::{GroupId, Place, SessionId as Key, Space, TabId, WindowId};
use molf_proto::{CallError, RefusedReason};

use crate::{
    layout::{LOCAL, Layout},
    sessions::{self, Sessions},
};

/// What closing a tab does (D115).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Close {
    /// The tab goes; the session, if any, lives on out of sight: the list's
    /// tab, a pinned session's, or one whose host is out of reach —
    /// without its daemon nothing can end.
    Hide,
    /// The session ends with its tab: at once when only a shell at its
    /// prompt goes with it (`if_idle`), otherwise the daemon refuses and
    /// says what runs. The daemon checks, not the window: it is the one
    /// that knows what runs, at the moment it would end it.
    Kill { session: Key, incarnation: u32, if_idle: bool },
}

/// What a refused close is (D115).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseRefused {
    /// A program runs there: the person is asked what to do with it.
    Ask { program: String },
    /// Anything else is said, as any refusal is.
    Say,
}

/// Closing `tab`. `confirm`: the person wants a question before a program
/// ends with its tab (`terminal.confirm_close`); off, the tab closes
/// whatever runs in it.
pub fn close_tab(layout: &Layout, sessions: &Sessions<Key>, tab: TabId, confirm: bool) -> Close {
    let session = layout.model().tab(tab).and_then(|t| t.session()).filter(|s| sessions.online(&s.host));
    match session.and_then(|s| Some((s, sessions.get(&s)?))) {
        Some((session, info)) if !info.pinned => {
            Close::Kill { session, incarnation: info.incarnation, if_idle: confirm }
        }
        _ => Close::Hide,
    }
}

/// What the daemon's refusal of a close asks of the window.
pub fn close_refused(error: &CallError) -> CloseRefused {
    let program = error.details.as_ref().and_then(|d| d.program.as_deref().map(str::to_string));
    match program {
        Some(program) if error.reason() == Some(RefusedReason::ProgramRunning) => CloseRefused::Ask { program },
        _ => CloseRefused::Say,
    }
}

/// Where a terminal opens when nothing better is known: the daemon's home,
/// or the root, a folder that surely exists.
pub fn home_or_root(home: Option<&Path>) -> PathBuf {
    home.map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
}

/// The host of `window`'s tab in front (D201); from a window with no
/// terminal in front, the host of its project on view (W13), else this
/// machine.
pub fn front_host(layout: &Layout, window: WindowId) -> u16 {
    match layout.model().selected_session(window) {
        Some(session) => session.host,
        None => space_of(layout, window).map_or(LOCAL, |space| space.host),
    }
}

/// The project `window` shows (W13), if it is sorted into one.
fn space_of(layout: &Layout, window: WindowId) -> Option<&Space> {
    layout.model().window(window)?.space()
}

/// Where a new terminal of `window` opens (S5, D201): on `on`, or on the
/// host of the tab in front; in that tab's live folder when it is on
/// that host, otherwise in the host's home — `home` says each
/// daemon's, as its hello did. With no terminal in front, a window that
/// shows a project opens it in the project's folder on its host, and on
/// another host — or for "Other" — in the home (W13). The folder is not
/// checked: it is on the daemon's machine, and the daemon refuses one that
/// is gone (DM9).
pub fn new_terminal(
    layout: &Layout,
    sessions: &Sessions<Key>,
    window: WindowId,
    on: Option<u16>,
    home: impl Fn(u16) -> Option<PathBuf>,
) -> (u16, PathBuf) {
    if layout.model().selected_session(window).is_none()
        && let Some(space) = space_of(layout, window)
    {
        let host = on.unwrap_or(space.host);
        let folder = space.root.as_ref().filter(|_| host == space.host).map(PathBuf::from);
        return (host, folder.unwrap_or_else(|| home_or_root(home(host).as_deref())));
    }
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

/// What showing a session from the list does (W13): which window, the
/// project it goes to first, and then the tab.
#[derive(Debug, Clone, PartialEq)]
pub struct Reveal {
    pub window: WindowId,
    /// The space the window is switched to first, when it is not on view.
    pub switch: Option<Option<Space>>,
    pub then: Then,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// The tab is there once the window shows the space: selected.
    Select(TabId),
    /// The tab was filed in another space of that window: moved into the
    /// one on view, and selected.
    Move(TabId),
    /// Hidden: a new tab, in the space on view.
    Open,
}

/// `session` shown from the list in window `here` — a click on its row,
/// Enter, `ctrl-1..5`, ⌘P, its notification (S2, W13). `folder` is the
/// space of the folder its row is under, `None` with workspaces off. The
/// window that has its tab — `here` when none does — shows that folder
/// first, and the tab is moved there when it was filed elsewhere: after a
/// click the project on view is the one clicked in, and its head agrees
/// with the row. Never while the person types: only a show re-files a tab.
pub fn reveal(layout: &Layout, session: Key, here: WindowId, folder: Option<Space>) -> Reveal {
    let model = layout.model();
    let tab = model.tab_of(session);
    let window = tab.and_then(|tab| model.find_tab(tab)).map_or(here, |(window, _)| window);
    let Some(folder) = folder else {
        return Reveal { window, switch: None, then: tab.map_or(Then::Open, Then::Select) };
    };
    let on_view = model.window(window).and_then(|w| w.space());
    let switch = (on_view != Some(&folder)).then(|| Some(folder.clone()));
    let then = match tab {
        None => Then::Open,
        Some(tab) => {
            let filed = model.window(window).and_then(|w| w.space_of_tab(tab)).flatten();
            if filed == Some(&folder) { Then::Select(tab) } else { Then::Move(tab) }
        }
    };
    Reveal { window, switch, then }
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
/// `group`'s strip: before its `index`-th tab, past the end, or with
/// `on_line` on the line between the sections. The place in the list is
/// read before anything moves (`Layout::slot`).
pub fn drop_in_strip(
    layout: &Layout,
    sessions: &Sessions<Key>,
    moving: Option<Key>,
    group: GroupId,
    index: usize,
    on_line: bool,
) -> StripDrop {
    let row = moving
        .and_then(|moving| layout.slot(moving, group, index, on_line, sessions))
        .map(|(key, index, pinned)| sessions::Event::Place { key, index, pinned, among: None });
    StripDrop { place: Place::Group { group, index: Some(index) }, row }
}

#[cfg(test)]
mod tests {
    use molf_proto::{ErrorCode, ErrorDetails, Lifecycle, SessionId, SessionInfo, WirePath};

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
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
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

    /// D115, D244: a tab ends its session — asking the daemon to, only if
    /// idle when the person wants a question — unless it is pinned, or its
    /// host is out of reach; the list's tab only closes.
    #[test]
    fn a_closed_tab_ends_its_session_unless_it_lives_on() {
        let (layout, mut sessions, _) = window();
        let one = Key::new(LOCAL, 1);
        assert_eq!(
            close_tab(&layout, &sessions, tab(&layout, one), true),
            Close::Kill { session: one, incarnation: 3, if_idle: true }
        );
        assert_eq!(
            close_tab(&layout, &sessions, tab(&layout, one), false),
            Close::Kill { session: one, incarnation: 3, if_idle: false },
            "no question wanted: whatever runs"
        );
        sessions.apply(Event::Pin(one, true));
        assert_eq!(close_tab(&layout, &sessions, tab(&layout, one), true), Close::Hide, "pinned");
        let far = Key::new(4, 1);
        sessions.apply(Event::Online(4, false));
        assert_eq!(close_tab(&layout, &sessions, tab(&layout, far), true), Close::Hide, "out of reach");
        let mut layout = layout;
        let window = layout.model().windows()[0].id;
        let (list, _) = layout.op(&sessions, |ws| ws.show_list(window, molf_layout::ListEdge::Left).unwrap());
        assert_eq!(close_tab(&layout, &sessions, list, true), Close::Hide, "the list's tab");
    }

    /// D115: only a program named by its refusal is asked about.
    #[test]
    fn a_program_running_is_asked_about() {
        let mut busy = CallError::refused(RefusedReason::ProgramRunning);
        busy.details = Some(ErrorDetails {
            reason: Some(RefusedReason::ProgramRunning),
            program: Some("npm run dev".into()),
            ..ErrorDetails::default()
        });
        assert_eq!(close_refused(&busy), CloseRefused::Ask { program: "npm run dev".into() });
        let unnamed = CallError::refused(RefusedReason::ProgramRunning);
        assert_eq!(close_refused(&unnamed), CloseRefused::Say);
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

    fn project(root: &str) -> Option<Space> {
        Some(Space { host: LOCAL, root: Some(root.into()) })
    }

    /// W13: a window showing a project with no terminal in front opens
    /// one in the project's folder on its host; on another host in that
    /// host's home; "Other" in the home; unsorted as before.
    #[test]
    fn a_new_terminal_in_an_empty_project_opens_in_its_folder() {
        let (mut layout, sessions, window) = window();
        let _ = layout.op(&sessions, |ws| {
            ws.sort_spaces(|_| project("/here"));
            ws.switch_space(window, project("/nothing")).unwrap();
        });
        assert_eq!(new_terminal(&layout, &sessions, window, None, homes), (LOCAL, PathBuf::from("/nothing")));
        assert_eq!(new_terminal(&layout, &sessions, window, Some(4), homes), (4, PathBuf::from("/home/far")));
        let _ = layout.op(&sessions, |ws| ws.switch_space(window, Some(Space { host: 4, root: None })).unwrap());
        assert_eq!(front_host(&layout, window), 4, "the host of the project on view");
        assert_eq!(new_terminal(&layout, &sessions, window, None, homes), (4, PathBuf::from("/home/far")));
        let _ = layout.op(&sessions, |ws| ws.switch_space(window, project("/here")).unwrap());
        assert_eq!(new_terminal(&layout, &sessions, window, None, homes), (4, PathBuf::from("/far/one")), "S5");
    }

    /// W13: showing a session from the list goes to the folder its row is
    /// under, and the tab follows it there when it was filed elsewhere.
    #[test]
    fn reveal_switches_to_the_rows_folder_and_rehomes() {
        let (mut layout, sessions, window) = window();
        let (one, two) = (Key::new(LOCAL, 1), Key::new(LOCAL, 2));
        let _ = layout.op(&sessions, |ws| {
            ws.sort_spaces(|key| if key == one { project("/a") } else { project("/b") });
        });
        // The front tab was host 4's: its project is the one on view.
        assert_eq!(layout.model().window(window).unwrap().space(), project("/b").as_ref());
        let tab_one = tab(&layout, one);
        assert_eq!(
            reveal(&layout, one, window, project("/a")),
            Reveal { window, switch: Some(project("/a")), then: Then::Select(tab_one) },
            "parked in its folder: the window goes there"
        );
        let tab_two = tab(&layout, two);
        assert_eq!(
            reveal(&layout, two, window, project("/c")),
            Reveal { window, switch: Some(project("/c")), then: Then::Move(tab_two) },
            "its row is under another folder now: the tab follows"
        );
        assert_eq!(
            reveal(&layout, two, window, project("/b")),
            Reveal { window, switch: None, then: Then::Select(tab_two) }
        );
        let hidden = Key::new(LOCAL, 9);
        assert_eq!(reveal(&layout, hidden, window, project("/a")).then, Then::Open);
        assert_eq!(reveal(&layout, one, window, None), Reveal { window, switch: None, then: Then::Select(tab_one) });

        // In another window, that window does it.
        let _ = layout.op(&sessions, |ws| ws.move_tab(tab_one, Place::NewWindow { bounds: None }).unwrap());
        let other = layout.model().find_tab(tab_one).unwrap().0;
        assert_eq!(
            reveal(&layout, one, window, project("/a")),
            Reveal { window: other, switch: None, then: Then::Select(tab_one) }
        );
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
        let drop = drop_in_strip(&layout, &sessions, Some(far), group, tabs - 3, false);
        assert_eq!(drop.place, Place::Group { group, index: Some(tabs - 3) });
        assert!(matches!(drop.row, Some(Event::Place { key, index: 0, pinned: false, among: None }) if key == far));
        let drop = drop_in_strip(&layout, &sessions, Some(far), group, tabs - 1, false);
        assert!(drop.row.is_none(), "on itself");
        let one = Key::new(LOCAL, 1);
        let drop = drop_in_strip(&layout, &sessions, Some(one), group, 0, true);
        assert!(matches!(drop.row, Some(Event::Place { key, index: 0, pinned: true, among: None }) if key == one));
        assert!(drop_in_strip(&layout, &sessions, None, group, 0, false).row.is_none(), "nothing of the list");
    }
}
