//! The card a worktree's line and a project's head show under the pointer
//! (D353): what the host knows of the worktree — its branch, its last
//! commit, merged or not, its upstream, what is not committed or not
//! pushed, who works there or when it was last touched, and whether the
//! clean-up would offer it — or, on a head, of its worktrees together.
//!
//! A view of its own that watches the shell: it opens at once with what is
//! kept, asks the host when that is old (`CARD_AGAIN`; a head's,
//! `HEAD_AGAIN`), and fills in when the answer comes — 330 ms away, the
//! person should not wait on a blank.

use std::path::{Path, PathBuf};

use gpui_kit::component::{ActiveTheme as _, Theme, v_flex};
use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
    prelude::*,
};
use molf_core::worktrees::{Verdict, Why};
use molf_proto::{Upstream, WirePath, WorktreeFacts};

use crate::gui::{
    look,
    scale::rems_from_px,
    shell::{
        self, Shell,
        facts::{CARD_AGAIN, HEAD_AGAIN, unix_now},
    },
    table::HostId,
};
use crate::t;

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

/// "Last commit 3 days ago", from the commit's time.
pub(crate) fn last_commit(at: u64, now: u64) -> String {
    match Ago::of(now.saturating_sub(at)) {
        Ago::Now => t!("worktree-card-commit-now"),
        Ago::Minutes(count) => t!("worktree-card-commit-minutes", count = count),
        Ago::Hours(count) => t!("worktree-card-commit-hours", count = count),
        Ago::Days(count) => t!("worktree-card-commit-days", count = count),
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

/// How a branch stands against what it tracks.
fn upstream_line(upstream: Option<&Upstream>) -> String {
    let Some(upstream) = upstream else { return t!("worktree-card-no-upstream") };
    let name = upstream.name.as_str();
    match (upstream.gone, upstream.ahead, upstream.behind) {
        (true, _, _) => t!("worktree-card-upstream-gone", upstream = name),
        (false, 0, 0) => t!("worktree-card-upstream-even", upstream = name),
        (false, ahead, 0) => t!("worktree-card-upstream-ahead", count = ahead, upstream = name),
        (false, 0, behind) => t!("worktree-card-upstream-behind", count = behind, upstream = name),
        (false, ahead, behind) => {
            t!("worktree-card-upstream-diverged", ahead = ahead, behind = behind, upstream = name)
        }
    }
}

/// What the card says of one worktree, top to bottom, each a whole
/// sentence (L5): the facts git gave, nothing for the ones it did not.
pub(crate) fn fact_lines(facts: &WorktreeFacts, default: &str, remotes: bool, now: u64) -> Vec<String> {
    let mut lines = Vec::new();
    if facts.main {
        lines.push(t!("worktree-card-main"));
    } else if facts.branch.is_some() {
        lines.push(if facts.merged {
            t!("worktree-card-merged", base = default)
        } else {
            t!("worktree-card-not-merged", base = default)
        });
    }
    if facts.branch.is_some() {
        lines.push(upstream_line(facts.upstream.as_ref()));
    }
    match (remotes, facts.unpushed) {
        (false, _) => lines.push(t!("worktree-card-no-remote")),
        (true, Some(0)) => lines.push(t!("worktree-card-pushed")),
        (true, Some(count)) => lines.push(t!("worktree-card-unpushed", count = count)),
        (true, None) => {}
    }
    match facts.changes {
        Some(0) => lines.push(t!("worktree-card-clean")),
        Some(count) => lines.push(t!("worktree-card-changes", count = count)),
        None => {}
    }
    match (facts.sessions, facts.used) {
        (0, Some(used)) => lines.push(last_used(used, now)),
        (0, None) => {}
        (count, _) => lines.push(t!("worktree-card-sessions", count = count)),
    }
    lines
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
        let mut body = vec![title(name, theme), path_line(path, self.host, shell, theme)];
        let Some(known) = shell.worktree_facts(self.host, path) else {
            body.push(said(t!("worktree-card-asking", host = shell.host_name(self.host)), chrome.muted));
            return body;
        };
        let mut facts = known.facts.clone();
        facts.sessions = facts.sessions.max(shell.working_in(self.host, path) as u32);
        if facts.branch.is_none() {
            body.push(said(t!("worktree-card-detached"), chrome.secondary));
        }
        if let Some(committed) = facts.committed {
            body.push(said(last_commit(committed, now), chrome.secondary));
        }
        if let Some(subject) = facts.subject.clone() {
            body.push(
                div()
                    .debug_selector(|| "worktree-card-subject".into())
                    .pl(rems_from_px(8.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_color(chrome.text)
                    .child(SharedString::from(subject))
                    .into_any_element(),
            );
        }
        let (default, remotes) = shell
            .repo_facts(self.host, &self.root)
            .map(|repo| (repo.default.clone(), repo.remotes))
            .unwrap_or_default();
        for line in fact_lines(&facts, &default, remotes, now) {
            body.push(said(line, chrome.secondary));
        }
        let verdict = shell
            .list_folders()
            .into_iter()
            .find(|folder| folder.host == self.host && folder.root.as_deref() == Some(self.root.as_path()))
            .and_then(|folder| {
                shell.judged(&folder, true).into_iter().find(|judged| judged.line.path == path).map(|j| j.verdict)
            });
        if let Some(line) = verdict.and_then(stale_line) {
            body.push(said(line, chrome.needs_you));
        }
        body
    }

    fn head_body(&self, name: &str, all: bool, shell: &Shell, theme: &Theme) -> Vec<AnyElement> {
        let chrome = look::Chrome::of(theme);
        let mut body = vec![title(name, theme), path_line(&self.root, self.host, shell, theme)];
        let Some(folder) = shell
            .list_folders()
            .into_iter()
            .find(|folder| folder.host == self.host && folder.root.as_deref() == Some(self.root.as_path()))
        else {
            return body;
        };
        let lines = shell.worktree_lines_of(&folder, all);
        if lines.is_empty() {
            body.push(said(t!("worktree-card-head-none"), chrome.secondary));
            return body;
        }
        body.push(said(t!("worktree-card-head-worktrees", count = lines.len()), chrome.secondary));
        let working = lines.iter().filter(|line| line.sessions > 0).count();
        if working > 0 {
            body.push(said(t!("worktree-card-head-working", count = working), chrome.secondary));
        }
        if shell.repo_facts(self.host, &self.root).and_then(|repo| repo.whole).is_none() {
            body.push(said(t!("worktree-card-asking", host = shell.host_name(self.host)), chrome.muted));
            return body;
        }
        let judged = shell.judged(&folder, all);
        let dirty = judged.iter().filter(|j| j.facts.changes.is_some_and(|n| n > 0)).count();
        if dirty > 0 {
            body.push(said(t!("worktree-card-head-dirty", count = dirty), chrome.secondary));
        }
        let stale = judged.iter().filter(|j| j.verdict.offered()).count();
        if stale > 0 {
            body.push(said(t!("worktree-card-head-stale", count = stale), chrome.needs_you));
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

fn path_line(path: &Path, host: HostId, shell: &Shell, theme: &Theme) -> AnyElement {
    div()
        .font_family(theme.mono_font_family.clone())
        .text_color(theme.muted_foreground)
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(SharedString::from(WirePath::new(path).display_from(shell.home_of(host))))
        .into_any_element()
}

fn said(text: String, color: gpui_kit::Hsla) -> AnyElement {
    div().text_color(color).child(SharedString::from(text)).into_any_element()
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
                .max_w(rems_from_px(320.))
                .py(rems_from_px(6.))
                .px(rems_from_px(10.))
                .gap(rems_from_px(3.))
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
        assert_eq!(last_commit(NOW - 86_400, NOW), t!("worktree-card-commit-days", count = 1));
    }

    #[test]
    fn the_card_says_what_git_said_and_nothing_it_did_not() {
        let lines = fact_lines(&facts(), "origin/main", true, NOW);
        assert_eq!(
            lines,
            [
                t!("worktree-card-not-merged", base = "origin/main"),
                t!("worktree-card-no-upstream"),
                t!("worktree-card-unpushed", count = 2),
                t!("worktree-card-clean"),
                t!("worktree-card-used-hours", count = 2),
            ]
        );
        let unknown = WorktreeFacts { unpushed: None, changes: None, used: None, ..facts() };
        assert_eq!(fact_lines(&unknown, "origin/main", true, NOW).len(), 2, "unknown is left unsaid");
        let working = WorktreeFacts { sessions: 2, ..facts() };
        assert!(fact_lines(&working, "main", false, NOW).contains(&t!("worktree-card-sessions", count = 2)));
        assert!(fact_lines(&working, "main", false, NOW).contains(&t!("worktree-card-no-remote")));
        let gone = Upstream { name: "origin/x".into(), ahead: 1, behind: 0, gone: true };
        assert_eq!(upstream_line(Some(&gone)), t!("worktree-card-upstream-gone", upstream = "origin/x"));
        let both = Upstream { name: "origin/x".into(), ahead: 1, behind: 4, gone: false };
        assert_eq!(
            upstream_line(Some(&both)),
            t!("worktree-card-upstream-diverged", ahead = 1, behind = 4, upstream = "origin/x")
        );
    }
}
