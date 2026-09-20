//! The person's `keymap.json` as the window holds it: what is loaded now, the
//! reaction to the file changing, and the only way the interface writes to it.
//! The discipline is the settings' (S7–S11), and so is the writer.

use std::{
    io,
    path::{Path, PathBuf},
};

use molf_settings::{Content, Platform, ReplaceError, file};

use crate::{
    edit::{self, Change, EditError},
    load::{self, Loaded, Problem, ProblemKind, USER_FILE},
};

/// Why a change was not written. In every case the file is what it was.
#[derive(Debug)]
pub enum ApplyError {
    /// The file is not the revision the change was made against; `Keymap` now
    /// holds what is there.
    Conflict,
    /// The file is not JSONC right now; somebody is typing in it.
    Broken(Problem),
    /// The change would add a row the loader rejects — an unknown command, a
    /// key that is not a key. A *conflict* is not a reason to refuse: it is
    /// written, and shown (K13).
    Invalid(Vec<Problem>),
    Edit(EditError),
    /// The write failed. Never reported as saved.
    Io(io::Error),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplyError::Conflict => write!(f, "the file changed since it was read"),
            ApplyError::Broken(problem) => write!(f, "the file cannot be parsed: {problem}"),
            ApplyError::Invalid(problems) => {
                write!(f, "the change is not valid")?;
                problems
                    .iter()
                    .try_for_each(|problem| write!(f, "; {}", problem.message))
            }
            ApplyError::Edit(error) => write!(f, "{error}"),
            ApplyError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApplyError {}

pub struct Keymap {
    path: PathBuf,
    platform: Platform,
    revision: String,
    /// The last text that was a keymap file. While the file on disk is broken
    /// — a person is half way through a line — this is what stays bound (S7).
    last_valid: Option<String>,
    loaded: Loaded,
}

impl Keymap {
    /// Read `path` now. A missing file is the shipped layers alone.
    pub fn open(path: impl Into<PathBuf>, platform: Platform) -> Self {
        let mut keymap = Self {
            path: path.into(),
            platform,
            revision: file::ABSENT.to_string(),
            last_valid: None,
            loaded: load::load(platform, None),
        };
        keymap.reload();
        keymap
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn loaded(&self) -> &Loaded {
        &self.loaded
    }

    /// Names the content of the file; a change has to carry it back.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn reload(&mut self) -> bool {
        self.ingest(Content::read(&self.path))
    }

    /// Take what the watch saw (the settings' `Watch`, one for the directory).
    /// Returns whether anything changed; our own write coming back does not.
    pub fn ingest(&mut self, content: Content) -> bool {
        let revision = content.revision();
        if revision == self.revision {
            return false;
        }
        self.revision = revision;

        match content {
            Content::Absent => {
                self.last_valid = None;
                self.loaded = load::load(self.platform, None);
            }
            Content::Text(text) => match load::syntax_problem(&text) {
                None => {
                    self.loaded = load::load(self.platform, Some(&text));
                    self.last_valid = Some(text);
                }
                Some(problem) => self.keep_last_valid(problem),
            },
            Content::Unreadable(reason) => self.keep_last_valid(Problem {
                kind: ProblemKind::Syntax,
                file: USER_FILE.to_string(),
                line: 0,
                column: 0,
                message: format!("{USER_FILE} cannot be read: {reason}"),
            }),
        }
        true
    }

    fn keep_last_valid(&mut self, problem: Problem) {
        self.loaded = load::load(self.platform, self.last_valid.as_deref());
        // Places in the last valid text would point into a file that no longer
        // looks like that; the one problem worth showing is the new one.
        self.loaded
            .problems
            .retain(|problem| problem.file != USER_FILE);
        self.loaded.problems.push(problem);
    }

    /// Write changes made against `expected_revision`.
    pub fn apply(
        &mut self,
        expected_revision: &str,
        changes: &[Change],
    ) -> Result<&Loaded, ApplyError> {
        let platform = self.platform;
        let creates_nothing = changes
            .iter()
            .all(|change| matches!(change, Change::Reset { .. } | Change::ResetValue { .. }));

        let outcome = file::replace(&self.path, expected_revision, |current| {
            let base = match current {
                Some(text) => text.to_string(),
                None if creates_nothing => return Ok(None),
                None => edit::NEW_FILE.to_string(),
            };
            if let Some(problem) = load::syntax_problem(&base) {
                return Err(ApplyError::Broken(problem));
            }
            let text = edit::apply(&base, platform, changes).map_err(ApplyError::Edit)?;

            // Rows the person already has wrong are theirs; a change is only
            // refused for what it adds.
            let is_rejection = |problem: &&Problem| {
                problem.file == USER_FILE && problem.kind != ProblemKind::Conflict
            };
            let before = load::load(platform, Some(&base));
            let after = load::load(platform, Some(&text));
            let had: Vec<&str> = before
                .problems
                .iter()
                .filter(is_rejection)
                .map(|p| p.message.as_str())
                .collect();
            let added: Vec<Problem> = after
                .problems
                .iter()
                .filter(is_rejection)
                .filter(|problem| !had.contains(&problem.message.as_str()))
                .cloned()
                .collect();
            if added.is_empty() {
                Ok(Some(text))
            } else {
                Err(ApplyError::Invalid(added))
            }
        });

        match outcome {
            Ok(content) => {
                self.ingest(content);
                Ok(&self.loaded)
            }
            Err(ReplaceError::Conflict(content)) => {
                self.ingest(content);
                Err(ApplyError::Conflict)
            }
            Err(ReplaceError::Rejected(error)) => Err(error),
            Err(ReplaceError::Io(error)) => Err(ApplyError::Io(error)),
        }
    }
}
