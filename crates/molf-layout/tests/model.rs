//! The layout model without a window (TS1): named scenarios from the plan's
//! acceptance lists and from the archive's defects, then random sequences of
//! operations against the invariants of W2.

use molf_layout::{
    Axis, Content, Error, ListEdge, Node, Place, SessionId, Side, SplitId, TabId, WindowId, Workspace, Zone, drop_zone,
};

fn s(n: u64) -> SessionId {
    SessionId::new(0, n)
}

/// A workspace whose first window shows sessions `1..=n` in one group.
fn with_tabs(n: u64) -> (Workspace, Vec<TabId>) {
    let mut ws = Workspace::new();
    let group = ws.windows()[0].active_group();
    let tabs = (1..=n).map(|i| ws.open(s(i), Place::Group { group, index: None }).unwrap()).collect();
    ws.check().unwrap();
    (ws, tabs)
}

fn first_window(ws: &Workspace) -> molf_layout::WindowId {
    ws.windows()[0].id
}

#[test]
fn a_new_workspace_is_one_empty_window() {
    let ws = Workspace::new();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1);
    assert!(ws.windows()[0].is_empty());
    assert_eq!(ws.windows()[0].number, 1);
}

#[test]
fn a_session_is_shown_by_one_tab_at_most() {
    let (mut ws, tabs) = with_tabs(1);
    let group = ws.windows()[0].active_group();
    assert_eq!(ws.open(s(1), Place::Group { group, index: None }), Err(Error::AlreadyShown(tabs[0])));
    ws.check().unwrap();
}

/// Acceptance 1 of windowing.md: a tab dropped on the right edge of its
/// group makes a second group; the same tab, not a new one.
#[test]
fn a_tab_dropped_on_the_edge_makes_a_second_group() {
    let (mut ws, tabs) = with_tabs(2);
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    ws.check().unwrap();
    let w = &ws.windows()[0];
    let Node::Split(split) = w.root() else { panic!("a split") };
    assert_eq!(split.axis, Axis::Horizontal);
    assert_eq!(split.children.len(), 2);
    assert_eq!(w.active().tabs()[0].id, tabs[1], "the moved tab is active in the new group");
    assert_ne!(w.active_group(), group);
}

/// D123: a strip follows the order it is given — the list's tab first, the
/// ranked sessions by rank, the unranked ones after them as they were — and
/// the selected tab stays selected; a strip already in order is no change.
#[test]
fn a_strip_follows_the_order_it_is_given() {
    let (mut ws, tabs) = with_tabs(4);
    let w = first_window(&ws);
    let list = ws.show_list(w, ListEdge::Left).unwrap();
    let group = ws.windows()[0].active_group();
    ws.move_tab(list, Place::Group { group, index: Some(2) }).unwrap();
    let strip = |ws: &Workspace| ws.windows()[0].active().tabs().iter().map(|t| t.id).collect::<Vec<_>>();
    ws.select(tabs[1]).unwrap();
    let rank = |session: SessionId| match session.id {
        3 => Some(0),
        1 => Some(1),
        2 => Some(2),
        _ => None,
    };
    ws.follow_order(rank);
    ws.check().unwrap();
    assert_eq!(strip(&ws), vec![list, tabs[2], tabs[0], tabs[1], tabs[3]]);
    assert_eq!(ws.selected_tab(w), Some(tabs[1]));
    let revision = ws.revision();
    ws.follow_order(rank);
    assert_eq!(ws.revision(), revision);
}

#[test]
fn a_lone_tab_to_the_edge_of_its_own_group_changes_nothing() {
    let (mut ws, tabs) = with_tabs(1);
    let before = ws.clone();
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[0], Place::Edge { group, side: Side::Left }).unwrap();
    assert_eq!(ws, before);
}

/// Splitting in three along one axis gives three children of one split, not
/// a split inside a split with crooked thirds.
#[test]
fn splits_of_one_axis_stay_flat() {
    let (mut ws, tabs) = with_tabs(3);
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    let right = ws.windows()[0].active_group();
    ws.move_tab(tabs[2], Place::Edge { group: right, side: Side::Right }).unwrap();
    ws.check().unwrap();
    let Node::Split(split) = ws.windows()[0].root() else { panic!("a split") };
    assert_eq!(split.children.len(), 3);
    let ratios: Vec<f32> = split.children.iter().map(|c| c.ratio).collect();
    assert_eq!(ratios, vec![0.5, 0.25, 0.25]);
}

#[test]
fn an_emptied_group_leaves_and_its_share_goes_to_the_neighbour() {
    let (mut ws, tabs) = with_tabs(3);
    let left = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group: left, side: Side::Right }).unwrap();
    let middle = ws.windows()[0].active_group();
    ws.move_tab(tabs[2], Place::Edge { group: middle, side: Side::Right }).unwrap();
    // [a 0.5 | b 0.25 | c 0.25] → close b: a grows back to 0.75, c stays.
    ws.close_tab(tabs[1]).unwrap();
    ws.check().unwrap();
    let Node::Split(split) = ws.windows()[0].root() else { panic!("a split") };
    let ratios: Vec<f32> = split.children.iter().map(|c| c.ratio).collect();
    assert_eq!(ratios, vec![0.75, 0.25]);
    // The active group was the emptied one's right neighbour, and stays.
    assert_eq!(ws.selected_tab(first_window(&ws)), Some(tabs[2]));
}

#[test]
fn closing_the_active_group_focuses_the_one_that_grew_into_its_place() {
    let (mut ws, tabs) = with_tabs(2);
    let left = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group: left, side: Side::Right }).unwrap();
    ws.close_tab(tabs[1]).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows()[0].active_group(), left);
    assert!(matches!(ws.windows()[0].root(), Node::Group(_)));
}

/// Acceptance 2–3: out of the window and back; the second window closes.
#[test]
fn a_tab_torn_off_and_brought_back() {
    let (mut ws, tabs) = with_tabs(2);
    let home = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::NewWindow { bounds: None }).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 2);
    assert_eq!(ws.windows()[1].number, 2);
    assert_eq!(ws.active_window(), ws.windows()[1].id);
    assert!(ws.windows()[1].list_tab().is_none(), "a torn-off window starts without the list (W8)");

    ws.move_tab(tabs[1], Place::Group { group: home, index: None }).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1, "the emptied window closed");
    assert_eq!(ws.windows()[0].tabs().count(), 2);
}

/// The last tab of the only window carried into a new window: the old window
/// must not survive as "the last one" — it is the window that moved (W4).
#[test]
fn the_last_tab_of_the_only_window_moves_the_window() {
    let (mut ws, tabs) = with_tabs(1);
    ws.move_tab(tabs[0], Place::NewWindow { bounds: None }).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(ws.windows()[0].tabs().next().unwrap().id, tabs[0]);
    assert_eq!(ws.windows()[0].number, 1, "the smallest free number");
}

/// W8: numbers are the smallest free ones, not a counter (F5 in the archive).
#[test]
fn window_numbers_fill_the_smallest_gap() {
    let (mut ws, tabs) = with_tabs(4);
    for tab in &tabs[1..] {
        ws.move_tab(*tab, Place::NewWindow { bounds: None }).unwrap();
    }
    let numbers: Vec<u32> = ws.windows().iter().map(|w| w.number).collect();
    assert_eq!(numbers, vec![1, 2, 3, 4]);
    let second = ws.windows()[1].id;
    ws.close_window(second).unwrap();
    ws.move_tab(tabs[0], Place::NewWindow { bounds: None }).unwrap();
    ws.check().unwrap();
    let mut numbers: Vec<u32> = ws.windows().iter().map(|w| w.number).collect();
    numbers.sort();
    // tabs[0] left window 1, which closed; its move took the free 1 or 2.
    assert_eq!(numbers.len(), 3);
    assert!(numbers.iter().all(|n| (1..=4).contains(n)));
    assert_eq!(numbers.iter().collect::<std::collections::HashSet<_>>().len(), 3);
}

#[test]
fn the_last_window_is_not_closed_by_the_model() {
    let (mut ws, _) = with_tabs(1);
    assert_eq!(ws.close_window(first_window(&ws)), Err(Error::LastWindow));
}

