//! One settings file, held by its one owner (S1): the state in memory, the
//! reaction to the file changing, and the only way an interface writes to it.

use std::{
    io,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};

use molf_platform::Platform;

use crate::{
    Document,
    edit::{self, Edit, EditError},
    file::{self, Content, ReplaceError, Revision},
    load::{self, Defaults, Snapshot},
    problem::{Problem, ProblemKind},
    tree,
};

/// Why an edit was not written. In every case the file is what it was.
#[derive(Debug)]
pub enum ApplyError {
    /// The file is not the revision the edit was made against — an editor got
    /// there first. Carries the state as it is now, which the store has
    /// already taken in, so the edit can be looked at again against it.
    Conflict(Box<Snapshot>),
    /// The file is not JSONC right now. Somebody is in the middle of typing in
    /// it; their text is not ours to restructure.
    Broken(Problem),
    /// A parent on the edited path holds something that is not an object.
    /// Replacing it would destroy what the person wrote there.
    NotAnObject { key: String },
    /// The write failed (denied, disk full). Never reported as saved (S10).
    Io(io::Error),
}

/// The current state of one file: typed values for the owner, a snapshot for
/// its clients.
pub struct Store<T: Document> {
    path: PathBuf,
    defaults: Defaults,
    settings: T,
    snapshot: Snapshot,
}

impl<T: Document> Store<T> {
    /// Read `path` now. A missing file is the defaults, not an error (S2).
    pub fn open(path: impl Into<PathBuf>, platform: Platform) -> Self {
        let defaults = Defaults::of::<T>(platform);
        let settled = load::settle::<T>(&defaults, &Value::Object(Map::new()), "", None);
        let mut store = Self {
            path: path.into(),
            defaults,
            settings: settled.typed,
            snapshot: Snapshot {
                revision: Revision::Absent,
                values: settled.effective,
                overridden: Vec::new(),
                problems: settled.problems,
            },
        };
        store.reload();
        store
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
            Content::Unreadable(detail) => {
                self.snapshot.problems =
                    vec![Problem { file: T::FILE_NAME, place: None, kind: ProblemKind::Read { detail } }];
                return true;
            }
        };

        match load::parse_layer(T::FILE_NAME, &text) {
            Ok(user) => self.accept(&user, &text),
            // The last valid configuration stays as it is (S7); only the list
            // of problems says the file has moved on.
            Err(problem) => self.snapshot.problems = vec![problem],
        }
        true
    }

    fn accept(&mut self, user: &Value, text: &str) {
        let mut user = user.clone();
        T::migrate(&mut user);
        let settled = load::settle::<T>(&self.defaults, &user, text, Some(&self.snapshot.values));
        self.settings = settled.typed;
        self.snapshot.values = settled.effective;
        self.snapshot.problems = settled.problems;
        self.snapshot.overridden = tree::leaves(&user).into_iter().filter(|key| key != "$schema").collect();
    }

    /// Write edits made against the revision `expected` (S9, PR17).
    ///
    /// On `Ok` the file holds the edits and the returned snapshot describes
    /// it. On any `Err` the file was not touched.
    pub fn apply(&mut self, expected: Revision, edits: &[Edit]) -> Result<&Snapshot, ApplyError> {
        let written = self.edit(expected, edits.to_vec()).run();
        self.settle(written)
    }

    /// [`Store::apply`] in two halves, for an owner whose thread must not
    /// touch the disk (the window's, A5): the job is run anywhere, and what it
    /// wrote is handed back to [`Store::settle`] on the owner's thread.
    pub fn edit(&self, expected: Revision, edits: Vec<Edit>) -> EditJob<T> {
        EditJob { path: self.path.clone(), expected, edits, document: PhantomData }
    }

    /// Takes in what an [`EditJob`] found and wrote; the result is what
    /// [`Store::apply`] would have returned.
    ///
    /// While the job ran, the store may have taken in a later save of the
    /// file from the watch: then what the job saw is older than what the
    /// store holds, and taking it in would put the store behind the disk with
    /// no event left to bring it forward. Only a store still at the job's
    /// revision takes the job's content. One that moved on is left as it is
    /// rather than read again: it moved because the watch delivered a save,
    /// and the watch delivers every save after that one too — reading the
    /// file here would put the disk on the owner's thread (A5) for nothing.
    pub fn settle(&mut self, written: Written) -> Result<&Snapshot, ApplyError> {
        let Written { outcome, expected } = written;
        let take = |store: &mut Self, content: Content| {
            if store.snapshot.revision == expected {
                store.ingest(content);
            }
        };
        match outcome {
            Ok(content) => {
                take(self, content);
                Ok(&self.snapshot)
            }
            Err(Failure::Conflict(content)) => {
                take(self, content);
                Err(ApplyError::Conflict(Box::new(self.snapshot.clone())))
            }
            Err(Failure::Refused(error)) => Err(error),
        }
    }
}

/// Edits on their way to the file, detached from the store.
pub struct EditJob<T> {
    path: PathBuf,
    expected: Revision,
    edits: Vec<Edit>,
    document: PhantomData<fn() -> T>,
}

/// What an [`EditJob`] did, for [`Store::settle`].
pub struct Written {
    outcome: Result<Content, Failure>,
    /// The revision the job was made against.
    expected: Revision,
}

enum Failure {
    /// The file moved on; this is what it is now.
    Conflict(Content),
    Refused(ApplyError),
}

impl<T: Document> EditJob<T> {
    pub fn run(self) -> Written {
        let outcome = file::replace(&self.path, self.expected, |current| {
            let base = current.map_or_else(new_file::<T>, str::to_string);
            load::parse_layer(T::FILE_NAME, &base).map_err(ApplyError::Broken)?;
            edit::apply(&base, &self.edits).map_err(|error| match error {
                EditError::Syntax { place, detail } => ApplyError::Broken(Problem {
                    file: T::FILE_NAME,
                    place: Some(place),
                    kind: ProblemKind::Syntax { detail },
                }),
                EditError::NotAnObject { key } => ApplyError::NotAnObject { key },
            })
        });
        let outcome = match outcome {
            Ok(content) => Ok(content),
            Err(ReplaceError::Conflict(content)) => Err(Failure::Conflict(content)),
            Err(ReplaceError::Rejected(error)) => Err(Failure::Refused(error)),
            Err(ReplaceError::Io(error)) => Err(Failure::Refused(ApplyError::Io(error))),
        };
        Written { outcome, expected: self.expected }
    }
}

/// The text a settings file starts from when molf creates it — for an edit
/// in the interface, or to hand to the desktop's handler: the `$schema` line
/// is what makes the person's editor complete and check the file from then
/// on (S6).
pub fn new_file<T: Document>() -> String {
    let schema = format!("./schemas/{}", T::FILE_NAME);
    format!("{{\n  \"$schema\": {}\n}}\n", json!(schema))
}
