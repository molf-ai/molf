//! `WorktreeFacts` (D351): what the host knows of each worktree of one
//! repository — its last commit, merged or not, its upstream, what is not
//! committed or not pushed, the sessions in it, when it was last touched —
//! for the window's card on a worktree's line and its sheet of old
//! worktrees to clean up.
//!
//! The repository-wide facts take one `for-each-ref` and a `branch
//! --merged` per merge target; each worktree then takes a `status` and a
//! `rev-list`, a few at once. Every git run has its own time limit and the
//! call one for all: a worktree on a disk that does not answer comes back
//! with what is unknown left unknown, and the answer still comes.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use molf_proto::{RepoFacts, Upstream, WirePath, Worktree, WorktreeFacts, WorktreeFailure};

use super::{
    Targets, canonical,
    git::{output_for, quiet_env},
    list,
};

/// How long one git run may take. `status` in a big worktree on a cold
/// disk takes a second or two; more than this is a disk or a repository in
/// trouble, and its worktree's facts stay unknown.
const FACT: Duration = Duration::from_secs(5);

/// How long the whole call may take: what was not looked at by then is
/// sent unknown.
const BUDGET: Duration = Duration::from_secs(20);

/// How many worktrees are looked at at once: git is mostly waiting on the
/// disk, and nineteen at once would only wait on each other.
const AT_ONCE: usize = 4;

/// One branch as `for-each-ref` says it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Branch {
    pub name: String,
    pub committed: Option<u64>,
    pub subject: String,
    pub upstream: Option<Upstream>,
}

/// The format `parse_refs` reads: fields apart by NUL, the subject last —
/// it is the one that may hold anything but a line's end.
const REFS: &str =
    "--format=%(refname:short)%00%(committerdate:unix)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(subject)";

/// `for-each-ref refs/heads` in [`REFS`]'s format.
pub(super) fn parse_refs(text: &str) -> Vec<Branch> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(5, '\0');
            let name = fields.next()?.to_string();
            let committed = fields.next()?.trim().parse().ok();
            let upstream = fields.next()?.trim().to_string();
            let track = fields.next()?.trim();
            let subject = fields.next().unwrap_or_default().to_string();
            if name.is_empty() {
                return None;
            }
            let upstream = (!upstream.is_empty()).then(|| parse_track(upstream, track));
            Some(Branch { name, committed, subject, upstream })
        })
        .collect()
}

/// `%(upstream:track,nobracket)` read: "ahead 2, behind 3", either alone,
/// "gone", or nothing when the two are the same commit.
pub(super) fn parse_track(name: String, track: &str) -> Upstream {
    let mut upstream = Upstream { name, ahead: 0, behind: 0, gone: false };
    for part in track.split(',').map(str::trim) {
        match part.split_once(' ') {
            Some(("ahead", n)) => upstream.ahead = n.trim().parse().unwrap_or(0),
            Some(("behind", n)) => upstream.behind = n.trim().parse().unwrap_or(0),
            _ if part == "gone" => upstream.gone = true,
            _ => {}
        }
    }
    upstream
}

/// The git directory of the worktree at `path`: `.git` itself in the main
/// checkout, where its `.git` file points in a linked one.
fn git_dir(path: &Path) -> Option<PathBuf> {
    let dot = path.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let pointed = Path::new(text.lines().next()?.strip_prefix("gitdir:")?.trim());
    Some(if pointed.is_absolute() { pointed.to_path_buf() } else { path.join(pointed) })
}

fn modified(path: &Path) -> Option<u64> {
    let time = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    time.duration_since(UNIX_EPOCH).ok().map(|since| since.as_secs())
}

/// When the worktree at `path` was last touched: its `HEAD` moved (a
/// commit, a checkout, a reset), its index written (an `add`), or a
/// conversation of Claude Code there wrote. `status` here takes no lock
/// and writes no index, so looking does not count as touching.
fn last_used(path: &Path, home: Option<&Path>) -> Option<u64> {
    let dir = git_dir(path);
    let head = dir.as_ref().and_then(|dir| modified(&dir.join("logs/HEAD")));
    let index = dir.as_ref().and_then(|dir| modified(&dir.join("index")));
    let talked = home.and_then(|home| crate::conversations::last_used(home, path));
    [head, index, talked].into_iter().flatten().max()
}

/// Branches merged into a merge target, by name — the targets themselves
/// left out. Each target on its own, as D317's `merged` asks: one git
/// cannot answer for — `origin/HEAD` left pointing at a branch the remote
/// renamed and a fetch pruned — says nothing of the others, where one
/// failure for all read every branch as not merged.
fn merged_branches(main: &Path, targets: &Targets, env: &crate::git::run::Env, limit: Duration) -> HashSet<String> {
    let mut merged = HashSet::new();
    for target in targets.all() {
        let Some(listed) = output_for(main, &["branch", "--format=%(refname:short)", "--merged", target], env, limit)
        else {
            tracing::debug!(repo = %main.display(), target, "no merged branches for this target");
            continue;
        };
        merged.extend(listed.lines().map(str::trim).filter(|b| !b.is_empty() && !targets.is_one(b)).map(String::from));
    }
    merged
}