/// Acceptance 8: the last tab of the only window closes — the window stays,
/// empty; closing a window with others alive only hides its tabs.
#[test]
fn hiding_the_last_tab_leaves_an_empty_window() {
    let (mut ws, tabs) = with_tabs(1);
    assert_eq!(ws.close_tab(tabs[0]), Ok(Content::Session(s(1))));
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1);
    assert!(ws.windows()[0].is_empty());
    assert_eq!(ws.tab_of(s(1)), None, "hidden, and free to be shown again");
    let group = ws.windows()[0].active_group();
    ws.open(s(1), Place::Group { group, index: None }).unwrap();
    ws.check().unwrap();
}

#[test]
fn closing_a_window_hides_its_tabs() {
    let (mut ws, tabs) = with_tabs(3);
    ws.move_tab(tabs[2], Place::NewWindow { bounds: None }).unwrap();
    let second = ws.windows()[1].id;
    assert_eq!(ws.close_window(second), Ok(vec![s(3)]));
    ws.check().unwrap();
    assert_eq!(ws.active_window(), first_window(&ws));
}

/// Acceptance 6: next/previous round the group, `alt-3`; moving the tab is the
/// list's business (D123), tested with the window.
#[test]
fn keyboard_walks_and_moves_tabs() {
    let (mut ws, tabs) = with_tabs(4);
    let w = first_window(&ws);
    assert_eq!(ws.selected_tab(w), Some(tabs[3]));
    ws.cycle(w, 1).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[0]), "next wraps round");
    ws.cycle(w, -1).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[3]));
    ws.activate_nth(w, 3).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[2]));
    ws.activate_nth(w, 7).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[2]), "past the end does nothing");
    ws.activate_nth(w, 0).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[2]), "nor does zero");
    ws.activate_nth(w, 9).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[3]), "nine is the last tab");
    ws.check().unwrap();
}

/// A new tab opens after the selected one, and hiding the selected tab
/// selects the one that slides into its place.
#[test]
fn opening_and_hiding_keep_the_selection_where_the_eye_is() {
    let (mut ws, tabs) = with_tabs(3);
    let w = first_window(&ws);
    ws.select(tabs[0]).unwrap();
    let group = ws.windows()[0].active_group();
    let new = ws.open(s(9), Place::Group { group, index: None }).unwrap();
    let order: Vec<TabId> = ws.windows()[0].active().tabs().iter().map(|t| t.id).collect();
    assert_eq!(order, vec![tabs[0], new, tabs[1], tabs[2]]);
    ws.close_tab(new).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[1]));
    ws.select(tabs[2]).unwrap();
    ws.close_tab(tabs[2]).unwrap();
    assert_eq!(ws.selected_tab(w), Some(tabs[1]), "the left one at the end");
    ws.check().unwrap();
}

/// Activation does not reorder (archive: activating moved the tab to the end).
#[test]
fn selecting_keeps_the_order() {
    let (mut ws, tabs) = with_tabs(3);
    ws.select(tabs[0]).unwrap();
    let order: Vec<TabId> = ws.windows()[0].active().tabs().iter().map(|t| t.id).collect();
    assert_eq!(order, tabs);
}

#[test]
fn reordering_by_drop_index() {
    let (mut ws, tabs) = with_tabs(4);
    let group = ws.windows()[0].active_group();
    // Drop tab 0 into the gap before tab 3 (index 3 in the strip as it was).
    ws.move_tab(tabs[0], Place::Group { group, index: Some(3) }).unwrap();
    let order: Vec<TabId> = ws.windows()[0].active().tabs().iter().map(|t| t.id).collect();
    assert_eq!(order, vec![tabs[1], tabs[2], tabs[0], tabs[3]]);
    // Dropping on the gap right before itself leaves it in place.
    ws.move_tab(tabs[0], Place::Group { group, index: Some(2) }).unwrap();
    let again: Vec<TabId> = ws.windows()[0].active().tabs().iter().map(|t| t.id).collect();
    assert_eq!(again, order);
    ws.move_tab(tabs[3], Place::Group { group, index: Some(0) }).unwrap();
    let last: Vec<TabId> = ws.windows()[0].active().tabs().iter().map(|t| t.id).collect();
    assert_eq!(last, vec![tabs[3], tabs[1], tabs[2], tabs[0]]);
    ws.check().unwrap();
}

/// Acceptance 7: three groups `[[a / b] | c]`; right from the bottom-left
/// goes to `c`, which tree order alone would not say.
#[test]
fn focus_follows_geometry() {
    let (mut ws, tabs) = with_tabs(3);
    let w = first_window(&ws);
    let a = ws.windows()[0].active_group();
    ws.move_tab(tabs[2], Place::Edge { group: a, side: Side::Right }).unwrap();
    let c = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group: a, side: Side::Down }).unwrap();
    let b = ws.windows()[0].active_group();
    ws.check().unwrap();
    assert_eq!(ws.windows()[0].active_group(), b);
    ws.focus(w, Side::Right).unwrap();
    assert_eq!(ws.windows()[0].active_group(), c);
    ws.focus(w, Side::Left).unwrap();
    // From the tall right group, left goes to whichever is nearer its centre
    // across the axis; both touch it, so the tie-break is deterministic.
    assert!([a, b].contains(&ws.windows()[0].active_group()));
    ws.focus_group(b).unwrap();
    ws.focus(w, Side::Up).unwrap();
    assert_eq!(ws.windows()[0].active_group(), a);
    ws.focus(w, Side::Up).unwrap();
    assert_eq!(ws.windows()[0].active_group(), a, "nothing above: stays");
}

/// Acceptance 5, first half: `MoveTabToPane` with no neighbour splits.
#[test]
fn moving_to_a_pane_that_is_not_there_splits() {
    let (mut ws, tabs) = with_tabs(2);
    let w = first_window(&ws);
    ws.move_to_pane(w, Side::Right).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows()[0].groups().count(), 2);
    assert_eq!(ws.selected_tab(w), Some(tabs[1]));
    // Now there is a neighbour to the left: the tab goes back into it.
    ws.move_to_pane(w, Side::Left).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows()[0].groups().count(), 1);
}

/// `DetachTab` in a window of one tab takes it back where it came from (W11).
#[test]
fn detach_twice_is_a_round_trip() {
    let (mut ws, tabs) = with_tabs(2);
    let w = first_window(&ws);
    let home = ws.windows()[0].active_group();
    ws.detach(w, None).unwrap();
    let torn = ws.find_tab(tabs[1]).unwrap().0;
    assert_ne!(torn, w);
    ws.detach(torn, None).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(ws.find_tab(tabs[1]), Some((w, home)));
    // A window whose only tab has no origin keeps it.
    let (mut lone, _) = with_tabs(1);
    let before = lone.clone();
    let w = first_window(&lone);
    lone.detach(w, None).unwrap();
    assert_eq!(lone, before);
}

/// The session list is not a tab `DetachTab` counts: the only terminal of
/// `[terminal | list]` stays where it is, rather than carry the list into a
/// new window and close the old one — the same window under a new id.
#[test]
fn detach_counts_terminals_not_the_list() {
    let (mut ws, tabs) = with_tabs(1);
    let w = first_window(&ws);
    ws.show_list(w, ListEdge::Left).unwrap();
    ws.select(tabs[0]).unwrap();
    let before = ws.clone();
    ws.detach(w, None).unwrap();
    assert_eq!(ws, before, "nothing to detach from");

    // With a second terminal the selected one leaves, the list stays.
    let group = ws.find_tab(tabs[0]).unwrap().1;
    let second = ws.open(s(2), Place::Group { group, index: None }).unwrap();
    ws.detach(w, None).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 2);
    assert_ne!(ws.find_tab(second).unwrap().0, w);
    assert!(ws.window(w).unwrap().list_tab().is_some());

    // The list itself leaves a window that keeps a terminal, and not one
    // that has nothing else.
    let list = ws.window(w).unwrap().list_tab().unwrap();
    ws.select(list).unwrap();
    ws.detach(w, None).unwrap();
    ws.check().unwrap();
    let list_window = ws.find_tab(list).unwrap().0;
    assert_ne!(list_window, w);
    let before = ws.clone();
    ws.detach(list_window, None).unwrap();
    assert_eq!(ws, before);
}

/// The arrow of a window with one terminal brings the terminal back even
/// with the list selected — where `DetachTab` takes the list out.
#[test]
fn reattach_brings_the_terminal_back_whatever_is_selected() {
    let (mut ws, tabs) = with_tabs(2);
    let w = first_window(&ws);
    let home = ws.windows()[0].active_group();
    ws.detach(w, None).unwrap();
    let torn = ws.find_tab(tabs[1]).unwrap().0;
    ws.show_list(torn, ListEdge::Left).unwrap();
    let list = ws.window(torn).unwrap().list_tab().unwrap();
    ws.select(list).unwrap();
    ws.reattach(torn).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.find_tab(tabs[1]), Some((w, home)));
}

