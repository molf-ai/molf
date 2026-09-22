//! The person's `keymap.json` as the window holds it: what is loaded now and
//! the reaction to the file changing. The window never writes it: there is no
//! keymap window, and the file is edited by hand (C5).

use std::path::{Path, PathBuf};

use molf_settings::{Content, Platform, file};

use crate::load::{self, Loaded, Problem, ProblemKind, USER_FILE};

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

    /// Names the content of the file.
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
}
