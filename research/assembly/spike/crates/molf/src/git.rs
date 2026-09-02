//! Git as a core service: `git` in a background thread, results as events.
//!
//! Only status, stage and unstage — enough to know whether the panel and the
//! sidebar counters can live on a service like this. The branch never comes
//! from here: the model reads it from `.git` directly, for every cwd change.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{Sender, channel},
    thread,
    time::Instant,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    /// The index column of `git status --porcelain`.
    pub index: char,
    /// The worktree column.
    pub worktree: char,
}

impl Entry {
    pub fn staged(&self) -> bool {
        !matches!(self.index, ' ' | '?' | '!')
    }

    pub fn unstaged(&self) -> bool {
        !matches!(self.worktree, ' ' | '!')
    }
}

#[derive(Debug, Clone)]
pub struct Status {
    pub branch: String,
    pub entries: Vec<Entry>,
    pub took_ms: f64,
    pub at: Instant,
}

impl Status {
    pub fn staged(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.staged())
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.unstaged())
    }
}

pub enum Request {
    Status(PathBuf),
    Stage(PathBuf, String),
    Unstage(PathBuf, String),
    Commit(PathBuf, String),
}

/// Start the thread. Results go to `deliver` as (worktree root, status).
pub fn start(deliver: impl Fn(PathBuf, Status) + Send + 'static) -> Sender<Request> {
    let (sender, receiver) = channel::<Request>();
    thread::Builder::new()
        .name("git".into())
        .spawn(move || {
            for request in receiver {
                let root = match request {
                    Request::Status(root) => root,
                    Request::Stage(root, path) => {
                        let _ = git(&root, &["add", "--", &path]);
                        root
                    }
                    Request::Unstage(root, path) => {
                        let _ = git(&root, &["restore", "--staged", "--", &path]);
                        root
                    }
                    Request::Commit(root, message) => {
                        let _ = git(&root, &["commit", "-q", "-m", &message]);
                        root
                    }
                };
                if let Some(status) = status(&root) {
                    deliver(root, status);
                }
            }
        })
        .expect("git thread");
    sender
}

fn git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
    output.status.success().then_some(output.stdout)
}

fn status(root: &Path) -> Option<Status> {
    let started = Instant::now();
    let out = git(root, &["status", "--porcelain=v1", "-z", "-b", "--untracked-files=normal"])?;
    let took_ms = started.elapsed().as_secs_f64() * 1000.0;
    Some(parse(&out, took_ms))
}

fn parse(out: &[u8], took_ms: f64) -> Status {
    let mut branch = String::new();
    let mut entries = Vec::new();
    let mut records = out.split(|b| *b == 0).map(|r| String::from_utf8_lossy(r).into_owned());
    while let Some(record) = records.next() {
        if let Some(head) = record.strip_prefix("## ") {
            branch = head.split("...").next().unwrap_or(head).to_string();
            continue;
        }
        let mut chars = record.chars();
        let (Some(index), Some(worktree)) = (chars.next(), chars.next()) else { continue };
        let path = record.get(3..).unwrap_or("").to_string();
        if path.is_empty() {
            continue;
        }
        // A rename carries the original path as the next record.
        if matches!(index, 'R' | 'C') || matches!(worktree, 'R' | 'C') {
            records.next();
        }
        entries.push(Entry { path, index, worktree });
    }
    Status { branch, entries, took_ms, at: Instant::now() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_v1_parses_branch_and_columns() {
        let out = b"## main...origin/main [ahead 1]\0M  a.rs\0 M b.rs\0?? c.rs\0R  new.rs\0old.rs\0";
        let status = parse(out, 0.0);
        assert_eq!(status.branch, "main");
        let paths: Vec<&str> = status.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, vec!["a.rs", "b.rs", "c.rs", "new.rs"]);
        assert_eq!(status.staged().count(), 2);
        assert_eq!(status.unstaged().count(), 2);
    }
}
