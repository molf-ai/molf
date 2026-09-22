//! One settings file, held by its one owner (S1): the state in memory, the
//! reaction to the file changing, and the only way an interface writes to it.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};

use crate::{
    Document, Platform, document,
    edit::{self, Edit, EditError},
    file::{self, Content, ReplaceError},
    load::{self, Problem, ProblemKind, Snapshot},
    tree,
};

/// Why an edit was not written. In every case the file is what it was.
#[derive(Debug)]
pub enum ApplyError {
    /// The file is not the revision the edit was made against — an editor got
    /// there first. Carries the state as it is now, so the interface can show
    /// the new value next to the person's draft instead of overwriting either.
    Conflict(Box<Snapshot>),
    /// The file is not JSONC right now. Somebody is in the middle of typing in
    /// it; their text is not ours to restructure.
    Broken(Problem),
    /// The edit would put an invalid value into the file. Checked before
    /// writing: the interface must not be a way to break the config.
    Invalid(Vec<Problem>),
    Edit(EditError),
    /// The write failed (denied, disk full). Never reported as saved (S10).
    Io(io::Error),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplyError::Conflict(_) => write!(f, "the file changed since it was read"),
            ApplyError::Broken(problem) => write!(f, "the file cannot be parsed: {problem}"),
            ApplyError::Invalid(problems) => {
                write!(f, "the edit is not valid")?;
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

/// The current state of one file: typed values for the owner, a snapshot for
/// its clients.
pub struct Store<T: Document> {
    path: PathBuf,
    defaults: Value,
    settings: T,
    snapshot: Snapshot,
}

impl<T: Document> Store<T> {
    /// Read `path` now. A missing file is the defaults, not an error (S2).
    pub fn open(path: impl Into<PathBuf>, platform: Platform) -> Self {
        let path = path.into();
        let defaults = document::defaults::<T>(platform);
        let mut store = Self::from_defaults(path, defaults);
        store.reload();
        store
    }

    fn from_defaults(path: PathBuf, defaults: Value) -> Self {
        let settled = load::settle::<T>(&defaults, &Value::Object(Map::new()), "", None);
        let snapshot = Snapshot {
            revision: file::ABSENT.to_string(),
            values: settled.effective,
            overridden: Vec::new(),
            problems: settled.problems,
            path: path.to_string_lossy().into_owned(),
        };
        Self {
            path,
            defaults,
            settings: settled.typed,
            snapshot,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn settings(&self) -> &T {
        &self.settings
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Read the file again. Returns whether anything changed.
    pub fn reload(&mut self) -> bool {
        self.ingest(Content::read(&self.path))
    }

    /// Take what the watch saw. Returns whether anything changed; content this
    /// store already holds — our own write coming back as an event, a save
    /// that changed nothing — is not a change (S11).
    pub fn ingest(&mut self, content: Content) -> bool {
        let revision = content.revision();
        if revision == self.snapshot.revision {
            return false;
        }
        self.snapshot.revision = revision;

        let text = match content {
            // An explicit transition, not an error: the layer is gone, so its
            // values are gone, and nothing of the last valid state is kept.
            Content::Absent => String::new(),
            Content::Text(text) => text,
            Content::Unreadable(reason) => {
                self.snapshot.problems = vec![Problem {
                    kind: ProblemKind::Read,
                    key: None,
                    line: 0,
                    column: 0,
                    message: format!("{} cannot be read: {reason}", T::FILE_NAME),
                }];
                return true;
            }
        };

        match load::parse_layer(&text) {
            Ok(user) => self.accept(&user, &text),
            // The last valid configuration stays as it is (S7); only the list
            // of problems says the file has moved on.
            Err(problem) => self.snapshot.problems = vec![problem],
        }
        true
    }

    fn accept(&mut self, user: &Value, text: &str) {
        let settled = load::settle::<T>(&self.defaults, user, text, Some(&self.snapshot.values));
        self.settings = settled.typed;
        self.snapshot.values = settled.effective;
        self.snapshot.problems = settled.problems;
        self.snapshot.overridden = tree::leaves(user)
            .into_iter()
            .filter(|key| key != "$schema")
            .collect();
    }

    /// Write edits made against `expected_revision` (S9, PR17).
    ///
    /// On `Ok` the file holds the edits and the returned snapshot describes
    /// it. On any `Err` the file was not touched.
    pub fn apply(
        &mut self,
        expected_revision: &str,
        edits: &[Edit],
    ) -> Result<&Snapshot, ApplyError> {
        let defaults = self.defaults.clone();
        let last_valid = self.snapshot.values.clone();
        let creates_nothing = edits.iter().all(|edit| matches!(edit, Edit::Reset { .. }));

        let outcome = file::replace(&self.path, expected_revision, |current| {
            let base = match current {
                Some(text) => text.to_string(),
                // Resetting a key of a file that does not exist is already done.
                None if creates_nothing => return Ok(None),
                None => new_file::<T>(),
            };
            load::parse_layer(&base).map_err(ApplyError::Broken)?;
            let text = edit::apply(&base, edits).map_err(ApplyError::Edit)?;

            let user = load::parse_layer(&text).map_err(ApplyError::Broken)?;
            let settled = load::settle::<T>(&defaults, &user, &text, Some(&last_valid));
            let caused: Vec<Problem> = settled
                .problems
                .into_iter()
                .filter(|problem| edits.iter().any(|edit| touches(edit, problem)))
                .collect();
            if caused.is_empty() {
                Ok(Some(text))
            } else {
                Err(ApplyError::Invalid(caused))
            }
        });

        match outcome {
            Ok(content) => {
                self.ingest(content);
                Ok(&self.snapshot)
            }
            Err(ReplaceError::Conflict(content)) => {
                self.ingest(content);
                Err(ApplyError::Conflict(Box::new(self.snapshot.clone())))
            }
            Err(ReplaceError::Rejected(error)) => Err(error),
            Err(ReplaceError::Io(error)) => Err(ApplyError::Io(error)),
        }
    }
}

/// A problem is the edit's doing if it is about the edited key, a key inside
/// it, or a dependent set the key belongs to. Problems that were in the file
/// already are the person's, and do not block an unrelated toggle.
fn touches(edit: &Edit, problem: &Problem) -> bool {
    let Some(key) = &problem.key else {
        return false;
    };
    let edited = edit.path().join(".");
    let within = |outer: &str, inner: &str| {
        inner == outer
            || inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    within(&edited, key) || within(key, &edited)
}

/// The text a settings file starts from when the interface creates it: the
/// `$schema` line is what makes the person's editor complete and check the
/// file from then on (S6).
fn new_file<T: Document>() -> String {
    let schema = format!("./schemas/{}", T::FILE_NAME);
    format!("{{\n  \"$schema\": {}\n}}\n", json!(schema))
}
