//! The Changes panel (D300): the repository of the session in front, beside
//! its terminal — its files with their lines, a file's diff, and a commit,
//! a push and a pull request without typing them into the agent's shell.
//! Git runs on the session's host; the window only asks and shows.
//!
//! Here what every window shares: which windows have the panel open, what
//! each watched repository looked like last, and the watch each host was
//! sent (`GitWatch`). While no panel is open nothing is watched and nothing
//! is polled anywhere. While one is, the daemon looks at the session in
//! front every few seconds and at the host's other sessions less often:
//! their badges on rows and tabs come from the same news. `panel` draws
//! the panel; `diff` reads a diff; `words` says what went wrong.

pub(crate) mod diff;
mod panel;
mod words;

use std::collections::{BTreeMap, HashMap, HashSet};

use gpui_kit::component::{ActiveTheme as _, Theme, h_flex};
use gpui_kit::{AnyElement, App, Context, Global, Hsla, Subscription, div, prelude::*, rgb};
use molf_layout::WindowId;
use molf_proto::{Call, CallResult, GitState, GitStatus, SessionId};

pub use panel::ChangesPanel;

use crate::gui::{
    scale::rems_from_px,
    shell::Shell,
    table::{HostId, Key, key, wire},
};
use crate::t;

/// The watch one host was last sent, and over which try of its link: a
/// new connection is a new watch on the daemon's side, sent again.
#[derive(Debug, PartialEq)]
struct Sent {
    attempt: u64,
    sessions: Vec<SessionId>,
    focused: Vec<SessionId>,
}

impl Sent {
    fn watches(&self, session: SessionId) -> bool {
        self.sessions.contains(&session) || self.focused.contains(&session)
    }
}

/// What the window process knows of repositories, for all its windows.
#[derive(Default)]
pub(crate) struct Changes {
    /// Windows whose panel is open.
    open: HashSet<WindowId>,
    /// What each watched session's repository looked like, as its host
    /// last said.
    states: HashMap<Key, GitState>,
    sent: HashMap<HostId, Sent>,
    /// The shell followed while a panel is open: a tab brought forward, a
    /// session started or ended, a link back after a drop — each may
    /// change what is to be watched.
    following: Option<Subscription>,
}

impl Global for Changes {}

/// What `key`'s repository looked like last, while it is watched.
pub(in crate::gui) fn state(key: Key, cx: &App) -> Option<&GitState> {
    cx.try_global::<Changes>()?.states.get(&key)
}

/// Whether `window` has the panel open.
pub(in crate::gui) fn is_open(window: WindowId, cx: &App) -> bool {
    cx.try_global::<Changes>().is_some_and(|changes| changes.open.contains(&window))
}

impl Shell {
    pub(in crate::gui) fn open_changes(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let following = cx.default_global::<Changes>().following.is_some();
        let follow = (!following).then(|| cx.observe_self(|shell: &mut Shell, cx| shell.watch_changes(cx)));
        let changes = cx.default_global::<Changes>();
        changes.open.insert(window);
        if let Some(follow) = follow {
            changes.following = Some(follow);
        }
        self.watch_changes(cx);
    }

    pub(in crate::gui) fn close_changes(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let changes = cx.default_global::<Changes>();
        changes.open.remove(&window);
        if changes.open.is_empty() {
            changes.following = None;
        }
        self.watch_changes(cx);
    }