#[test]
fn moving_to_another_window_lands_in_its_active_group() {
    let (mut ws, tabs) = with_tabs(3);
    ws.move_tab(tabs[2], Place::NewWindow { bounds: None }).unwrap();
    let second = ws.windows()[1].id;
    ws.move_tab(tabs[0], Place::Window(second)).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.find_tab(tabs[0]).unwrap().0, second);
    assert_eq!(ws.windows()[1].tabs().count(), 2);
}

/// The archive lost a tab to a move whose source removal failed: here a move
/// to a place that does not exist changes nothing.
#[test]
fn a_move_to_nowhere_changes_nothing() {
    let (mut ws, tabs) = with_tabs(2);
    let before = ws.clone();
    assert!(ws.move_tab(tabs[0], Place::Group { group: molf_layout::GroupId(999), index: None }).is_err());
    assert!(ws.move_tab(tabs[0], Place::Window(molf_layout::WindowId(999))).is_err());
    assert!(ws.move_tab(TabId(999), Place::NewWindow { bounds: None }).is_err());
    assert_eq!(ws, before);
}

#[test]
fn a_session_that_ends_takes_its_tab() {
    let (mut ws, tabs) = with_tabs(2);
    ws.move_tab(tabs[1], Place::NewWindow { bounds: None }).unwrap();
    assert_eq!(ws.remove_session(s(2)), Some(tabs[1]));
    assert_eq!(ws.remove_session(s(2)), None, "twice is harmless");
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1);
}

#[test]
fn resizing_keeps_both_sides_above_the_minimum() {
    let (mut ws, tabs) = with_tabs(2);
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Down }).unwrap();
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    let id = split.id;
    ws.resize(id, 0, 0.9, 0.1).unwrap();
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    assert!((split.children[0].ratio - 0.9).abs() < 1e-6);
    ws.resize(id, 0, -5.0, 0.1).unwrap();
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    assert!((split.children[0].ratio - 0.1).abs() < 1e-6);
    ws.resize(id, 0, f32::NAN, 0.1).unwrap();
    ws.check().unwrap();
}

#[test]
fn drop_zones_are_the_outer_quarters() {
    assert_eq!(drop_zone(400.0, 200.0, 200.0, 100.0), Zone::Center);
    assert_eq!(drop_zone(400.0, 200.0, 390.0, 100.0), Zone::Edge(Side::Right));
    assert_eq!(drop_zone(400.0, 200.0, 20.0, 100.0), Zone::Edge(Side::Left));
    assert_eq!(drop_zone(400.0, 200.0, 200.0, 10.0), Zone::Edge(Side::Up));
    assert_eq!(drop_zone(400.0, 200.0, 200.0, 190.0), Zone::Edge(Side::Down));
    // A corner goes to the nearer side, as a share of the size.
    assert_eq!(drop_zone(400.0, 200.0, 395.0, 40.0), Zone::Edge(Side::Right));
    assert_eq!(drop_zone(400.0, 200.0, 360.0, 2.0), Zone::Edge(Side::Up));
    assert_eq!(drop_zone(0.0, 0.0, 0.0, 0.0), Zone::Center);
}

/// W12: sessions the daemon no longer has fall out of the restored layout,
/// and ids stay unique after it.
#[test]
fn restore_drops_the_dead_and_keeps_ids_unique() {
    let (mut ws, tabs) = with_tabs(3);
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    ws.move_tab(tabs[2], Place::NewWindow { bounds: None }).unwrap();
    let json = serde_json::to_string(&ws).unwrap();
    let back: Workspace = serde_json::from_str(&json).unwrap();
    assert_eq!(
        serde_json::to_value(&back).unwrap(),
        serde_json::to_value(&ws).unwrap(),
        "a round trip through the file changes nothing"
    );

    let mut restored = back.restore(|session| session != s(2) && session != s(3));
    assert_eq!(restored.windows().len(), 1);
    assert_eq!(restored.sessions(), vec![s(1)]);
    let group = restored.windows()[0].active_group();
    let fresh = restored.open(s(7), Place::Group { group, index: None }).unwrap();
    assert!(!tabs.contains(&fresh));
    restored.check().unwrap();
}

#[test]
fn a_broken_file_is_refused() {
    let (ws, _) = with_tabs(2);
    let mut value = serde_json::to_value(&ws).unwrap();
    // Two windows with the same number.
    let window = value["windows"][0].clone();
    let mut copy = window.clone();
    copy["id"] = serde_json::json!(500);
    value["windows"].as_array_mut().unwrap().push(copy);
    assert!(serde_json::from_value::<Workspace>(value).is_err());
}

/// What `check` refuses cannot come in through the file either: a list
/// width that is not a share, or bounds with no size, would flow into the
/// ratios and the window's placement.
#[test]
fn a_file_is_held_to_every_invariant() {
    let (ws, _) = with_tabs(2);
    let good = serde_json::to_value(&ws).unwrap();
    let broken = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut value = good.clone();
        edit(&mut value);
        serde_json::from_value::<Workspace>(value).err().map(|e| e.to_string())
    };
    assert!(broken(&|_| {}).is_none());
    for share in [serde_json::json!(0.0), serde_json::json!(1.5), serde_json::json!(-0.2)] {
        assert!(broken(&|v| v["windows"][0]["list_share"] = share.clone()).is_some(), "{share}");
    }
    let no_size = serde_json::json!({ "x": 0.0, "y": 0.0, "width": 0.0, "height": 300.0 });
    assert!(broken(&|v| v["windows"][0]["bounds"] = no_size.clone()).is_some());
    // An active window that is not there.
    assert!(broken(&|v| v["active_window"] = serde_json::json!(999)).is_some());

    // A counter behind the ids is mended, not refused.
    let mut value = good.clone();
    value["next_id"] = serde_json::json!(1);
    let mended: Workspace = serde_json::from_value(value).unwrap();
    mended.check().unwrap();
}

#[test]
fn bounds_with_no_size_are_not_kept() {
    let (mut ws, tabs) = with_tabs(2);
    let w = first_window(&ws);
    let good = molf_layout::Bounds { x: 10.0, y: 20.0, width: 800.0, height: 600.0 };
    ws.set_bounds(w, good).unwrap();
    ws.set_bounds(w, molf_layout::Bounds { width: f32::NAN, ..good }).unwrap();
    ws.set_bounds(w, molf_layout::Bounds { height: 0.0, ..good }).unwrap();
    assert_eq!(ws.windows()[0].bounds, Some(good));
    ws.move_tab(tabs[1], Place::NewWindow { bounds: Some(molf_layout::Bounds { width: -1.0, ..good }) }).unwrap();
    assert_eq!(ws.windows()[1].bounds, None);
    ws.check().unwrap();
}

/// The revision moves with the layout and not with news from the desktop: a
/// window re-runs its focus pass on it, and a pass on nothing steals the
/// keyboard from a dialog.
#[test]
fn the_revision_moves_only_when_the_layout_does() {
    let (mut ws, tabs) = with_tabs(2);
    let w = first_window(&ws);
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    ws.move_tab(tabs[0], Place::NewWindow { bounds: None }).unwrap();
    let other = ws.find_tab(tabs[0]).unwrap().0;

    let still = |ws: &mut Workspace, what: &str, f: &dyn Fn(&mut Workspace)| {
        let before = ws.revision();
        f(ws);
        assert_eq!(ws.revision(), before, "{what}");
    };
    still(&mut ws, "bounds", &|ws| {
        ws.set_bounds(w, molf_layout::Bounds { x: 1.0, y: 2.0, width: 300.0, height: 200.0 }).unwrap()
    });
    still(&mut ws, "the active window", &|ws| ws.set_active_window(other).unwrap());
    still(&mut ws, "a session with no tab", &|ws| assert_eq!(ws.remove_session(s(99)), None));
    still(&mut ws, "the selected tab again", &|ws| ws.select(tabs[1]).unwrap());
    still(&mut ws, "a move to nowhere", &|ws| {
        assert!(ws.move_tab(tabs[1], Place::Window(molf_layout::WindowId(999))).is_err())
    });
    still(&mut ws, "no neighbour above", &|ws| ws.focus(w, Side::Up).unwrap());
    still(&mut ws, "tab zero", &|ws| ws.activate_nth(w, 0).unwrap());

    let before = ws.revision();
    ws.close_tab(tabs[1]).unwrap();
    assert!(ws.revision() > before, "a tab hidden is a change");
}

