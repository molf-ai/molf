//! Which worktrees of a repository are old enough to clean up (D352): a
//! rule over what the host said of each (`WorktreeFacts`, D351), the
//! same for the window's hint and sheet and, later, the phone's. Time
//! comes in as a number, as everywhere in this crate.
//!
//! A worktree is offered when its work is safe elsewhere and nobody has
//! touched it for a while: its branch merged and a day gone by, or nothing
//! committed or touched for `days` with every commit on a remote. What
//! would lose or stop something — changes not committed, sessions — is
//! shown and never ticked; what keeps its branch anyway — commits not
//! pushed, an upstream gone, no remote — is shown unticked, for the
//! person to decide. What git did not say in time is never good news.

use std::path::{Component, Path};

use molf_proto::WorktreeFacts;

const DAY: u64 = 24 * 60 * 60;

/// How long a merged branch's worktree is left alone after it was last
/// touched. A branch with no commit of its own is an ancestor of the
/// default branch and reads as merged the moment it is made: without
/// this, a worktree made a minute ago for a new task would be offered.
pub const GRACE: u64 = DAY;

/// What the clean-up makes of one worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Offered, ticked.
    Stale(Why),
    /// Old, and something says to look first: shown with why, unticked.
    Kept(Keep),
    /// In use lately: not offered.
    Fresh,
    /// Never offered: the main checkout, one git keeps locked or would
    /// prune, Claude Code's own (D317).
    Excluded,
}

/// Why a worktree is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Its branch is merged: its commits are in the default branch, and
    /// the removal deletes the branch too.
    Merged,
    /// Nothing committed or touched for this many days, every commit on a
    /// remote.
    Idle { days: u64 },
}

/// Why an old worktree is shown but not ticked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Changes not committed: removing it would lose them.
    Dirty,
    /// Sessions work in it: removing it would stop them.
    Sessions,
    /// Commits no remote has. The removal keeps a branch that is not
    /// merged, so nothing is lost, but they were never pushed.
    Unpushed,
    /// Its upstream is gone from the remote — often merged by squash and
    /// deleted there.
    UpstreamGone,
    /// The repository has no remote: nothing says the commits are
    /// anywhere else.
    NoRemote,
    /// Git did not say in time.
    Unknown,
}

impl Keep {
    /// Whether the person may tick it anyway. Changes and sessions are
    /// for "Remove worktree…" alone, which says what goes and asks.
    pub fn tickable(self) -> bool {
        !matches!(self, Keep::Dirty | Keep::Sessions)
    }
}

impl Verdict {
    /// Ticked when the sheet opens.
    pub fn offered(self) -> bool {
        matches!(self, Verdict::Stale(_))
    }

    /// Shown in the sheet at all.
    pub fn listed(self) -> bool {
        matches!(self, Verdict::Stale(_) | Verdict::Kept(_))
    }

    /// May be ticked.
    pub fn tickable(self) -> bool {
        match self {
            Verdict::Stale(_) => true,
            Verdict::Kept(keep) => keep.tickable(),
            Verdict::Fresh | Verdict::Excluded => false,
        }
    }
}

/// Claude Code's own worktree (`.claude/worktrees/*`): its to clean up.
pub fn claude_own(path: &Path) -> bool {
    let parts: Vec<Component> = path.components().collect();
    parts.windows(2).any(|pair| pair[0].as_os_str() == ".claude" && pair[1].as_os_str() == "worktrees")
}