    /// Brings every host's watch in line with the open panels. Sends only
    /// what differs from what that host was sent, and never notifies: it
    /// runs on every change of the shell while a panel is open.
    fn watch_changes(&mut self, cx: &mut Context<Self>) {
        let open: Vec<WindowId> = cx.default_global::<Changes>().open.iter().copied().collect();
        let mut want: BTreeMap<HostId, (Vec<SessionId>, Vec<SessionId>)> = BTreeMap::new();
        if !open.is_empty() {
            for host in self.hosts() {
                want.entry(host).or_default().0 = self.sessions_of(host).iter().map(|info| info.id).collect();
            }
        }
        for window in open {
            if let Some(front) = self.front_of(window) {
                want.entry(front.host).or_default().1.push(wire(front));
            }
        }
        let hosts: Vec<HostId> = self.links.keys().copied().collect();
        for host in hosts {
            let (mut sessions, mut focused) = want.remove(&host).unwrap_or_default();
            sessions.sort();
            sessions.dedup();
            focused.sort();
            focused.dedup();
            let connected = self.connected_to(host);
            let attempt = self.link(host).core.attempt();
            let changes = cx.default_global::<Changes>();
            if !connected {
                // The daemon's watch went with the connection.
                changes.sent.remove(&host);
                continue;
            }
            let next = Sent { attempt, sessions, focused };
            let nothing = next.sessions.is_empty() && next.focused.is_empty();
            match changes.sent.get(&host) {
                Some(sent) if *sent == next => continue,
                None if nothing => continue,
                _ => {}
            }
            let call = Call::GitWatch { sessions: next.sessions.clone(), focused: next.focused.clone() };
            if nothing {
                changes.sent.remove(&host);
            } else {
                changes.sent.insert(host, next);
            }
            self.request(host, call, move |_, result, _| {
                if let CallResult::Error(error) = result {
                    tracing::warn!(host, "no watch on the repositories: {error}");
                }
            });
        }
        let changes = cx.default_global::<Changes>();
        let sent = &changes.sent;
        changes.states.retain(|key, _| sent.get(&key.host).is_some_and(|sent| sent.watches(wire(*key))));
    }

    /// A watched repository looks different now.
    pub(in crate::gui) fn take_git_status(
        &mut self,
        host: HostId,
        session: SessionId,
        state: GitState,
        cx: &mut Context<Self>,
    ) {
        let changes = cx.default_global::<Changes>();
        // News for a watch already given up is no news.
        if changes.sent.get(&host).is_some_and(|sent| sent.watches(session)) {
            changes.states.insert(key(host, session), state);
            cx.notify();
        }
    }
}

/// Icons the library does not ship: Lucide's, as its own are.
#[derive(Clone, Copy)]
enum Glyph {
    Branch,
    Diff,
}

impl gpui_kit::component::IconNamed for Glyph {
    fn path(self) -> gpui_kit::SharedString {
        match self {
            Glyph::Branch => "icons/changes/branch.svg",
            Glyph::Diff => "icons/changes/file-diff.svg",
        }
        .into()
    }
}

/// Lines added: the colour the owner named, Tokyo Night's green; a light
/// theme's own green, where that one would not read.
pub(in crate::gui) fn added_color(theme: &Theme) -> Hsla {
    if theme.is_dark() { rgb(0x9ece6a).into() } else { theme.green }
}

/// Lines removed: Tokyo Night's red, or a light theme's own.
pub(in crate::gui) fn removed_color(theme: &Theme) -> Hsla {
    if theme.is_dark() { rgb(0xf7768e).into() } else { theme.red }
}

/// `+12 −3`, each in its colour; either left out when nothing. The panel
/// says the numbers whole.
fn line_counts(added: u32, removed: u32, theme: &Theme) -> impl IntoElement + use<> {
    h_flex()
        .flex_none()
        .gap(rems_from_px(4.))
        .when(added > 0, |el| {
            el.child(div().text_color(added_color(theme)).child(t!("changes-lines-added", count = added)))
        })
        .when(removed > 0, |el| {
            el.child(div().text_color(removed_color(theme)).child(t!("changes-lines-removed", count = removed)))
        })
}

/// `+35k −362` as one line of text, each count in its colour: cut where
/// there is no room, it ends in an ellipsis rather than in a number that
/// looks whole ("−3" of "−362").
fn short_counts(added: u32, removed: u32, theme: &Theme) -> gpui_kit::StyledText {
    let mut text = String::new();
    let mut runs = Vec::new();
    for (count, words, color) in
        [(added, added_short(added), added_color(theme)), (removed, removed_short(removed), removed_color(theme))]
    {
        if count == 0 {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(&words);
        runs.push((start..text.len(), gpui_kit::HighlightStyle { color: Some(color), ..Default::default() }));
    }
    gpui_kit::StyledText::new(text).with_highlights(runs)
}

/// A count as a badge has room for: whole up to 999, then thousands — to a
/// tenth under ten thousand — then millions, rounded down, so the badge
/// never says more than there is. `+35649` on a tab took the room of the
/// tab's name; the panel's header says the number whole.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Short {
    Whole(u32),
    Thousands(f64),
    Millions(f64),
}

