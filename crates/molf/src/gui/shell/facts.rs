//! What each host said of its repositories' worktrees (D351), kept by the
//! window: a worktree's card reads it, the clean-up sheet and the "N old"
//! on a project's head judge by it (D352).
//!
//! Git runs in every worktree for it, so nothing asks on a timer. A card
//! asks for its own worktree when what is kept is older than
//! [`CARD_AGAIN`]; the sheet asks for every one as it opens; and a
//! `Worktrees` answer — which comes when the person comes back to a window,
//! connects or makes a worktree — asks for the whole repository when what
//! is kept of it is older than [`HEAD_AGAIN`], so the head's count is
//! never older than the person's last look plus that.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui_kit::Context;
use molf_core::worktrees::{Verdict, verdict};
use molf_proto::{Call, CallResult, RepoFacts, WirePath, WorktreeFacts};

use crate::gui::{
    shell::{
        Shell,
        projects::{ListFolder, WorktreeLine},
    },
    table::HostId,
};

/// How old a worktree's facts may be when its card opens.
pub(in crate::gui) const CARD_AGAIN: Duration = Duration::from_secs(60);

/// How old a repository's facts may be when its worktrees are listed
/// again, before they are asked for anew.
pub(in crate::gui) const HEAD_AGAIN: Duration = Duration::from_secs(10 * 60);

/// One worktree's facts and when they came.
#[derive(Debug, Clone)]
pub struct Known {
    pub facts: WorktreeFacts,
    /// The main checkout of its repository.
    pub repo: PathBuf,
    pub at: Instant,
}

/// What is kept of one repository, by the folder of the list it was
/// asked about.
#[derive(Debug, Clone, Default)]
pub struct Repo {
    /// What a branch is merged into: `origin/main`.
    pub default: String,
    pub remotes: bool,
    /// When every worktree of it was last asked about; an answer that
    /// failed counts too, so a host that cannot say is not asked again
    /// with every list.
    pub whole: Option<Instant>,
}

#[derive(Default)]
pub(in crate::gui) struct Facts {
    by_path: HashMap<(HostId, PathBuf), Known>,
    repos: HashMap<(HostId, PathBuf), Repo>,
    /// Asked and not answered, by host and the repository's folder or the
    /// one worktree asked: the same question is not asked twice at once.
    asking: HashSet<(HostId, PathBuf)>,
}

impl Facts {
    /// A host out of the window, or away.
    pub(in crate::gui) fn forget(&mut self, host: HostId) {
        self.by_path.retain(|(h, _), _| *h != host);
        self.repos.retain(|(h, _), _| *h != host);
        self.asking.retain(|(h, _)| *h != host);
    }
}

/// A worktree of a folder's list with its facts and what the clean-up makes
/// of it (D352).
#[derive(Debug, Clone)]
pub struct Judged {
    pub line: WorktreeLine,
    pub facts: WorktreeFacts,
    pub verdict: Verdict,
}

