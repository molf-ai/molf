//! The card a worktree's line and a project's head show under the pointer
//! (D353): what the host knows of the worktree — its branch, its last
//! commit, merged or not, its upstream, what is not committed or not
//! pushed, who works there or when it was last touched, and whether the
//! clean-up would offer it — or, on a head, of its worktrees together.
//!
//! Drawn as a card, not a list of sentences (D427): the branch as its
//! title, the state as a row of chips in the colours the window says
//! states in, the last commit as one line, where it is and when it was
//! used muted under it. Nine lines of one weight read as a log.
//!
//! A view of its own that watches the shell: it opens at once with what is
//! kept, asks the host when that is old (`CARD_AGAIN`; a head's,
//! `HEAD_AGAIN`), and fills in when the answer comes — 330 ms away, the
//! person should not wait on a blank.

use std::path::{Path, PathBuf};

use gpui_kit::component::{ActiveTheme as _, Icon, Theme, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, Hsla, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window, div, prelude::*,
};
use molf_core::worktrees::{Keep, Verdict, Why};
use molf_proto::{WirePath, WorktreeFacts};

use crate::gui::{
    look,
    scale::rems_from_px,
    sessions::project::BROOM,
    shell::{
        self, Shell,
        facts::{CARD_AGAIN, HEAD_AGAIN, unix_now},
    },
    table::HostId,
};
use crate::t;

/// Lucide's marks for the chips.
const MERGED: &str = "icons/git-merge.svg";
const AHEAD: &str = "icons/arrow-up.svg";
const BEHIND: &str = "icons/arrow-down.svg";
const CHANGED: &str = "icons/circle-dot.svg";
const SESSION: &str = "icons/square-terminal.svg";

/// How long ago something was, as a sentence names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ago {
    Now,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

impl Ago {
    fn of(seconds: u64) -> Ago {
        let minutes = seconds / 60;
        match minutes {
            0 => Ago::Now,
            1..60 => Ago::Minutes(minutes),
            60..1440 => Ago::Hours(minutes / 60),
            _ => Ago::Days(minutes / 1440),
        }
    }
}

/// "3 days ago", from a time: a line's beginning, the commit's subject
/// after it.
pub(crate) fn ago(at: u64, now: u64) -> String {
    match Ago::of(now.saturating_sub(at)) {
        Ago::Now => t!("worktree-ago-now"),
        Ago::Minutes(count) => t!("worktree-ago-minutes", count = count),
        Ago::Hours(count) => t!("worktree-ago-hours", count = count),
        Ago::Days(count) => t!("worktree-ago-days", count = count),
    }
}

/// "Last used 3 days ago", from the last sign of life.
pub(crate) fn last_used(at: u64, now: u64) -> String {
    match Ago::of(now.saturating_sub(at)) {
        Ago::Now => t!("worktree-card-used-now"),
        Ago::Minutes(count) => t!("worktree-card-used-minutes", count = count),
        Ago::Hours(count) => t!("worktree-card-used-hours", count = count),
        Ago::Days(count) => t!("worktree-card-used-days", count = count),
    }
}

/// One fact of a worktree as a chip says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fact {
    Main,
    Detached,
    Merged,
    NotMerged,
    /// Its upstream is gone from the remote.
    Gone,
    /// Commits ahead of and behind the branch it tracks.
    Tracks {
        ahead: u32,
        behind: u32,
    },
    NoRemote,
    /// Every commit is on a remote.
    Pushed,
    /// Commits on no remote, where no upstream already says so.
    Unpushed(u32),
    Clean,
    Changed(u32),
    Sessions(u32),
}