fn short(count: u32) -> Short {
    match count {
        0..=999 => Short::Whole(count),
        1_000..=9_999 => Short::Thousands(f64::from(count / 100) / 10.0),
        10_000..=999_999 => Short::Thousands(f64::from(count / 1_000)),
        1_000_000..=9_999_999 => Short::Millions(f64::from(count / 100_000) / 10.0),
        _ => Short::Millions(f64::from(count / 1_000_000)),
    }
}

pub(in crate::gui) fn added_short(count: u32) -> String {
    match short(count) {
        Short::Whole(count) => t!("changes-lines-added", count = count),
        Short::Thousands(count) => t!("changes-lines-added-thousands", count = count),
        Short::Millions(count) => t!("changes-lines-added-millions", count = count),
    }
}

pub(in crate::gui) fn removed_short(count: u32) -> String {
    match short(count) {
        Short::Whole(count) => t!("changes-lines-removed", count = count),
        Short::Thousands(count) => t!("changes-lines-removed-thousands", count = count),
        Short::Millions(count) => t!("changes-lines-removed-millions", count = count),
    }
}

/// What a row of the list and a tab show of a session's repository while
/// it is watched: its lines added and removed, in short, or a dot when the
/// changes have none to count (a binary file, a rename). Nothing when clean.
/// The name beside it comes first: where both do not fit, the badge is cut,
/// not the name (`look::name_floor`).
pub(in crate::gui) fn badge(key: Key, cx: &App) -> Option<AnyElement> {
    let status: &GitStatus = state(key, cx)?.status()?;
    if status.is_clean() {
        return None;
    }
    let theme = cx.theme();
    let (added, removed) = status.totals();
    let counts = (added, removed) != (0, 0);
    let badge = div().debug_selector(move || format!("changes-badge-{}-{}", key.host, key.id));
    Some(if counts {
        badge
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(rems_from_px(crate::gui::look::TEXT_SMALL))
            .child(short_counts(added, removed, theme))
            .into_any_element()
    } else {
        badge.flex_none().size(rems_from_px(6.)).rounded_full().bg(theme.muted_foreground).into_any_element()
    })
}

/// The button in the window's top strip that opens and closes the panel.
pub(in crate::gui) fn toggle_button(window: WindowId, cx: &App) -> AnyElement {
    use gpui_kit::component::{
        IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
    };
    use molf_keymap::actions::workspace::ToggleChanges;
    div()
        .flex_none()
        .debug_selector(|| "toggle-changes".into())
        .child(
            Button::new("toggle-changes")
                .icon(IconName::PanelRight)
                .ghost()
                .small()
                .toggled(is_open(window, cx))
                .accessibility_label(t!("cmd-workspace-toggle-changes"))
                .tooltip_with_action(t!("cmd-workspace-toggle-changes"), &ToggleChanges, None)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleChanges), cx)),
        )
        .into_any_element()
}

/// Whether a panel shows `key` now: what the button beside Terminal | Chat
/// marks.
pub(in crate::gui) fn shown(key: Key, cx: &App) -> bool {
    let Some(changes) = cx.try_global::<Changes>() else { return false };
    let shell = crate::gui::shell::shell(cx);
    let shell = shell.read(cx);
    changes.open.iter().any(|window| shell.front_of(*window) == Some(key))
}

/// "Changes" beside an agent's Terminal | Chat (D300): the panel next to
/// the conversation, opened and closed as `cmd-shift-g` does. A toggle, not
/// a third mode: the diff is read beside the agent, not instead of it.
pub(in crate::gui) fn mode_button(key: Key, cx: &App) -> AnyElement {
    use gpui_kit::component::{
        Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
    };
    use molf_keymap::actions::workspace::ToggleChanges;
    Button::new("mode-changes")
        .debug_selector(|| "mode-changes".to_string())
        .label(t!("changes-title"))
        .icon(Icon::new(Glyph::Diff))
        .ghost()
        .xsmall()
        .selected(shown(key, cx))
        .tooltip_with_action(t!("cmd-workspace-toggle-changes"), &ToggleChanges, None)
        .on_click(move |_, window, cx| {
            // The switch keeps the click from the pane (D310), and with it
            // the pane's bringing its group forward: done here, before the
            // panel reads which tab is in front.
            crate::gui::shell::later(cx, move |shell, cx| {
                if let Some(tab) = shell.model().tab_of(key) {
                    drop(shell.apply(cx, |ws| ws.select(tab)));
                }
            });
            window.dispatch_action(Box::new(ToggleChanges), cx)
        })
        .into_any_element()
}