/// What one worktree's own git runs say: what is not committed, what is
/// not pushed, and — on a detached `HEAD`, which `for-each-ref` does not
/// name — its last commit.
#[derive(Default)]
struct Looked {
    changes: Option<u32>,
    unpushed: Option<u32>,
    commit: Option<(u64, String)>,
}

fn look(worktree: &Worktree, remotes: bool, env: &crate::git::run::Env, deadline: Instant) -> Looked {
    let path = worktree.path.as_path();
    let limit = || deadline.saturating_duration_since(Instant::now()).min(FACT);
    let mut looked = Looked::default();
    if worktree.prunable || limit().is_zero() {
        return looked;
    }
    looked.changes = output_for(path, &["status", "--porcelain"], env, limit())
        .map(|status| status.lines().filter(|line| !line.is_empty()).count() as u32);
    if remotes && !limit().is_zero() {
        looked.unpushed = output_for(path, &["rev-list", "--count", "HEAD", "--not", "--remotes"], env, limit())
            .and_then(|count| count.trim().parse().ok());
    }
    if worktree.branch.is_none() && !limit().is_zero() {
        looked.commit = output_for(path, &["log", "-1", "--format=%ct%x00%s", "HEAD"], env, limit()).and_then(|out| {
            let (at, subject) = out.trim_end().split_once('\0')?;
            Some((at.parse().ok()?, subject.to_string()))
        });
    }
    looked
}

/// `WorktreeFacts`: the worktrees of the repository `folder` is in — those
/// at `paths`, or every one when it is empty — with what is known of each.
/// `sessions_of` counts this daemon's sessions in a worktree; `home` is
/// where Claude Code keeps its transcripts.
pub fn facts(
    folder: &Path,
    paths: &[WirePath],
    sessions_of: impl Fn(&Path) -> u32 + Sync,
    home: Option<&Path>,
) -> Result<RepoFacts, WorktreeFailure> {
    let started = Instant::now();
    let deadline = started + BUDGET;
    let listed = list(folder).ok_or_else(|| WorktreeFailure::NotARepository { path: WirePath::new(folder) })?;
    let main = listed.repo.as_path().to_path_buf();
    let env = quiet_env();
    let targets = Targets::of(&main);
    let remotes = output_for(&main, &["remote"], &env, FACT).is_some_and(|remotes| !remotes.trim().is_empty());
    let branches: HashMap<String, Branch> = output_for(&main, &["for-each-ref", REFS, "refs/heads"], &env, FACT)
        .map(|text| parse_refs(&text).into_iter().map(|branch| (branch.name.clone(), branch)).collect())
        .unwrap_or_default();
    let merged = merged_branches(&main, &targets, &env, FACT);

    let wanted: Vec<PathBuf> = paths.iter().map(|path| canonical(path.as_path())).collect();
    let worktrees: Vec<&Worktree> = listed
        .worktrees
        .iter()
        .filter(|worktree| wanted.is_empty() || wanted.iter().any(|path| path.as_path() == worktree.path.as_path()))
        .collect();

    // A few at a time, each worker taking the next. A panic in one is that
    // worktree's facts unknown, not the daemon (D343).
    let looked: Vec<Mutex<Looked>> = worktrees.iter().map(|_| Mutex::new(Looked::default())).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE.min(worktrees.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(worktree) = worktrees.get(index) else { break };
                    let found = crate::contain::contain("worktree facts", || look(worktree, remotes, &env, deadline));
                    if let (Some(found), Ok(mut slot)) = (found, looked[index].lock()) {
                        *slot = found;
                    }
                }
            });
        }
    });

    let facts = worktrees
        .iter()
        .zip(looked)
        .map(|(worktree, looked)| {
            let looked = looked.into_inner().unwrap_or_default();
            let path = worktree.path.as_path();
            let is_main = path == main.as_path();
            let branch = worktree.branch.as_ref().and_then(|name| branches.get(name));
            let (committed, subject) = match (branch, looked.commit) {
                (Some(branch), _) => (branch.committed, Some(branch.subject.clone())),
                (None, Some((at, subject))) => (Some(at), Some(subject)),
                (None, None) => (None, None),
            };
            WorktreeFacts {
                path: worktree.path.clone(),
                branch: worktree.branch.clone(),
                main: is_main,
                committed,
                subject: subject.filter(|subject| !subject.is_empty()),
                merged: !is_main && worktree.branch.as_ref().is_some_and(|name| merged.contains(name)),
                upstream: branch.and_then(|branch| branch.upstream.clone()),
                unpushed: looked.unpushed,
                changes: looked.changes,
                sessions: sessions_of(path),
                // A commit is a sign of life too: a commit made elsewhere
                // and checked out here is newer than the checkout's HEAD log
                // would say, and "used" before "committed" reads wrong.
                used: if worktree.prunable { None } else { last_used(path, home).max(committed) },
                locked: worktree.locked,
                prunable: worktree.prunable,
            }
        })
        .collect::<Vec<_>>();
    tracing::debug!(repo = %main.display(), worktrees = facts.len(), took_ms = started.elapsed().as_millis(), "worktree facts");
    Ok(RepoFacts { repo: listed.repo, default: targets.default, remotes, worktrees: facts })
}