/// What the chips say of one worktree, in order: the facts git gave,
/// nothing for the ones it did not, and each once — "1 ahead" of the
/// branch it tracks already says a commit is on no remote, and a branch
/// that tracks none says nothing of tracking (L5).
pub(crate) fn facts_of(facts: &WorktreeFacts, remotes: bool) -> Vec<Fact> {
    let mut said = Vec::new();
    said.push(match (facts.main, &facts.branch, facts.merged) {
        (true, _, _) => Fact::Main,
        (false, None, _) => Fact::Detached,
        (false, Some(_), true) => Fact::Merged,
        (false, Some(_), false) => Fact::NotMerged,
    });
    let upstream = facts.upstream.as_ref().filter(|_| facts.branch.is_some());
    match upstream {
        Some(upstream) if upstream.gone => said.push(Fact::Gone),
        Some(upstream) if upstream.ahead > 0 || upstream.behind > 0 => {
            said.push(Fact::Tracks { ahead: upstream.ahead, behind: upstream.behind })
        }
        _ => {}
    }
    let ahead = upstream.is_some_and(|upstream| !upstream.gone && upstream.ahead > 0);
    match (remotes, facts.unpushed) {
        (false, _) => said.push(Fact::NoRemote),
        (true, Some(0)) => said.push(Fact::Pushed),
        (true, Some(count)) if !ahead => said.push(Fact::Unpushed(count)),
        (true, _) => {}
    }
    match facts.changes {
        Some(0) => said.push(Fact::Clean),
        Some(count) => said.push(Fact::Changed(count)),
        None => {}
    }
    if facts.sessions > 0 {
        said.push(Fact::Sessions(facts.sessions));
    }
    said
}

/// What a chip's colour says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Safe: merged, offered to clean up.
    Good,
    /// Look first: changes, commits on no remote, an upstream gone.
    Heed,
    /// Somebody works there.
    Busy,
    Plain,
    Quiet,
}

impl Tone {
    pub(crate) fn color(self, chrome: &look::Chrome) -> Hsla {
        match self {
            Tone::Good => chrome.done,
            Tone::Heed => chrome.needs_you,
            Tone::Busy => chrome.working,
            Tone::Plain => chrome.secondary,
            Tone::Quiet => chrome.muted,
        }
    }
}

/// A chip: a few words, or marks with numbers, on a wash of its colour.
pub(crate) fn chip(tone: Tone, chrome: &look::Chrome) -> gpui_kit::Div {
    let color = tone.color(chrome);
    h_flex()
        .flex_none()
        .gap(rems_from_px(3.))
        .h(rems_from_px(18.))
        .px(rems_from_px(6.))
        .rounded(rems_from_px(4.))
        .bg(color.opacity(CHIP_WASH))
        .text_color(color)
        .text_size(rems_from_px(look::TEXT_SMALL))
        .whitespace_nowrap()
}

/// How much of a chip's colour is under its words.
const CHIP_WASH: f32 = 0.14;

fn mark(path: &'static str) -> Icon {
    Icon::default().path(path).size(rems_from_px(11.)).flex_none()
}

/// The chip of one fact.
fn fact_chip(fact: Fact, chrome: &look::Chrome) -> AnyElement {
    let said = |tone: Tone, icon: Option<&'static str>, text: String| {
        chip(tone, chrome).children(icon.map(mark)).child(SharedString::from(text)).into_any_element()
    };
    match fact {
        Fact::Main => said(Tone::Quiet, None, t!("worktree-chip-main")),
        Fact::Detached => said(Tone::Quiet, None, t!("worktree-chip-detached")),
        Fact::Merged => said(Tone::Good, Some(MERGED), t!("worktree-chip-merged")),
        Fact::NotMerged => said(Tone::Plain, None, t!("worktree-chip-not-merged")),
        Fact::Gone => said(Tone::Heed, None, t!("worktree-chip-gone")),
        // Marks and numbers only: nothing in it to translate.
        Fact::Tracks { ahead, behind } => chip(Tone::Plain, chrome)
            .when(ahead > 0, |chip| chip.child(mark(AHEAD)).child(SharedString::from(ahead.to_string())))
            .when(behind > 0, |chip| chip.child(mark(BEHIND)).child(SharedString::from(behind.to_string())))
            .into_any_element(),
        Fact::NoRemote => said(Tone::Quiet, None, t!("worktree-chip-no-remote")),
        Fact::Pushed => said(Tone::Quiet, None, t!("worktree-chip-pushed")),
        Fact::Unpushed(count) => said(Tone::Heed, Some(AHEAD), t!("worktree-chip-unpushed", count = count)),
        Fact::Clean => said(Tone::Quiet, None, t!("worktree-chip-clean")),
        Fact::Changed(count) => said(Tone::Heed, Some(CHANGED), t!("worktree-chip-changed", count = count)),
        Fact::Sessions(count) => said(Tone::Busy, Some(SESSION), t!("worktree-chip-sessions", count = count)),
    }
}

