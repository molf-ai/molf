//! The person's `keymap.json` as the window holds it: what is loaded now and
//! the reaction to the file changing. The window never writes it: there is no
//! keymap window, and the file is edited by hand (C5).

use std::path::{Path, PathBuf};

use molf_platform::Platform;
use molf_settings::{
    Content, Revision,
    problem::{Problem, ProblemKind},
};

use crate::load::{self, Loaded, USER_FILE};

pub struct Keymap {
    path: PathBuf,
    revision: Revision,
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
            revision: Revision::Absent,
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
    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn reload(&mut self) -> bool {
        self.ingest(Content::read(&self.path))
    }

    /// Take what the watch saw (the settings' `Watch`, one for the directory).
    /// Returns whether anything changed; the same content twice does not.
    pub fn ingest(&mut self, content: Content) -> bool {
        let revision = content.revision();
        if revision == self.revision {
            return false;
        }
        self.revision = revision;
        let platform = self.loaded.platform;

        match content {
            Content::Absent => {
                self.last_valid = None;
                self.loaded = load::load(platform, None);
            }
            Content::Text(text) => {
                let loaded = load::load(platform, Some(&text));
                match loaded.unreadable().cloned() {
                    None => {
                        self.loaded = loaded;
                        self.last_valid = Some(text);
                    }
                    Some(problem) => self.keep_last_valid(problem),
                }
            }
            Content::Unreadable(detail) => self.keep_last_valid(Problem {
                file: USER_FILE,
                place: None,
                kind: ProblemKind::Read { detail },
            }),
        }
        true
    }

    fn keep_last_valid(&mut self, problem: Problem) {
        self.loaded = load::load(self.loaded.platform, self.last_valid.as_deref());
        // Places in the last valid text would point into a file that no longer
        // looks like that; the one problem worth showing is the new one.
        self.loaded
            .problems
            .retain(|problem| problem.file != USER_FILE);
        self.loaded.problems.push(problem);
    }
}