// ── What the window asks of the model ─────────────────────────────────

#[test]
fn a_border_is_put_where_the_pointer_is() {
    let (mut ws, tabs) = with_tabs(3);
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    let right = ws.windows()[0].active_group();
    ws.move_tab(tabs[2], Place::Edge { group: right, side: Side::Right }).unwrap();
    let ratios = |ws: &Workspace| {
        let Node::Split(split) = ws.windows()[0].root() else { panic!() };
        (split.id, split.children.iter().map(|c| c.ratio).collect::<Vec<_>>())
    };
    let (id, _) = ratios(&ws);
    // [0.5 | 0.25 | 0.25]: the second border to 0.9 of the width.
    ws.set_boundary(id, 1, 0.9, 0.05).unwrap();
    let (_, r) = ratios(&ws);
    assert!((r[0] - 0.5).abs() < 1e-5 && (r[1] - 0.4).abs() < 1e-5 && (r[2] - 0.1).abs() < 1e-5, "{r:?}");
    // Past the far edge it stops at the minimum.
    ws.set_boundary(id, 0, 2.0, 0.05).unwrap();
    let (_, r) = ratios(&ws);
    assert!((r[1] - 0.05).abs() < 1e-5, "{r:?}");
    assert!(r.iter().all(|r| *r > 0.0));
    ws.check().unwrap();
}

#[test]
fn the_list_toggles() {
    let (mut ws, _) = with_tabs(1);
    let w = first_window(&ws);
    ws.toggle_list(w, ListEdge::Right).unwrap();
    let list = ws.window(w).unwrap().list_tab().expect("shown");
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    assert!(matches!(&split.children[1].node, Node::Group(g) if g.tabs()[0].id == list), "at the right edge");
    ws.toggle_list(w, ListEdge::Right).unwrap();
    assert!(ws.window(w).unwrap().list_tab().is_none());
    ws.check().unwrap();
}

#[test]
fn where_a_session_is_as_a_window_sees_it() {
    use molf_layout::Whereabouts;
    let (mut ws, tabs) = with_tabs(3);
    let first = first_window(&ws);
    ws.move_tab(tabs[2], Place::NewWindow { bounds: None }).unwrap();
    let second = ws.find_tab(tabs[2]).unwrap().0;
    ws.close_tab(tabs[0]).unwrap();
    ws.select(tabs[1]).unwrap();
    assert_eq!(ws.whereabouts(s(1), first), Whereabouts::Hidden);
    assert_eq!(ws.whereabouts(s(2), first), Whereabouts::Here { selected: true });
    assert_eq!(ws.whereabouts(s(3), first), Whereabouts::Elsewhere { number: 2 });
    assert_eq!(ws.whereabouts(s(2), second), Whereabouts::Elsewhere { number: 1 });
    assert_eq!(ws.window_of(s(3)), Some(second));
    assert_eq!(ws.window_numbered(2).map(|w| w.id), Some(second));
    assert!(ws.window_numbered(3).is_none());

    // The one looked at last there, from the sessions newest first.
    assert_eq!(ws.first_shown_in(first, [s(3), s(1), s(2)]), Some(tabs[1]));
    assert_eq!(ws.first_shown_in(first, [s(3), s(1)]), None);

    // In front: the selected session of the active window only.
    assert_eq!(ws.front_session(), Some(s(2)));
    ws.set_active_window(second).unwrap();
    assert_eq!(ws.front_session(), Some(s(3)));
    assert_eq!(ws.selected_session(first), Some(s(2)));
    ws.show_list(first, ListEdge::Left).map(|list| ws.select(list)).unwrap().unwrap();
    assert_eq!(ws.selected_session(first), None, "the list is no session");
    assert_eq!(ws.whereabouts(s(2), first), Whereabouts::Here { selected: false });
}

#[test]
fn a_place_that_went_away_becomes_the_active_window() {
    let (mut ws, tabs) = with_tabs(2);
    let group = ws.windows()[0].active_group();
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    let right = ws.windows()[0].active_group();
    let edge = Place::Edge { group: right, side: Side::Down };
    assert_eq!(ws.still_valid(edge), edge);
    ws.close_tab(tabs[1]).unwrap();
    assert_eq!(ws.still_valid(edge), Place::Window(ws.active_window()));
    let new = Place::NewWindow { bounds: None };
    assert_eq!(ws.still_valid(new), new);
}

// ── Random sequences ────────────────────────────────────────────────────

/// A small seeded generator: a failing seed reproduces without a crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len())])
    }
}

fn random_place(ws: &Workspace, rng: &mut Rng) -> Place {
    let groups: Vec<_> = ws.windows().iter().flat_map(|w| w.groups().map(|g| g.id)).collect();
    let windows: Vec<_> = ws.windows().iter().map(|w| w.id).collect();
    let group = rng.pick(&groups).expect("a window has a group");
    match rng.below(4) {
        0 => Place::Group { group, index: (rng.below(2) == 0).then(|| rng.below(6)) },
        1 => Place::Edge { group, side: Side::ALL[rng.below(4)] },
        2 => Place::NewWindow { bounds: None },
        _ => Place::Window(rng.pick(&windows).expect("a window")),
    }
}

/// One operation of a random sequence, decided before it runs: a sequence
/// that fails is printed whole, including the operation that panicked.
#[derive(Clone, Copy, Debug)]
enum Op {
    Open(SessionId, Place),
    /// Maybe a session that is shown already: refused then.
    Reopen(SessionId, Place),
    Move(TabId, Place),
    Close(TabId),
    Exit(SessionId),
    Cycle(WindowId, isize),
    Focus(WindowId, Side),
    ToPane(WindowId, Side),
    Detach(WindowId),
    CloseWindow(WindowId),
    Resize {
        split: SplitId,
        boundary: usize,
        delta: f32,
    },
    ShowList(WindowId, ListEdge),
    HideList(WindowId),
    /// A space of a pool of three and the unsorted one (W13).
    Switch(WindowId, Option<u16>),
    OpenIn(SessionId, WindowId, Option<u16>),
    /// Sort by a mapping of the sessions seeded with this; some unknown.
    Sort(u64),
    Merge,
    Nothing,
}

/// A space of the random sequences' pool: `None`, the unsorted one.
fn pool(n: Option<u16>) -> Option<molf_layout::Space> {
    n.map(|n| molf_layout::Space { host: n % 2, root: (n > 0).then(|| format!("/p{n}")) })
}

fn random_op(ws: &Workspace, rng: &mut Rng, next_session: &mut u64) -> Op {
    let tabs: Vec<TabId> = ws.windows().iter().flat_map(|w| w.all_tabs().map(|t| t.id)).collect();
    let windows: Vec<_> = ws.windows().iter().map(|w| w.id).collect();
    let window = rng.pick(&windows).unwrap();
    let side = Side::ALL[rng.below(4)];
    let delta = if rng.below(2) == 0 { 1 } else { -1 };
    let pick = |rng: &mut Rng| (rng.below(4) > 0).then(|| rng.below(3) as u16);
    match rng.below(23) {
        18 | 19 => Op::Switch(window, pick(rng)),
        20 => {
            *next_session += 1;
            Op::OpenIn(s(*next_session), window, pick(rng))
        }
        21 => Op::Sort(rng.next()),
        22 => {
            if rng.below(4) == 0 {
                Op::Merge
            } else {
                Op::Nothing
            }
        }
        16 => Op::ShowList(window, if rng.below(2) == 0 { ListEdge::Left } else { ListEdge::Right }),
        17 => Op::HideList(window),
        0..=2 => {
            *next_session += 1;
            Op::Open(s(*next_session), random_place(ws, rng))
        }
        3 => Op::Reopen(s(rng.below(*next_session as usize + 1) as u64), random_place(ws, rng)),
        4..=6 => rng.pick(&tabs).map_or(Op::Nothing, |tab| Op::Move(tab, random_place(ws, rng))),
        7 => rng.pick(&tabs).map_or(Op::Nothing, Op::Close),
        8 => Op::Exit(s(rng.below(*next_session as usize + 1) as u64)),
        9 | 10 => Op::Cycle(window, delta),
        11 => Op::Focus(window, side),
        12 => Op::ToPane(window, side),
        13 => Op::Detach(window),
        14 => Op::CloseWindow(window),
        _ => {
            let splits: Vec<_> = ws
                .windows()
                .iter()
                .flat_map(|w| {
                    let mut out = Vec::new();
                    collect_splits(w.root(), &mut out);
                    out
                })
                .collect();
            match rng.pick(&splits) {
                Some((split, n)) => {
                    let boundary = rng.below(n - 1);
                    let delta = (rng.below(200) as f32 - 100.0) / 100.0;
                    Op::Resize { split, boundary, delta }
                }
                None => Op::Nothing,
            }
        }
    }
}