/// What the clean-up would make of it, when it would offer it.
pub(crate) fn stale_line(verdict: Verdict) -> Option<String> {
    match verdict {
        Verdict::Stale(Why::Merged) => Some(t!("worktree-card-stale-merged")),
        Verdict::Stale(Why::Idle { days }) => Some(t!("worktree-card-stale-idle", count = days)),
        Verdict::Kept(_) | Verdict::Fresh | Verdict::Excluded => None,
    }
}

/// Whose card: a worktree's line, or a project's head.
#[derive(Debug, Clone)]
enum Of {
    Line { path: PathBuf, name: String },
    Head { name: String, all: bool },
}

pub(crate) struct WorktreeCard {
    host: HostId,
    /// The folder of the list the worktree is under: what the host is asked
    /// about.
    root: PathBuf,
    of: Of,
    _shell: Subscription,
}

impl WorktreeCard {
    /// The card of the worktree at `path`, shown as `name`, under the folder
    /// at `root`.
    pub(crate) fn line(host: HostId, root: PathBuf, path: PathBuf, name: String, cx: &mut Context<Self>) -> Self {
        let asked = (host, root.clone(), path.clone());
        shell::later(cx, move |shell, cx| {
            let (host, root, path) = asked;
            let now = cx.background_executor().now();
            let old = shell
                .worktree_facts(host, &path)
                .is_none_or(|known| now.saturating_duration_since(known.at) > CARD_AGAIN);
            if old {
                shell.ask_facts(host, root, vec![path], cx);
            }
        });
        Self::new(host, root, Of::Line { path, name }, cx)
    }

    /// The card of a project's head: its worktrees together, those a
    /// tool's own too with `all`, as its list shows them. Asked anew only
    /// as often as the list asks (`HEAD_AGAIN`): a head is passed over on
    /// the way to a row far more often than it is looked at, and the whole
    /// repository is a `status` in every worktree.
    pub(crate) fn head(host: HostId, root: PathBuf, name: String, all: bool, cx: &mut Context<Self>) -> Self {
        let asked = (host, root.clone());
        shell::later(cx, move |shell, cx| {
            let (host, root) = asked;
            let now = cx.background_executor().now();
            let old = shell
                .repo_facts(host, &root)
                .and_then(|repo| repo.whole)
                .is_none_or(|at| now.saturating_duration_since(at) > HEAD_AGAIN);
            if old {
                shell.ask_facts(host, root, Vec::new(), cx);
            }
        });
        Self::new(host, root, Of::Head { name, all }, cx)
    }

    fn new(host: HostId, root: PathBuf, of: Of, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        Self { host, root, of, _shell: cx.observe(&shell, |_, _, cx| cx.notify()) }
    }

    fn line_body(&self, path: &Path, name: &str, shell: &Shell, theme: &Theme) -> Vec<AnyElement> {
        let chrome = look::Chrome::of(theme);
        let now = unix_now();
        let mut body = vec![title(name, theme)];
        body.extend(shell.project_account_about(self.host, &self.root).into_iter().map(|text| {
            div()
                .debug_selector(|| "project-account-about".into())
                .child(said(text, chrome.secondary))
                .into_any_element()
        }));
        let Some(known) = shell.worktree_facts(self.host, path) else {
            body.push(meta(path_text(path, self.host, shell), None, theme));
            body.push(said(t!("worktree-card-asking", host = shell.host_name(self.host)), chrome.muted));
            return body;
        };
        let mut facts = known.facts.clone();
        facts.sessions = facts.sessions.max(shell.working_in(self.host, path) as u32);
        let remotes = shell.repo_facts(self.host, &self.root).is_some_and(|repo| repo.remotes);
        body.push(chips(facts_of(&facts, remotes).into_iter().map(|fact| fact_chip(fact, &chrome))));
        // When, and what: the commit's subject is the person's words, in
        // the text's colour; how long ago is muted before it.
        if facts.committed.is_some() || facts.subject.is_some() {
            body.push(
                h_flex()
                    .debug_selector(|| "worktree-card-subject".into())
                    .gap(rems_from_px(6.))
                    .min_w_0()
                    .children(
                        facts.committed.map(|at| {
                            div().flex_none().text_color(chrome.muted).child(SharedString::from(ago(at, now)))
                        }),
                    )
                    .children(facts.subject.clone().map(|subject| {
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(chrome.text)
                            .child(SharedString::from(subject))
                    }))
                    .into_any_element(),
            );
        }
        let used = facts.used.filter(|_| facts.sessions == 0).map(|used| last_used(used, now));
        body.push(meta(path_text(path, self.host, shell), used, theme));
        let verdict = shell.folder_at(self.host, &self.root).and_then(|folder| {
            shell.judged(&folder, true).into_iter().find(|judged| judged.line.path == path).map(|j| j.verdict)
        });
        if let Some(line) = verdict.and_then(stale_line) {
            body.push(stale_note(line, &chrome));
        }
        body
    }