/// Now, as the facts count time: seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl Shell {
    /// What `host` last said of the worktree at `path`, and when.
    pub fn worktree_facts(&self, host: HostId, path: &Path) -> Option<&Known> {
        self.facts.by_path.get(&(host, path.to_path_buf()))
    }

    /// What is kept of the repository of the folder at `root`.
    pub fn repo_facts(&self, host: HostId, root: &Path) -> Option<&Repo> {
        self.facts.repos.get(&(host, root.to_path_buf()))
    }

    /// Ask `host` about the worktrees of the repository `root` is in: those
    /// at `paths`, or every one when it is empty. Not while the same is
    /// asked already, nor of a host not connected.
    pub fn ask_facts(&mut self, host: HostId, root: PathBuf, paths: Vec<PathBuf>, _: &mut Context<Self>) {
        let whole = paths.is_empty();
        let key = (host, paths.first().cloned().unwrap_or_else(|| root.clone()));
        if !self.connected_to(host) || !self.facts.asking.insert(key.clone()) {
            return;
        }
        let call =
            Call::WorktreeFacts { folder: WirePath::new(&root), paths: paths.iter().map(WirePath::new).collect() };
        self.request(host, call, move |shell, result, cx| {
            shell.facts.asking.remove(&key);
            shell.take_facts(host, &root, result, whole, cx);
        });
    }

    /// An answer to `WorktreeFacts` about the folder at `root` kept —
    /// every worktree's with `whole` — and whether it was one.
    pub fn take_facts(
        &mut self,
        host: HostId,
        root: &Path,
        result: CallResult,
        whole: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = cx.background_executor().now();
        cx.notify();
        match result {
            CallResult::WorktreeFacts(repo) => {
                self.keep_facts(host, root, repo, whole, now);
                true
            }
            other => {
                tracing::debug!(%host, root = %root.display(), "no worktree facts: {other:?}");
                if whole {
                    self.facts.repos.entry((host, root.to_path_buf())).or_default().whole = Some(now);
                }
                false
            }
        }
    }

    fn keep_facts(&mut self, host: HostId, root: &Path, repo: RepoFacts, whole: bool, now: Instant) {
        let kept = self.facts.repos.entry((host, root.to_path_buf())).or_default();
        kept.default = repo.default;
        kept.remotes = repo.remotes;
        if whole {
            kept.whole = Some(now);
            // A worktree of this repository gone since is gone from what
            // is known; another repository's stays.
            let listed: HashSet<PathBuf> = repo.worktrees.iter().map(|w| w.path.as_path().to_path_buf()).collect();
            let main = repo.repo.as_path();
            self.facts.by_path.retain(|(h, path), known| *h != host || known.repo != main || listed.contains(path));
        }
        let main = repo.repo.as_path().to_path_buf();
        for facts in repo.worktrees {
            let path = facts.path.as_path().to_path_buf();
            self.facts.by_path.insert((host, path), Known { facts, repo: main.clone(), at: now });
        }
    }

    /// A worktree removed or made again here: what was known of it is not
    /// so any more.
    pub fn forget_facts(&mut self, host: HostId, path: &Path) {
        self.facts.by_path.remove(&(host, path.to_path_buf()));
    }

    /// After a `Worktrees` answer: the repositories of `host` whose facts
    /// are older than [`HEAD_AGAIN`] asked anew, for the heads' counts —
    /// unless `sidebar.stale_days` is 0, which asks nothing ahead of a look.
    pub(in crate::gui) fn facts_ahead(&mut self, host: HostId, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.settings().sidebar.stale_days == 0 {
            return;
        }
        let now = cx.background_executor().now();
        for root in roots {
            let fresh = self
                .repo_facts(host, &root)
                .and_then(|repo| repo.whole)
                .is_some_and(|at| now.saturating_duration_since(at) < HEAD_AGAIN);
            if !fresh {
                self.ask_facts(host, root, Vec::new(), cx);
            }
        }
    }

    /// How many of this window's sessions work in the worktree at `path` of
    /// `host` now: what the window knows newer than any answer.
    pub fn working_in(&self, host: HostId, path: &Path) -> usize {
        self.sessions_of(host)
            .iter()
            .filter(|info| {
                info.repo.as_ref().is_some_and(|repo| repo.worktree.as_path() == path)
                    || info.cwd.as_path().starts_with(path)
            })
            .count()
    }

    /// The folder of the list at `root` on `host`, as it is drawn now.
    pub fn folder_at(&self, host: HostId, root: &Path) -> Option<ListFolder> {
        self.list_folders().into_iter().find(|folder| folder.host == host && folder.root.as_deref() == Some(root))
    }

    /// The worktree lines of `folder` (a tool's own too with `all`) whose
    /// facts are known, with what the clean-up makes of each now.
    pub fn judged(&self, folder: &ListFolder, all: bool) -> Vec<Judged> {
        let Some(root) = folder.root.as_deref() else { return Vec::new() };
        let remotes = self.repo_facts(folder.host, root).is_some_and(|repo| repo.remotes);
        let (now, days) = (unix_now(), self.settings().sidebar.stale_days);
        self.worktree_lines_of(folder, all)
            .into_iter()
            .filter_map(|line| {
                let mut facts = self.worktree_facts(folder.host, &line.path)?.facts.clone();
                // The window's own count is the newer one.
                facts.sessions = facts.sessions.max(line.sessions as u32);
                let verdict = verdict(&facts, remotes, now, days);
                Some(Judged { line, facts, verdict })
            })
            .collect()
    }

    /// The worktrees of `folder` the clean-up would offer now: the head's
    /// "N old" and the lines' marks (D352). None when
    /// `sidebar.stale_days` is 0.
    pub fn stale_paths(&self, folder: &ListFolder, all: bool) -> HashSet<PathBuf> {
        if self.settings().sidebar.stale_days == 0 {
            return HashSet::new();
        }
        self.judged(folder, all).into_iter().filter(|judged| judged.verdict.offered()).map(|j| j.line.path).collect()
    }
}