/// The smallest share `resize` leaves a side with, as it is asked for here.
const MIN_SHARE: f32 = 0.05;

/// Run `op`, checking what it promises beyond the invariants; the result, for
/// the log.
fn run(ws: &mut Workspace, op: Op) -> String {
    match op {
        Op::Open(session, place) => format!("{:?}", ws.open(session, place)),
        Op::Reopen(session, place) => {
            let shown = ws.tab_of(session);
            let r = ws.open(session, place);
            if let Some(tab) = shown {
                assert_eq!(r, Err(Error::AlreadyShown(tab)), "a shown session is refused");
            }
            format!("{r:?}")
        }
        Op::Move(tab, place) => {
            let list = ws.tab(tab).is_some_and(|t| t.is_list());
            let r = ws.move_tab(tab, place);
            assert!(r.is_ok() || list && matches!(r, Err(Error::AlreadyShown(_))), "{r:?}");
            assert!(ws.find_tab(tab).is_some(), "a moved tab is somewhere");
            format!("{r:?}")
        }
        Op::Close(tab) => format!("{:?}", ws.close_tab(tab)),
        Op::Exit(session) => format!("{:?}", ws.remove_session(session)),
        Op::Cycle(window, delta) => format!("{:?}", ws.cycle(window, delta)),
        Op::Focus(window, side) => format!("{:?}", ws.focus(window, side)),
        Op::ToPane(window, side) => format!("{:?}", ws.move_to_pane(window, side)),
        Op::Detach(window) => format!("{:?}", ws.detach(window, None)),
        Op::CloseWindow(window) => {
            let last = ws.windows().len() == 1;
            let r = ws.close_window(window);
            assert_eq!(r.is_err(), last, "only the last window is refused");
            format!("{r:?}")
        }
        Op::Resize { split, boundary, delta } => {
            let shares = |ws: &Workspace| {
                let s = ws.windows().iter().find_map(|w| w.root().split(split)).expect("picked from the tree");
                (s.children[boundary].ratio, s.children[boundary + 1].ratio)
            };
            let (a, b) = shares(ws);
            let r = ws.resize(split, boundary, delta, MIN_SHARE);
            let (a2, b2) = shares(ws);
            // Neither side goes below the minimum, or below half of the two
            // when they are narrower than two minimums together.
            let floor = MIN_SHARE.min((a + b) / 2.0) - 1e-5;
            assert!(a2 > 0.0 && b2 > 0.0 && a2 >= floor && b2 >= floor, "{a} {b} → {a2} {b2}");
            assert!((a + b - a2 - b2).abs() < 1e-5, "the two keep their sum");
            format!("{r:?}")
        }
        Op::ShowList(window, edge) => format!("{:?}", ws.show_list(window, edge)),
        Op::HideList(window) => format!("{:?}", ws.hide_list(window)),
        Op::Switch(window, to) => {
            let r = ws.switch_space(window, pool(to));
            assert!(r.is_ok(), "{r:?}");
            assert_eq!(ws.window(window).unwrap().space(), pool(to).as_ref());
            assert_eq!(ws.active_window(), window);
            format!("{r:?}")
        }
        Op::OpenIn(session, window, to) => {
            let active = ws.active_window();
            let on_view = ws.window(window).unwrap().space().cloned();
            let r = ws.open_in(session, window, pool(to));
            if on_view != pool(to) {
                assert_eq!(ws.active_window(), active, "quietly");
            }
            format!("{r:?}")
        }
        Op::Sort(seed) => {
            let sessions = ws.sessions();
            ws.sort_spaces(|session| {
                let n = (session.id ^ seed) % 5;
                (n < 4).then_some(n as u16).and_then(|n| pool(Some(n % 3)))
            });
            assert_eq!(ws.sessions().len(), sessions.len(), "sorting loses no tab");
            String::new()
        }
        Op::Merge => {
            ws.merge_spaces();
            assert!(ws.windows().iter().all(|w| w.space().is_none() && w.parked().is_empty()));
            String::new()
        }
        Op::Nothing => String::new(),
    }
}

fn collect_splits(node: &Node, out: &mut Vec<(SplitId, usize)>) {
    if let Node::Split(s) = node {
        out.push((s.id, s.children.len()));
        s.children.iter().for_each(|c| collect_splits(&c.node, out));
    }
}

/// One seed's sequence; every operation is written to `log` before it runs.
fn random_sequence(seed: u64, log: &mut Vec<String>) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut ws = Workspace::new();
    let mut next_session = 0;
    for _ in 0..300 {
        let op = random_op(&ws, &mut rng, &mut next_session);
        log.push(format!("{op:?}"));
        let before = ws.clone();
        let result = run(&mut ws, op);
        log.last_mut().expect("just pushed").push_str(&format!(" → {result}"));
        if let Err(broken) = ws.check() {
            panic!("{broken}\n{ws:#?}");
        }
        if ws.revision() == before.revision() {
            assert_eq!(ws.windows(), before.windows(), "a change the revision did not count");
        }
    }
    // Whatever the sequence, the file round trip is exact and restorable.
    let json = serde_json::to_string(&ws).unwrap();
    let back: Workspace = serde_json::from_str(&json).unwrap();
    assert_eq!(back, ws, "the file round trip is exact");
    let sessions = ws.sessions();
    back.restore(|s| sessions.contains(&s)).check().unwrap();
}

#[test]
fn random_sequences_keep_the_invariants() {
    for seed in 1..=400u64 {
        let mut log = Vec::new();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| random_sequence(seed, &mut log)));
        if let Err(panic) = outcome {
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            panic!("seed {seed}: {message}\nthe whole sequence:\n  {}", log.join("\n  "));
        }
    }
}

// ── The session list as a tab (D84) ───────────────────────────────────

#[test]
fn the_list_takes_an_edge_as_wide_as_it_was_and_a_window_has_one() {
    let (mut ws, _) = with_tabs(2);
    let w = first_window(&ws);
    let active = ws.windows()[0].active_group();
    let list = ws.show_list(w, ListEdge::Left).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows()[0].active_group(), active, "showing the list does not move the keyboard");
    assert_eq!(ws.show_list(w, ListEdge::Right), Ok(list), "shown already: the same tab");
    let Node::Split(split) = ws.windows()[0].root() else { panic!("the list stands beside the layout") };
    assert_eq!(split.axis, Axis::Horizontal);
    assert!((split.children[0].ratio - molf_layout::LIST_SHARE).abs() < 1e-4);

    // Widened, hidden and shown again: as wide as it was.
    ws.resize(split.id, 0, 0.1, 0.05).unwrap();
    ws.close_tab(list).unwrap();
    ws.check().unwrap();
    assert!(ws.windows()[0].list_tab().is_none());
    ws.show_list(w, ListEdge::Left).unwrap();
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    assert!((split.children[0].ratio - (molf_layout::LIST_SHARE + 0.1)).abs() < 1e-3);
}

#[test]
fn a_terminal_opened_here_goes_beside_a_group_of_only_the_list() {
    let mut ws = Workspace::new();
    let w = first_window(&ws);
    let list = ws.show_list(w, ListEdge::Left).unwrap();
    assert_eq!(ws.windows().len(), 1, "an empty window: the list fills it");
    let tab = ws.open(s(1), Place::Window(w)).unwrap();
    ws.check().unwrap();
    let (_, list_group) = ws.find_tab(list).unwrap();
    let (_, tab_group) = ws.find_tab(tab).unwrap();
    assert_ne!(list_group, tab_group);
    // Dropped on the list's group, a tab joins it: the user asked for that.
    ws.move_tab(tab, Place::Group { group: list_group, index: None }).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.find_tab(tab).unwrap().1, list_group);
}

