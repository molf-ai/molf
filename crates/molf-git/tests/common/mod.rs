//! A repository in a temp dir, a service over a real watcher, and the events
//! it published. Real `git`, real inotify.

#![allow(dead_code)]

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use molf_git::{CommitRequest, Expected, GitEvent, GitPolicy, GitService, StageRequest};
use molf_proto::{Freshness, GitOperation, GitOutcome, GitStatusInfo};
use molf_watch::{WatchMode, Watcher};

pub const PATIENCE: Duration = Duration::from_secs(15);

pub fn wait<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub struct Repo {
    pub temp: tempfile::TempDir,
    pub root: PathBuf,
}

impl Repo {
    /// An empty repository on an unborn `main`.
    pub fn unborn() -> Self {
        let temp = tempfile::tempdir().unwrap();
        // Canonical: on some systems the temp dir is reached through a link,
        // and git reports what it resolved.
        let root = temp.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        init(&root);
        Self { temp, root }
    }

    /// One commit with `base.txt` in it.
    pub fn new() -> Self {
        let repo = Self::unborn();
        repo.write("base.txt", "base\n");
        repo.git(&["add", "--", "base.txt"]);
        repo.git(&["commit", "-q", "-m", "base"]);
        repo
    }

    pub fn path(&self, name: impl AsRef<Path>) -> PathBuf {
        self.root.join(name)
    }

    pub fn write(&self, name: impl AsRef<Path>, content: impl AsRef<[u8]>) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    pub fn git(&self, args: &[&str]) -> Output {
        git(&self.root, args)
    }

    pub fn git_ok(&self, args: &[&str]) -> bool {
        try_git(&self.root, args).status.success()
    }

    pub fn out(&self, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.git(args).stdout).trim().to_string()
    }

    pub fn head(&self) -> String {
        self.out(&["rev-parse", "HEAD"])
    }

    /// What the index holds for a path: `(mode, content)`.
    pub fn staged(&self, name: impl AsRef<OsStr>) -> Option<(String, Vec<u8>)> {
        let listing = Command::new("git")
            .current_dir(&self.root)
            .args(["--literal-pathspecs", "ls-files", "-s", "-z", "--"])
            .arg(name.as_ref())
            .output()
            .unwrap();
        let record = listing.stdout.split(|b| *b == 0).next().filter(|r| !r.is_empty())?;
        let head = String::from_utf8_lossy(&record[..record.iter().position(|b| *b == b'\t')?]).into_owned();
        let mut fields = head.split(' ');
        let (mode, oid) = (fields.next()?.to_string(), fields.next()?.to_string());
        let blob = self.git(&["cat-file", "blob", &oid]).stdout;
        Some((mode, blob))
    }

    /// Names with staged changes, as bytes.
    pub fn staged_names(&self) -> Vec<Vec<u8>> {
        let out = self.git(&["diff", "--cached", "--name-only", "-z"]).stdout;
        out.split(|b| *b == 0).filter(|r| !r.is_empty()).map(<[u8]>::to_vec).collect()
    }

    pub fn hook(&self, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.root.join(".git/hooks").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Everything a person's global config could bend is pinned in the
/// repository's own config, which wins: signing, hooks elsewhere, line endings.
pub fn init(root: &Path) {
    git(root, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.fsmonitor", "false"),
    ] {
        git(root, &["config", key, value]);
    }
    let hooks = root.join(".git/hooks");
    git(root, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
}

pub fn try_git(root: &Path, args: &[&str]) -> Output {
    Command::new("git").current_dir(root).args(args).output().expect("git")
}

pub fn git(root: &Path, args: &[&str]) -> Output {
    let output = try_git(root, args);
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    output
}

#[derive(Default)]
pub struct Heard {
    events: Mutex<Vec<GitEvent>>,
}

impl Heard {
    pub fn statuses(&self, root: &Path) -> Vec<GitStatusInfo> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                GitEvent::Status(status) if status.root.as_path() == root => Some(status.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn operations(&self, id: &str) -> Vec<GitOperation> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                GitEvent::Operation(operation) if operation.operation_id == id => Some(operation.clone()),
                _ => None,
            })
            .collect()
    }
}