/// The verdict on `facts` at `now` (seconds since the Unix epoch), in a
/// repository with a remote or without (`remotes`), with `days` of
/// nothing before an unmerged worktree is old; 0 turns that rule off.
pub fn verdict(facts: &WorktreeFacts, remotes: bool, now: u64, days: u16) -> Verdict {
    if facts.main || facts.locked || facts.prunable || claude_own(facts.path.as_path()) {
        return Verdict::Excluded;
    }
    // The last sign of life: a commit, a checkout, the index, a
    // conversation. None known is not "long ago".
    let Some(last) = facts.used.into_iter().chain(facts.committed).max() else { return Verdict::Fresh };
    let age = now.saturating_sub(last);
    let idle = u64::from(days) * DAY;
    let why = if facts.merged && facts.branch.is_some() && age >= GRACE {
        Why::Merged
    } else if days > 0 && age >= idle {
        Why::Idle { days: age / DAY }
    } else {
        return Verdict::Fresh;
    };
    if facts.sessions > 0 {
        return Verdict::Kept(Keep::Sessions);
    }
    match facts.changes {
        None => return Verdict::Kept(Keep::Unknown),
        Some(0) => {}
        Some(_) => return Verdict::Kept(Keep::Dirty),
    }
    if why == Why::Merged {
        return Verdict::Stale(why);
    }
    if !remotes {
        return Verdict::Kept(Keep::NoRemote);
    }
    if facts.upstream.as_ref().is_some_and(|upstream| upstream.gone) {
        return Verdict::Kept(Keep::UpstreamGone);
    }
    match facts.unpushed {
        None => Verdict::Kept(Keep::Unknown),
        Some(0) => Verdict::Stale(why),
        Some(_) => Verdict::Kept(Keep::Unpushed),
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::{Upstream, WirePath};

    use super::*;

    const NOW: u64 = 1_760_000_000;

    /// A clean, pushed, unmerged worktree, last touched `days_ago`.
    fn touched(days_ago: u64) -> WorktreeFacts {
        WorktreeFacts {
            path: WirePath::from("/g/app-x"),
            branch: Some("x".into()),
            main: false,
            committed: Some(NOW - days_ago * DAY),
            subject: Some("x".into()),
            merged: false,
            upstream: Some(Upstream { name: "origin/x".into(), ahead: 0, behind: 0, gone: false }),
            unpushed: Some(0),
            changes: Some(0),
            sessions: 0,
            used: Some(NOW - days_ago * DAY),
            locked: false,
            prunable: false,
        }
    }

    #[test]
    fn a_merged_worktree_is_offered_once_a_day_has_gone_by() {
        let merged = WorktreeFacts { merged: true, ..touched(2) };
        assert_eq!(verdict(&merged, true, NOW, 14), Verdict::Stale(Why::Merged));
        let made_today = WorktreeFacts { merged: true, used: Some(NOW - 600), ..touched(30) };
        assert_eq!(verdict(&made_today, true, NOW, 14), Verdict::Fresh, "a new branch reads as merged");
        let unpushed = WorktreeFacts { merged: true, unpushed: Some(3), ..touched(2) };
        assert_eq!(verdict(&unpushed, true, NOW, 14), Verdict::Stale(Why::Merged), "merged: its commits are home");
        let detached = WorktreeFacts { merged: true, branch: None, ..touched(2) };
        assert_eq!(verdict(&detached, true, NOW, 14), Verdict::Fresh, "no branch, nothing merged");
    }

    #[test]
    fn an_unmerged_worktree_is_offered_after_days_of_nothing_with_every_commit_pushed() {
        assert_eq!(verdict(&touched(20), true, NOW, 14), Verdict::Stale(Why::Idle { days: 20 }));
        assert_eq!(verdict(&touched(10), true, NOW, 14), Verdict::Fresh);
        assert_eq!(verdict(&touched(400), true, NOW, 0), Verdict::Fresh, "0 turns the rule off");
        let used_lately = WorktreeFacts { used: Some(NOW - DAY), ..touched(60) };
        assert_eq!(verdict(&used_lately, true, NOW, 14), Verdict::Fresh, "a conversation there yesterday");
        let unknown_age = WorktreeFacts { used: None, committed: None, ..touched(60) };
        assert_eq!(verdict(&unknown_age, true, NOW, 14), Verdict::Fresh, "not known is not long ago");
    }

    #[test]
    fn what_would_lose_or_stop_something_is_kept_and_cannot_be_ticked() {
        let dirty = WorktreeFacts { changes: Some(2), merged: true, ..touched(30) };
        assert_eq!(verdict(&dirty, true, NOW, 14), Verdict::Kept(Keep::Dirty));
        let working = WorktreeFacts { sessions: 1, ..touched(30) };
        assert_eq!(verdict(&working, true, NOW, 14), Verdict::Kept(Keep::Sessions));
        assert!(!verdict(&dirty, true, NOW, 14).tickable() && !verdict(&working, true, NOW, 14).tickable());
        let unknown = WorktreeFacts { changes: None, ..touched(30) };
        assert_eq!(verdict(&unknown, true, NOW, 14), Verdict::Kept(Keep::Unknown), "git said nothing in time");
        assert!(verdict(&unknown, true, NOW, 14).tickable());
    }

    #[test]
    fn what_keeps_its_branch_anyway_is_shown_unticked() {
        let unpushed = WorktreeFacts { unpushed: Some(2), ..touched(30) };
        assert_eq!(verdict(&unpushed, true, NOW, 14), Verdict::Kept(Keep::Unpushed));
        let gone = Upstream { name: "origin/x".into(), ahead: 0, behind: 0, gone: true };
        let squashed = WorktreeFacts { upstream: Some(gone), ..touched(30) };
        assert_eq!(verdict(&squashed, true, NOW, 14), Verdict::Kept(Keep::UpstreamGone));
        let local = WorktreeFacts { unpushed: None, upstream: None, ..touched(30) };
        assert_eq!(verdict(&local, false, NOW, 14), Verdict::Kept(Keep::NoRemote));
        let unknown = WorktreeFacts { unpushed: None, ..touched(30) };
        assert_eq!(verdict(&unknown, true, NOW, 14), Verdict::Kept(Keep::Unknown));
        for verdict in [Verdict::Kept(Keep::Unpushed), Verdict::Kept(Keep::NoRemote)] {
            assert!(verdict.listed() && verdict.tickable() && !verdict.offered());
        }
    }

    #[test]
    fn the_main_checkout_and_the_tools_own_are_never_offered() {
        let old = touched(300);
        for facts in [
            WorktreeFacts { main: true, ..old.clone() },
            WorktreeFacts { locked: true, ..old.clone() },
            WorktreeFacts { prunable: true, ..old.clone() },
            WorktreeFacts { path: WirePath::from("/g/app/.claude/worktrees/wf_1"), ..old.clone() },
        ] {
            assert_eq!(verdict(&facts, true, NOW, 14), Verdict::Excluded, "{facts:?}");
        }
        assert!(!claude_own(Path::new("/home/u/.claude/projects")));
    }
}