    fn head_body(&self, name: &str, all: bool, shell: &Shell, theme: &Theme) -> Vec<AnyElement> {
        let chrome = look::Chrome::of(theme);
        let mut body = vec![title(name, theme)];
        let path = meta(path_text(&self.root, self.host, shell), None, theme);
        let Some(folder) = shell.folder_at(self.host, &self.root) else {
            body.push(path);
            return body;
        };
        let lines = shell.worktree_lines_of(&folder, all);
        if lines.is_empty() {
            body.push(said(t!("worktree-card-head-none"), chrome.secondary));
            body.push(path);
            return body;
        }
        body.push(said(t!("worktree-card-head-worktrees", count = lines.len()), chrome.secondary));
        let working = lines.iter().filter(|line| line.sessions > 0).count();
        let asked = shell.repo_facts(self.host, &self.root).and_then(|repo| repo.whole).is_some();
        let judged = if asked { shell.judged(&folder, all) } else { Vec::new() };
        let count = |test: &dyn Fn(&shell::facts::Judged) -> bool| judged.iter().filter(|j| test(j)).count();
        let dirty = count(&|j| j.facts.changes.is_some_and(|n| n > 0));
        let unpushed = count(&|j| j.facts.unpushed.is_some_and(|n| n > 0));
        let gone = count(&|j| j.verdict == Verdict::Kept(Keep::UpstreamGone));
        let stale = count(&|j| j.verdict.offered());
        let mut chipped = Vec::new();
        let mut put = |n: usize, tone: Tone, icon: Option<&'static str>, text: String| {
            if n > 0 {
                chipped.push(
                    chip(tone, &chrome).children(icon.map(mark)).child(SharedString::from(text)).into_any_element(),
                );
            }
        };
        put(working, Tone::Busy, Some(SESSION), t!("worktree-card-head-working", count = working));
        put(dirty, Tone::Heed, Some(CHANGED), t!("worktree-card-head-dirty", count = dirty));
        put(unpushed, Tone::Heed, Some(AHEAD), t!("worktree-card-head-unpushed", count = unpushed));
        put(gone, Tone::Heed, None, t!("worktree-card-head-gone", count = gone));
        if !chipped.is_empty() {
            body.push(chips(chipped));
        }
        body.push(path);
        if !asked {
            body.push(said(t!("worktree-card-asking", host = shell.host_name(self.host)), chrome.muted));
        } else if stale > 0 {
            body.push(stale_note(t!("worktree-card-head-stale", count = stale), &chrome));
        }
        body
    }
}

fn title(name: &str, theme: &Theme) -> AnyElement {
    div()
        .text_size(rems_from_px(look::TEXT_LABEL))
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(theme.popover_foreground)
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(SharedString::from(name.to_string()))
        .into_any_element()
}

fn chips(chips: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    h_flex()
        .debug_selector(|| "worktree-card-chips".into())
        .flex_wrap()
        .gap(rems_from_px(4.))
        .children(chips)
        .into_any_element()
}

fn path_text(path: &Path, host: HostId, shell: &Shell) -> String {
    WirePath::new(path).display_from(shell.home_of(host))
}

/// Where it is and, after it, when it was last used: the quiet foot of
/// the card.
fn meta(path: String, used: Option<String>, theme: &Theme) -> AnyElement {
    v_flex()
        .text_color(theme.muted_foreground)
        .child(
            div()
                .font_family(theme.mono_font_family.clone())
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(SharedString::from(path)),
        )
        .children(used.map(|used| div().child(SharedString::from(used))))
        .into_any_element()
}

fn said(text: String, color: Hsla) -> AnyElement {
    div().text_color(color).child(SharedString::from(text)).into_any_element()
}