#[test]
fn the_list_goes_where_a_tab_goes_and_a_window_goes_with_its_last_terminal() {
    let (mut ws, tabs) = with_tabs(2);
    let w = first_window(&ws);
    let list = ws.show_list(w, ListEdge::Left).unwrap();
    // The list in a window of its own; the terminals stay.
    ws.move_tab(list, Place::NewWindow { bounds: None }).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 2);
    let list_window = ws.find_tab(list).unwrap().0;
    // Another list cannot join it there: one per window.
    let second = ws.show_list(w, ListEdge::Left).unwrap();
    assert_eq!(ws.move_tab(second, Place::Window(list_window)), Err(Error::AlreadyShown(list)));
    // The first window loses its last terminal: it closes, list and all
    // (W25 in the archive); the window made for the list alone stays.
    for tab in tabs {
        ws.move_tab(tab, Place::Window(list_window)).unwrap();
    }
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(ws.windows()[0].id, list_window);
    // The file keeps what each tab shows.
    let back: Workspace = serde_json::from_str(&serde_json::to_string(&ws).unwrap()).unwrap();
    assert_eq!(back, ws);
}

#[test]
fn the_first_terminal_beside_a_lone_list_leaves_it_its_width() {
    let mut ws = Workspace::new();
    let w = first_window(&ws);
    ws.show_list(w, ListEdge::Left).unwrap();
    ws.open(s(1), Place::Window(w)).unwrap();
    ws.check().unwrap();
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    assert!((split.children[0].ratio - molf_layout::LIST_SHARE).abs() < 1e-4);
}

#[test]
fn a_lone_terminal_goes_back_where_it_came_from_or_to_the_oldest_window() {
    let (mut ws, tabs) = with_tabs(3);
    let first = first_window(&ws);
    let home = ws.windows()[0].active_group();
    ws.select(tabs[2]).unwrap();
    ws.detach(first, None).unwrap();
    let torn = ws.find_tab(tabs[2]).unwrap().0;
    assert_eq!(ws.reattach_target(torn), Some(Place::Group { group: home, index: None }));
    assert_eq!(ws.reattach_target(first), None, "two terminals: nothing to put back");
    ws.detach(torn, None).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1, "put back, the torn window closed");
    assert_eq!(ws.find_tab(tabs[2]).unwrap().1, home);

    // Read back from disk the origin is gone: the oldest other window takes it.
    ws.select(tabs[1]).unwrap();
    ws.detach(first, None).unwrap();
    let mut back: Workspace = serde_json::from_str(&serde_json::to_string(&ws).unwrap()).unwrap();
    let torn = back.find_tab(tabs[1]).unwrap().0;
    assert_eq!(back.reattach_target(torn), Some(Place::Window(first)));
    back.detach(torn, None).unwrap();
    back.check().unwrap();
    assert_eq!(back.windows().len(), 1);
}

#[test]
fn a_window_carried_away_by_its_only_terminal_takes_its_list() {
    let (mut ws, tabs) = with_tabs(1);
    let first = first_window(&ws);
    let list = ws.show_list(first, ListEdge::Right).unwrap();
    ws.move_tab(tabs[0], Place::NewWindow { bounds: None }).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.windows().len(), 1, "the window moved");
    let w = &ws.windows()[0];
    assert_ne!(w.id, first);
    assert_eq!(w.list_tab(), Some(list), "and its list went along");
    let Node::Split(split) = w.root() else { panic!() };
    assert!(matches!(&split.children[1].node, Node::Group(g) if g.only_list()), "on the side it stood");
}

/// A layout written by a run that numbered the hosts otherwise comes
/// back under this run's numbers; a host this run does not have loses
/// its tabs (spec/remote.md RM9).
#[test]
fn sessions_are_renumbered_by_host() {
    let (mut ws, _) = with_tabs(2);
    let group = ws.windows()[0].active_group();
    ws.open(SessionId::new(7, 1), Place::Group { group, index: None }).unwrap();
    ws.open(SessionId::new(9, 1), Place::Group { group, index: None }).unwrap();
    ws.renumber_sessions(|s| match s.host {
        0 => Some(s),
        7 => Some(SessionId::new(2, s.id)),
        _ => None,
    });
    ws.check().unwrap();
    let mut sessions = ws.sessions();
    sessions.sort();
    assert_eq!(sessions, vec![s(1), s(2), SessionId::new(2, 1)]);
}

// ── Spaces: a tree per project (W13) ───────────────────────────────────

fn space(n: u16) -> Option<molf_layout::Space> {
    Some(molf_layout::Space { host: 0, root: Some(format!("/p{n}")) })
}

/// Every terminal tab of window `w` on view, by session number.
fn on_view(ws: &Workspace, w: WindowId) -> Vec<u64> {
    ws.window(w).unwrap().tabs().filter_map(|t| t.session()).map(|s| s.id).collect()
}

/// A window showing sessions 1 and 2 split side by side in space 1, its list
/// at the left.
fn split_in_one() -> (Workspace, WindowId, Vec<TabId>) {
    let (mut ws, tabs) = with_tabs(2);
    let w = first_window(&ws);
    ws.show_list(w, ListEdge::Left).unwrap();
    let group = ws.find_tab(tabs[0]).unwrap().1;
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    ws.sort_spaces(|_| space(1));
    ws.check().unwrap();
    assert_eq!(ws.window(w).unwrap().space(), space(1).as_ref());
    (ws, w, tabs)
}

#[test]
fn switching_spaces_keeps_each_projects_tabs_and_splits() {
    let (mut ws, w, tabs) = split_in_one();
    let before = ws.window(w).unwrap().clone();
    ws.switch_space(w, space(2)).unwrap();
    ws.check().unwrap();
    let window = ws.window(w).unwrap();
    assert_eq!(window.space(), space(2).as_ref());
    assert!(on_view(&ws, w).is_empty(), "an empty island");
    assert!(window.list_tab().is_some(), "the list stays with the window");
    assert_eq!(window.parked().len(), 1);
    let c = ws.open(s(3), Place::Window(w)).unwrap();
    assert_eq!(on_view(&ws, w), vec![3]);

    ws.switch_space(w, space(1)).unwrap();
    ws.check().unwrap();
    assert_eq!(on_view(&ws, w), vec![1, 2]);
    let window = ws.window(w).unwrap();
    assert_eq!(window.groups().filter(|g| !g.only_list()).count(), 2, "its split as it was");
    assert_eq!(window.active_group(), before.active_group(), "and its active group");
    assert_eq!(ws.selected_tab(w), Some(tabs[1]));
    assert_eq!(window.parked()[0].space, space(2));
    assert_eq!(ws.window_of(s(3)), Some(w), "parked, still this window's");
    assert_eq!(ws.whereabouts(s(3), w), molf_layout::Whereabouts::Here { selected: false });
    assert_eq!(ws.tab(c).and_then(|t| t.session()), Some(s(3)), "a parked tab is still a tab");
}

#[test]
fn switching_projects_preserves_island_geometry_on_either_sidebar_edge() {
    for edge in [ListEdge::Left, ListEdge::Right] {
        let (mut ws, tabs) = with_tabs(3);
        let window = first_window(&ws);
        ws.show_list(window, edge).unwrap();
        let left = ws.find_tab(tabs[0]).unwrap().1;
        ws.move_tab(tabs[1], Place::Edge { group: left, side: Side::Right }).unwrap();
        ws.move_tab(tabs[2], Place::Edge { group: left, side: Side::Down }).unwrap();
        ws.sort_spaces(|_| space(1));
        let rects = |ws: &Workspace| {
            let w = ws.window(window).unwrap();
            w.rects().into_iter().filter(|(id, _)| !w.group(*id).unwrap().only_list()).collect::<Vec<_>>()
        };
        let before = rects(&ws);
        for _ in 0..10 {
            ws.switch_space(window, space(2)).unwrap();
            assert_eq!(ws.window(window).unwrap().list_edge(), edge);
            ws = serde_json::from_value(serde_json::to_value(&ws).unwrap()).unwrap();
            ws.switch_space(window, space(1)).unwrap();
        }
        for ((group, before), (after_group, after)) in before.into_iter().zip(rects(&ws)) {
            assert_eq!(group, after_group);
            for (before, after) in [(before.x, after.x), (before.y, after.y), (before.w, after.w), (before.h, after.h)]
            {
                assert!((before - after).abs() < 1e-5, "{edge:?}: {before} != {after}");
            }
        }
        ws.check().unwrap();
    }
}