pub struct Bench {
    pub watcher: Arc<Watcher>,
    pub service: Arc<GitService>,
    pub heard: Arc<Heard>,
}

impl Bench {
    pub fn new() -> Self {
        Self::with(GitPolicy::default(), WatchMode::Auto)
    }

    pub fn with(policy: GitPolicy, mode: WatchMode) -> Self {
        let watcher = Watcher::new(mode);
        let heard = Arc::new(Heard::default());
        let sink = heard.clone();
        let service =
            GitService::new(watcher.clone(), policy, Arc::new(move |event| sink.events.lock().unwrap().push(event)));
        Self { watcher, service, heard }
    }

    /// The latest published status once it satisfies `wanted`.
    pub fn status(&self, root: &Path, what: &str, wanted: impl Fn(&GitStatusInfo) -> bool) -> GitStatusInfo {
        wait(what, || self.service.last_status(root).filter(|status| wanted(status)))
    }

    /// Fresh, and nothing owed: no run in flight, none about to start.
    pub fn settled(&self, root: &Path) -> GitStatusInfo {
        wait("the status to settle", || {
            let before = self.service.stats();
            let status = self.service.last_status(root).filter(|status| status.freshness == Freshness::Fresh)?;
            std::thread::sleep(Duration::from_millis(700));
            let after = self.service.stats();
            let still = self.service.last_status(root)?;
            (before == after && still == status).then_some(status)
        })
    }

    pub fn finished(&self, id: &str) -> GitOutcome {
        wait("the operation to finish", || {
            self.service
                .outcome(id)
                .map(|operation| operation.outcome)
                .filter(|outcome| *outcome != GitOutcome::Running)
        })
    }

    pub fn stage_listed(&self, id: &str, status: &GitStatusInfo, paths: &[&Path]) -> GitOutcome {
        self.service.stage(listed(id, status, paths)).expect("accepted");
        self.finished(id)
    }

    pub fn unstage_listed(&self, id: &str, status: &GitStatusInfo, paths: &[&Path]) -> GitOutcome {
        self.service.unstage(listed(id, status, paths)).expect("accepted");
        self.finished(id)
    }

    pub fn commit(&self, id: &str, status: &GitStatusInfo, message: &str) -> GitOutcome {
        self.service.commit(commit_request(id, status, message)).expect("accepted");
        self.finished(id)
    }
}

pub fn listed(id: &str, status: &GitStatusInfo, paths: &[&Path]) -> StageRequest {
    StageRequest {
        operation_id: id.to_string(),
        root: status.root.as_path().to_path_buf(),
        identity: status.identity.clone(),
        paths: paths.iter().map(|path| path.to_path_buf()).collect(),
        expected: Expected::StatusRevision(status.revision),
    }
}

pub fn reviewed(id: &str, status: &GitStatusInfo, path: &str, hash: String) -> StageRequest {
    StageRequest {
        operation_id: id.to_string(),
        root: status.root.as_path().to_path_buf(),
        identity: status.identity.clone(),
        paths: vec![PathBuf::from(path)],
        expected: Expected::Content(vec![(PathBuf::from(path), hash)]),
    }
}

pub fn commit_request(id: &str, status: &GitStatusInfo, message: &str) -> CommitRequest {
    CommitRequest {
        operation_id: id.to_string(),
        root: status.root.as_path().to_path_buf(),
        identity: status.identity.clone(),
        message: message.to_string(),
        expected_head: status.head.clone(),
        expected_index: status.index_version.clone(),
    }
}

pub fn entry<'a>(status: &'a GitStatusInfo, name: &str) -> &'a molf_proto::GitEntry {
    status
        .entries
        .iter()
        .find(|entry| entry.path.as_path() == Path::new(name))
        .unwrap_or_else(|| panic!("no entry {name:?} in {:?}", status.entries))
}

pub fn has_entry(status: &GitStatusInfo, name: &str) -> bool {
    status.entries.iter().any(|entry| entry.path.as_path() == Path::new(name))
}