/// The clean-up's word on it, under a hairline: the one thing the card
/// says to do.
fn stale_note(text: String, chrome: &look::Chrome) -> AnyElement {
    h_flex()
        .debug_selector(|| "worktree-card-stale".into())
        .gap(rems_from_px(4.))
        .mt(rems_from_px(2.))
        .pt(rems_from_px(5.))
        .border_t_1()
        .border_color(chrome.edge)
        .text_color(chrome.needs_you)
        .child(mark(BROOM))
        .child(SharedString::from(text))
        .into_any_element()
}

impl Render for WorktreeCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let theme: &Theme = cx.theme();
        let body = match &self.of {
            Of::Line { path, name } => self.line_body(path, name, shell, theme),
            Of::Head { name, all } => self.head_body(name, *all, shell, theme),
        };
        // The library's tooltip, drawn the same: one kind of card over the
        // window (`component::tooltip`).
        div().child(
            v_flex()
                .debug_selector(|| "worktree-card".into())
                .m_3()
                .min_w(rems_from_px(200.))
                .max_w(rems_from_px(320.))
                .py(rems_from_px(8.))
                .px(rems_from_px(10.))
                .gap(rems_from_px(6.))
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .border_1()
                .border_color(theme.border)
                .shadow_md()
                .rounded(theme.radius)
                .text_size(rems_from_px(look::TEXT_SMALL))
                .children(body),
        )
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::Upstream;

    use super::*;

    const NOW: u64 = 1_760_000_000;

    fn facts() -> WorktreeFacts {
        WorktreeFacts {
            path: WirePath::from("/g/app-x"),
            branch: Some("x".into()),
            main: false,
            committed: Some(NOW - 3 * 86_400),
            subject: Some("Fix it".into()),
            merged: false,
            upstream: None,
            unpushed: Some(2),
            changes: Some(0),
            sessions: 0,
            used: Some(NOW - 7_200),
            locked: false,
            prunable: false,
        }
    }

    #[test]
    fn a_time_is_said_whole_in_its_unit() {
        assert_eq!(Ago::of(30), Ago::Now);
        assert_eq!(Ago::of(5 * 60), Ago::Minutes(5));
        assert_eq!(Ago::of(3 * 3600 + 59), Ago::Hours(3));
        assert_eq!(Ago::of(40 * 86_400), Ago::Days(40));
        assert_eq!(ago(NOW - 86_400, NOW), t!("worktree-ago-days", count = 1));
    }

    /// D353, D427: the chips say what git said, nothing it did not, and
    /// nothing twice — a branch tracking none says nothing of tracking,
    /// one ahead of what it tracks is not also "unpushed".
    #[test]
    fn the_card_says_what_git_said_once_and_nothing_it_did_not() {
        assert_eq!(facts_of(&facts(), true), [Fact::NotMerged, Fact::Unpushed(2), Fact::Clean]);
        let unknown = WorktreeFacts { unpushed: None, changes: None, used: None, ..facts() };
        assert_eq!(facts_of(&unknown, true), [Fact::NotMerged], "unknown is left unsaid");
        let working = WorktreeFacts { sessions: 2, merged: true, ..facts() };
        assert_eq!(facts_of(&working, false), [Fact::Merged, Fact::NoRemote, Fact::Clean, Fact::Sessions(2)]);
        let pushed = WorktreeFacts { unpushed: Some(0), ..facts() };
        assert_eq!(facts_of(&pushed, true), [Fact::NotMerged, Fact::Pushed, Fact::Clean]);
        let gone = Upstream { name: "origin/x".into(), ahead: 1, behind: 0, gone: true };
        let gone = WorktreeFacts { upstream: Some(gone), unpushed: Some(1), ..facts() };
        assert_eq!(facts_of(&gone, true), [Fact::NotMerged, Fact::Gone, Fact::Unpushed(1), Fact::Clean]);
        let both = Upstream { name: "origin/x".into(), ahead: 1, behind: 4, gone: false };
        let both = WorktreeFacts { upstream: Some(both), unpushed: Some(1), changes: Some(3), ..facts() };
        assert_eq!(
            facts_of(&both, true),
            [Fact::NotMerged, Fact::Tracks { ahead: 1, behind: 4 }, Fact::Changed(3)],
            "one ahead says it is on no remote"
        );
        let detached = WorktreeFacts { branch: None, upstream: None, ..facts() };
        assert_eq!(facts_of(&detached, true)[0], Fact::Detached);
    }
}