#[test]
fn the_list_goes_with_the_window_from_space_to_space() {
    let (mut ws, w, _) = split_in_one();
    let Node::Split(split) = ws.window(w).unwrap().root() else { panic!() };
    let id = split.id;
    ws.set_boundary(id, 0, 0.3, 0.05).unwrap();
    ws.switch_space(w, space(2)).unwrap();
    ws.open(s(3), Place::Window(w)).unwrap();
    let Node::Split(split) = ws.window(w).unwrap().root() else { panic!("the list beside the island") };
    assert!(matches!(&split.children[0].node, Node::Group(g) if g.only_list()), "at the left still");
    assert!((split.children[0].ratio - 0.3).abs() < 1e-3, "as wide: {}", split.children[0].ratio);
    ws.switch_space(w, space(1)).unwrap();
    let Node::Split(split) = ws.window(w).unwrap().root() else { panic!() };
    assert!((split.children[0].ratio - 0.3).abs() < 1e-3);

    // A list that stood in a group of terminals comes back at its edge.
    let list = ws.window(w).unwrap().list_tab().unwrap();
    let group = ws.find_tab(ws.tab_of(s(1)).unwrap()).unwrap().1;
    ws.move_tab(list, Place::Group { group, index: None }).unwrap();
    ws.switch_space(w, space(2)).unwrap();
    ws.check().unwrap();
    let window = ws.window(w).unwrap();
    let list_group = window.groups().find(|g| g.tabs().iter().any(|t| t.is_list())).unwrap();
    assert!(list_group.only_list(), "on its own at the edge");

    // A hidden list stays hidden.
    ws.hide_list(w).unwrap();
    ws.switch_space(w, space(1)).unwrap();
    assert!(ws.window(w).unwrap().list_tab().is_none());
    ws.check().unwrap();
}

#[test]
fn a_parked_tab_selected_brings_its_space() {
    let (mut ws, w, tabs) = split_in_one();
    ws.switch_space(w, space(2)).unwrap();
    ws.open(s(3), Place::Window(w)).unwrap();
    ws.select(tabs[0]).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.window(w).unwrap().space(), space(1).as_ref());
    assert_eq!(ws.selected_tab(w), Some(tabs[0]));
}

#[test]
fn opening_in_a_parked_space_does_not_switch() {
    let (mut ws, w, tabs) = split_in_one();
    ws.move_tab(tabs[1], Place::NewWindow { bounds: None }).unwrap();
    let other = ws.find_tab(tabs[1]).unwrap().0;
    ws.set_active_window(other).unwrap();
    let tab = ws.open_in(s(5), w, space(2)).unwrap();
    ws.check().unwrap();
    assert_eq!(ws.active_window(), other, "the active window stays");
    assert_eq!(ws.window(w).unwrap().space(), space(1).as_ref(), "and the space on view");
    assert_eq!(ws.window(w).unwrap().space_of_tab(tab), Some(space(2).as_ref()));
    assert_eq!(ws.open_in(s(5), w, space(2)), Err(Error::AlreadyShown(tab)));
    // Into the space on view, it opens as anywhere.
    ws.open_in(s(6), w, space(1)).unwrap();
    assert!(on_view(&ws, w).contains(&6));
    ws.check().unwrap();
}

#[test]
fn a_session_ending_in_a_parked_space_takes_its_tab_and_the_empty_tree_goes() {
    let (mut ws, w, _) = split_in_one();
    ws.open_in(s(3), w, space(2)).unwrap();
    assert_eq!(ws.window(w).unwrap().parked().len(), 1);
    assert!(ws.remove_session(s(3)).is_some());
    ws.check().unwrap();
    assert!(ws.window(w).unwrap().parked().is_empty(), "a parked tree with nothing goes");
}

#[test]
fn a_window_with_tabs_only_in_parked_spaces_stays_open() {
    let (mut ws, _, tabs) = split_in_one();
    ws.move_tab(tabs[1], Place::NewWindow { bounds: None }).unwrap();
    let second = ws.find_tab(tabs[1]).unwrap().0;
    assert_eq!(ws.window(second).unwrap().space(), space(1).as_ref(), "a torn-off tab brings its space");
    ws.open_in(s(3), second, space(2)).unwrap();
    ws.close_tab(tabs[1]).unwrap();
    ws.check().unwrap();
    assert!(ws.window(second).is_some(), "a terminal in another of its spaces keeps it");
    assert!(on_view(&ws, second).is_empty());
    assert_eq!(ws.close_window(second), Ok(vec![s(3)]), "closing it hides every space's tabs");
    ws.check().unwrap();
}

#[test]
fn a_tab_moved_out_of_a_parked_space_joins_the_one_on_view() {
    let (mut ws, w, tabs) = split_in_one();
    ws.switch_space(w, space(2)).unwrap();
    ws.move_tab(tabs[0], Place::Window(w)).unwrap();
    ws.check().unwrap();
    assert_eq!(on_view(&ws, w), vec![1]);
    assert_eq!(ws.window(w).unwrap().space(), space(2).as_ref());
    // Carried into a window of its own from a parked tree, it brings that.
    ws.move_tab(tabs[1], Place::NewWindow { bounds: None }).unwrap();
    let torn = ws.find_tab(tabs[1]).unwrap().0;
    assert_eq!(ws.window(torn).unwrap().space(), space(1).as_ref());
    ws.check().unwrap();
}

/// A parked tab brought into a zone where the list stands alone (a click
/// on its row after it changed project, "Bring here") sits beside the list
/// as the first terminal opened there would: the list keeps its width, and
/// the next switch does not save half the window as that width.
#[test]
fn a_parked_tab_brought_beside_the_lone_list_keeps_its_width() {
    let (mut ws, w, tabs) = split_in_one();
    let Node::Split(split) = ws.window(w).unwrap().root() else { panic!() };
    ws.set_boundary(split.id, 0, 0.22, 0.05).unwrap();
    let list_ratio = |ws: &Workspace| {
        let Node::Split(split) = ws.window(w).unwrap().root() else { panic!("the list beside the terminal") };
        assert!(matches!(&split.children[0].node, Node::Group(g) if g.only_list()), "the list at the left");
        split.children[0].ratio
    };
    ws.switch_space(w, space(2)).unwrap();
    assert!(on_view(&ws, w).is_empty(), "the list alone");
    ws.move_tab(tabs[0], Place::Window(w)).unwrap();
    ws.check().unwrap();
    assert_eq!(on_view(&ws, w), vec![1]);
    assert!((list_ratio(&ws) - 0.22).abs() < 1e-3, "as wide as it was: {}", list_ratio(&ws));
    ws.switch_space(w, space(1)).unwrap();
    assert!((list_ratio(&ws) - 0.22).abs() < 1e-3, "and in the other zone: {}", list_ratio(&ws));
    ws.check().unwrap();
}

/// A layout of before spaces: one tree with three projects' tabs and one
/// nobody knows yet; sorted, the front project keeps the tree, the others
/// get a group each, the unknown waits apart until it is known.
#[test]
fn an_unsorted_window_is_sorted_keeping_the_front_projects_splits() {
    let (mut ws, tabs) = with_tabs(6);
    let w = first_window(&ws);
    let group = ws.windows()[0].active_group();
    // [1 3 5 6 | 2 4] with 2 selected on the right.
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    let right = ws.windows()[0].active_group();
    ws.move_tab(tabs[3], Place::Group { group: right, index: None }).unwrap();
    ws.select(tabs[1]).unwrap();
    let mapping = |known_six: bool| {
        move |session: SessionId| match session.id {
            1 | 2 => space(1),
            3 | 4 => space(2),
            5 => space(3),
            6 if known_six => space(2),
            _ => None,
        }
    };
    assert!(ws.has_unsorted());
    ws.sort_spaces(mapping(false));
    ws.check().unwrap();
    let window = ws.window(w).unwrap();
    assert_eq!(window.space(), space(1).as_ref(), "the front terminal's project");
    assert_eq!(on_view(&ws, w), vec![1, 2]);
    assert_eq!(window.groups().count(), 2, "its split kept");
    assert_eq!(ws.selected_tab(w), Some(tabs[1]), "and what was in front");
    let parked = |ws: &Workspace, space: Option<molf_layout::Space>| -> Vec<u64> {
        let p = ws.window(w).unwrap().parked().iter().find(|p| p.space == space).unwrap();
        let mut groups = Vec::new();
        collect_groups(p.root(), &mut groups);
        assert_eq!(groups.len(), 1, "one group each");
        groups[0].clone()
    };
    assert_eq!(parked(&ws, space(2)), vec![3, 4], "in the order they stood");
    assert_eq!(parked(&ws, space(3)), vec![5]);
    assert_eq!(parked(&ws, None), vec![6], "not known yet: apart");
    assert!(ws.has_unsorted());

    let revision = ws.revision();
    ws.sort_spaces(mapping(false));
    assert_eq!(ws.revision(), revision, "nothing new known, nothing moves");
    ws.sort_spaces(mapping(true));
    ws.check().unwrap();
    assert_eq!(parked(&ws, space(2)), vec![3, 4, 6], "known now: filed");
    assert!(!ws.has_unsorted());

    // Sorted once, a tab stays where it is, whatever its folder says now.
    ws.sort_spaces(|_| space(9));
    assert_eq!(on_view(&ws, w), vec![1, 2]);
}

/// The terminal in front is on a host that has not listed yet, a terminal
/// beside it on one that has: the tree waits whole rather than going to the
/// known one's project and scattering the front one's splits; when its host
/// lists, the front project keeps them.
#[test]
fn an_unsorted_window_waits_for_its_front_terminals_folder() {
    let (mut ws, tabs) = with_tabs(3);
    let w = first_window(&ws);
    let group = ws.windows()[0].active_group();
    // [1 | 2 over 3] with 2 selected.
    ws.move_tab(tabs[1], Place::Edge { group, side: Side::Right }).unwrap();
    let right = ws.windows()[0].active_group();
    ws.move_tab(tabs[2], Place::Edge { group: right, side: Side::Down }).unwrap();
    ws.select(tabs[1]).unwrap();
    let mapping = |remote_listed: bool| {
        move |session: SessionId| match session.id {
            1 => space(1),
            2 | 3 if remote_listed => space(2),
            _ => None,
        }
    };
    let revision = ws.revision();
    ws.sort_spaces(mapping(false));
    ws.check().unwrap();
    assert_eq!(ws.revision(), revision, "nothing moves while the front one is unknown");
    let window = ws.window(w).unwrap();
    assert_eq!(window.space(), None);
    assert_eq!(on_view(&ws, w), vec![1, 2, 3]);
    assert!(window.parked().is_empty());
    assert_eq!(ws.selected_tab(w), Some(tabs[1]));

    ws.sort_spaces(mapping(true));
    ws.check().unwrap();
    let window = ws.window(w).unwrap();
    assert_eq!(window.space(), space(2).as_ref(), "the front terminal's project");
    assert_eq!(on_view(&ws, w), vec![2, 3]);
    assert_eq!(window.groups().count(), 2, "its split kept");
    assert_eq!(ws.selected_tab(w), Some(tabs[1]), "and what was in front");
    assert_eq!(window.parked().len(), 1);
    assert_eq!(window.parked()[0].space, space(1));
    assert!(!ws.has_unsorted());
}

fn collect_groups(node: &Node, out: &mut Vec<Vec<u64>>) {
    match node {
        Node::Group(g) => out.push(g.tabs().iter().filter_map(|t| t.session()).map(|s| s.id).collect()),
        Node::Split(split) => split.children.iter().for_each(|c| collect_groups(&c.node, out)),
    }
}

#[test]
fn merging_spaces_puts_every_tab_back_on_view() {
    let (mut ws, w, tabs) = split_in_one();
    ws.open_in(s(3), w, space(2)).unwrap();
    ws.open_in(s(4), w, space(3)).unwrap();
    ws.merge_spaces();
    ws.check().unwrap();
    let window = ws.window(w).unwrap();
    assert_eq!(window.space(), None);
    assert!(window.parked().is_empty());
    let mut all = on_view(&ws, w);
    all.sort();
    assert_eq!(all, vec![1, 2, 3, 4]);
    assert_eq!(ws.selected_tab(w), Some(tabs[1]), "what was in front stays");
    assert!(!ws.has_unsorted() || ws.windows().iter().all(|w| w.space().is_none()));
}

#[test]
fn spaces_round_trip_through_the_file() {
    let (mut ws, w, _) = split_in_one();
    ws.open_in(s(3), w, space(2)).unwrap();
    ws.open_in(s(4), w, None).unwrap();
    let json = serde_json::to_value(&ws).unwrap();
    let back: Workspace = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(back, ws);
    assert_eq!(json["windows"][0]["space"]["root"], "/p1");
    assert!(json["windows"][0]["parked"].as_array().unwrap().len() == 2);
}

#[test]
fn a_file_without_spaces_reads_as_unsorted() {
    let (ws, _) = with_tabs(2);
    let mut value = serde_json::to_value(&ws).unwrap();
    let window = value["windows"][0].as_object_mut().unwrap();
    assert!(!window.contains_key("space") && !window.contains_key("parked"), "nothing written for none");
    window.remove("space");
    window.remove("list_edge");
    let back: Workspace = serde_json::from_value(value).unwrap();
    assert_eq!(back.windows()[0].space(), None);
    assert!(back.has_unsorted());
}

#[test]
fn a_file_with_spaces_that_do_not_hold_together_is_refused() {
    let (mut ws, w, _) = split_in_one();
    ws.open_in(s(3), w, space(2)).unwrap();
    let good = serde_json::to_value(&ws).unwrap();
    let refused = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut value = good.clone();
        edit(&mut value);
        serde_json::from_value::<Workspace>(value).is_err()
    };
    assert!(!refused(&|_| {}));
    assert!(
        refused(&|v| v["windows"][0]["parked"][0]["space"] = v["windows"][0]["space"].clone()),
        "a parked space that is the one on view"
    );
    assert!(
        refused(&|v| v["windows"][0]["parked"][0]["root"]["tabs"][0]["session"]["id"] = serde_json::json!(1)),
        "a session in two spaces"
    );
    assert!(
        refused(&|v| {
            v["windows"][0]["parked"][0]["root"]["tabs"][0] = serde_json::json!({ "id": 900, "session_list": null })
        }),
        "the list parked"
    );
    assert!(refused(&|v| v["windows"][0]["parked"][0]["root"]["tabs"] = serde_json::json!([])), "an empty parked tree");
}

#[test]
fn the_revision_moves_on_a_switch_and_not_on_a_switch_to_the_same_space() {
    let (mut ws, w, _) = split_in_one();
    let revision = ws.revision();
    ws.switch_space(w, space(1)).unwrap();
    assert_eq!(ws.revision(), revision);
    ws.switch_space(w, space(2)).unwrap();
    assert!(ws.revision() > revision);
}

#[test]
fn strips_of_parked_spaces_follow_the_order() {
    let (mut ws, w, _) = split_in_one();
    ws.open_in(s(3), w, space(2)).unwrap();
    ws.open_in(s(4), w, space(2)).unwrap();
    ws.follow_order(|s| Some(10 - s.id as usize));
    let p = &ws.window(w).unwrap().parked()[0];
    let mut groups = Vec::new();
    collect_groups(p.root(), &mut groups);
    assert_eq!(groups, vec![vec![4, 3]]);
}

#[test]
fn spaces_are_renumbered_with_their_hosts() {
    let (mut ws, w, _) = split_in_one();
    let far = |host| Some(molf_layout::Space { host, root: Some("/far".into()) });
    ws.open_in(SessionId::new(7, 1), w, far(7)).unwrap();
    ws.open_in(SessionId::new(8, 1), w, far(8)).unwrap();
    ws.open_in(s(3), w, molf_layout::Space { host: 9, root: None }.into()).unwrap();
    ws.renumber_sessions(|s| match s.host {
        0 => Some(s),
        7 => Some(SessionId::new(2, s.id)),
        _ => None,
    });
    ws.renumber_spaces(|host| match host {
        0 => Some(0),
        7 => Some(2),
        _ => None,
    });
    ws.check().unwrap();
    let spaces: Vec<_> = ws.window(w).unwrap().parked().iter().map(|p| p.space.clone()).collect();
    assert!(spaces.contains(&far(2)), "{spaces:?}");
    assert!(!spaces.contains(&far(8)), "host 8 is gone with its tabs");
    assert!(spaces.contains(&None), "a tab of this machine in a gone host's space: unsorted");
}
