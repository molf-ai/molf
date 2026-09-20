//! One read of one document, start to finish, with no lock held and nothing
//! shared: where the source is, what to observe for it, and what it contains
//! right now. Runs on a worker; the service decides what to do with the answer.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use molf_proto::{CallError, DiffSide, DocumentBody, DocumentStatus, ErrorCode, ErrorDetails, RefusedReason, TextBody};

use crate::{
    decode::{Decoded, decode},
    diff::{DiffRead, DiffTarget, build_body, read_sides, worktree_version},
    file::{ABSENT_VERSION, CheapSig, FileRead, LIMIT_NAME, MAX_TEXT_BYTES, content_version, read_regular},
    git::GitDirs,
    highlight::highlight,
    language,
    paths::{Located, PlanBuilder, WatchPlan, locate},
};

/// A source that passed the checks which need no disk: the root is absolute
/// and the paths are relative and never climb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    File { root: PathBuf, path: PathBuf },
    Diff { root: PathBuf, path: PathBuf, orig_path: Option<PathBuf>, side: DiffSide },
}

impl Source {
    pub fn root(&self) -> &Path {
        match self {
            Self::File { root, .. } | Self::Diff { root, .. } => root,
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::File { path, .. } | Self::Diff { path, .. } => path,
        }
    }
}

/// Everything about a published state except the body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Header {
    pub status: DocumentStatus,
    pub error: Option<CallError>,
    pub language: Option<String>,
    pub size: u64,
}

/// What makes two reads "the same content". Compared instead of the bodies,
/// which are not kept: a document's text lives in the window, not here (V9).
/// Built from content versions and never from a git status line — two edits
/// that both read ` M file` are two fingerprints (G3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fingerprint {
    Text { version: String, encoding: &'static str, language: &'static str },
    Diff { base: molf_git::ReviewBase, reviewed: Vec<(PathBuf, String)>, old: (String, bool, bool), new: (String, bool, bool), language: &'static str },
    Missing,
    Unsupported { version: String, reason: &'static str },
    TooLarge { size: u64 },
}

/// The versions a revision showed, for `Documents::captured`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Versions {
    pub worktree: String,
    pub base: Option<molf_git::ReviewBase>,
    pub reviewed: Vec<(PathBuf, String)>,
    pub index_content: String,
    pub old: String,
    pub new: String,
}

pub(crate) struct Content {
    pub fingerprint: Fingerprint,
    pub header: Header,
    pub body: Option<DocumentBody>,
    pub versions: Option<Versions>,
}

pub(crate) enum Outcome {
    /// The source was read and this is what it is — text, or an honest
    /// "missing", "binary", "too large".
    Settled(Box<Content>),
    /// A scheduled check found nothing `stat` can see has moved.
    Unchanged,
    /// The read did not happen. Whatever is on screen stays, as an error (V4).
    Failed(CallError),
    /// A diff whose base would not hold still. Stale, and due again.
    Moving,
    Cancelled,
}

/// Where the source is right now. Computed before anything is read, so the
/// watches can be placed first: whatever changes after that is signalled, and
/// whatever changed before is in the read that follows.
pub(crate) struct Prepared {
    pub plan: WatchPlan,
    sig_paths: Vec<PathBuf>,
    place: Place,
}

enum Place {
    RootMissing,
    RootFailed(CallError),
    File(Located),
    Diff { canonical_root: PathBuf, repository: bool, working_file: Result<Option<PathBuf>, CallError> },
}

pub(crate) fn prepare(source: &Source) -> Prepared {
    let mut plan = PlanBuilder::default();
    let canonical_root = match fs::canonicalize(source.root()) {
        Ok(root) => root,
        Err(error) => {
            // Watch for the root to come back, through whatever still exists
            // above it.
            plan.nearest(source.root());
            let place = if error.kind() == io::ErrorKind::NotFound {
                Place::RootMissing
            } else {
                Place::RootFailed(io_failure(&error))
            };
            return Prepared { plan: plan.finish(), sig_paths: vec![source.root().to_path_buf()], place };
        }
    };
    let lexical = canonical_root.join(source.path());

    match source {
        Source::File { path, .. } => {
            let located = locate(&canonical_root, path);
            plan.chain(&canonical_root, path);
            plan.link_hops(&canonical_root, &lexical);
            let mut sig_paths = vec![lexical.clone()];
            if let Located::Found(real) = &located
                && *real != lexical
            {
                // Reached through a link somewhere: the real file's own
                // directory sees the writes that the link's directory does not.
                if let (Some(parent), Some(name)) = (real.parent(), real.file_name()) {
                    plan.entry(parent, name);
                }
                sig_paths.push(real.clone());
            }
            Prepared { plan: plan.finish(), sig_paths, place: Place::File(located) }
        }
        Source::Diff { path, side, .. } => {
            let mut sig_paths = Vec::new();
            let mut working_file = Ok(None);
            if *side == DiffSide::Changes {
                plan.chain(&canonical_root, path);
                sig_paths.push(lexical.clone());
                // Only the directory is resolved: the file itself is never
                // followed (git diffs a link as its text), so the boundary to
                // guard is a linked directory on the way to it.
                let parent = path.parent().unwrap_or(Path::new(""));
                working_file = match (locate(&canonical_root, parent), path.file_name()) {
                    (Located::Found(dir), Some(name)) => Ok(Some(dir.join(name))),
                    (Located::Outside, _) => Err(CallError::refused(RefusedReason::OutsideRoot)),
                    (Located::Failed(error), _) => Err(io_failure(&error)),
                    (Located::Missing, _) | (_, None) => Ok(None),
                };
            }
            let repository = match GitDirs::resolve(&canonical_root) {
                Some(dirs) => {
                    dirs.watch(*side, &mut plan);
                    sig_paths.extend(dirs.sources(*side));
                    true
                }
                None => {
                    // Not a repository now; `git init` makes it one.
                    plan.entry(&canonical_root, ".git".as_ref());
                    sig_paths.push(canonical_root.join(".git"));
                    false
                }
            };
            Prepared { plan: plan.finish(), sig_paths, place: Place::Diff { canonical_root, repository, working_file } }
        }
    }
}

pub(crate) struct ReadRequest<'a> {
    pub source: &'a Source,
    pub language: Option<&'a str>,
    /// `Some` makes this a scheduled check, which may be answered by `stat`.
    /// A signal, a Refresh and an open always read the content (V4).
    pub unchanged_since: Option<&'a CheapSig>,
    pub cancel: &'a AtomicUsize,
}

pub(crate) fn read(prepared: &Prepared, request: &ReadRequest<'_>) -> (Outcome, CheapSig) {
    // Taken before the content: a write that lands during the read then shows
    // as a difference at the next check instead of hiding behind it.
    let paths: Vec<&Path> = prepared.sig_paths.iter().map(PathBuf::as_path).collect();
    let sig = CheapSig::take(&paths);
    if request.unchanged_since.is_some_and(|earlier| sig.proves_unchanged_since(earlier)) {
        return (Outcome::Unchanged, sig);
    }
    if request.cancel.load(Ordering::Relaxed) != 0 {
        return (Outcome::Cancelled, sig);
    }

    let outcome = match &prepared.place {
        Place::RootMissing => Outcome::Settled(Box::new(missing())),
        Place::RootFailed(error) => Outcome::Failed(error.clone()),
        Place::File(located) => read_file(located, request),
        Place::Diff { repository: false, .. } => Outcome::Failed(CallError::failed("not_a_repository")),
        Place::Diff { working_file: Err(error), .. } => Outcome::Failed(error.clone()),
        Place::Diff { canonical_root, working_file: Ok(working_file), .. } => {
            read_diff(canonical_root, working_file.clone(), request)
        }
    };
    (outcome, sig)
}

fn read_file(located: &Located, request: &ReadRequest<'_>) -> Outcome {
    let real = match located {
        Located::Found(real) => real,
        Located::Missing => return Outcome::Settled(Box::new(missing())),
        Located::Outside => return Outcome::Failed(CallError::refused(RefusedReason::OutsideRoot)),
        Located::Failed(error) => return Outcome::Failed(io_failure(error)),
    };
    let bytes = match read_regular(real) {
        FileRead::Bytes(bytes) => bytes,
        FileRead::Missing => return Outcome::Settled(Box::new(missing())),
        FileRead::Directory => return Outcome::Settled(Box::new(unsupported(String::new(), "directory", 0))),
        FileRead::Special => return Outcome::Settled(Box::new(unsupported(String::new(), "special_file", 0))),
        FileRead::TooLarge(size) => return Outcome::Settled(Box::new(too_large(size))),
        FileRead::Failed(error) => return Outcome::Failed(io_failure(&error)),
    };

    let size = bytes.len() as u64;
    let version = content_version(&bytes);
    let (text, encoding) = match decode(bytes) {
        // UTF-16 can grow when it becomes UTF-8.
        Decoded::Text { text, .. } if text.len() as u64 > MAX_TEXT_BYTES => {
            return Outcome::Settled(Box::new(too_large(size)));
        }
        Decoded::Text { text, encoding } => (text, encoding),
        Decoded::Unsupported { reason } => return Outcome::Settled(Box::new(unsupported(version, reason, size))),
    };

    let language = language::resolve(request.language, request.source.path(), &text);
    let Some(highlights) = highlight(language, &text, request.cancel) else { return Outcome::Cancelled };
    Outcome::Settled(Box::new(Content {
        fingerprint: Fingerprint::Text { version: version.clone(), encoding, language },
        header: Header { status: DocumentStatus::Ready, error: None, language: Some(language.to_string()), size },
        body: Some(DocumentBody::Text(TextBody {
            text,
            encoding: encoding.to_string(),
            kinds: highlights.kinds,
            highlights: highlights.ranges,
        })),
        versions: Some(Versions { worktree: version.clone(), old: String::new(), new: version, ..Versions::default() }),
    }))
}

fn read_diff(canonical_root: &Path, working_file: Option<PathBuf>, request: &ReadRequest<'_>) -> Outcome {
    let Source::Diff { path, orig_path, side, .. } = request.source else {
        return Outcome::Failed(CallError::failed("not_a_diff"));
    };
    let base = match molf_git::review_base(canonical_root) {
        Ok(base) => base,
        Err(error) => return Outcome::Failed(error),
    };
    let target = DiffTarget { canonical_root, path, orig_path: orig_path.as_deref(), side: *side, working_file };
    let (old, new) = match read_sides(&target) {
        DiffRead::Sides { old, new } => (old, new),
        DiffRead::TooLarge(size) => return Outcome::Settled(Box::new(too_large(size))),
        DiffRead::Moving => return Outcome::Moving,
        DiffRead::Failed(error) => return Outcome::Failed(error),
    };
    if old.absent && new.absent {
        // Neither in the base nor on the other side: there is no such file
        // to compare, which is not the same as an empty diff.
        return Outcome::Settled(Box::new(missing()));
    }

    let mut reviewed = vec![(path.clone(), if *side == DiffSide::Staged {
        new.content_version.clone()
    } else { worktree_version(&new) })];
    if let Some(original) = orig_path.as_ref().filter(|original| *original != path) {
        // A copy leaves the source present; only a rename includes its deletion.
        let original_absent = match side {
            DiffSide::Staged => crate::git::Git::new(canonical_root).index_entry(original).map(|entry| entry.is_none()),
            _ => match fs::symlink_metadata(canonical_root.join(original)) {
                Ok(_) => Ok(false),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
                Err(error) => Err(io_failure(&error)),
            },
        };
        match original_absent {
            Ok(true) => reviewed.push((original.clone(), ABSENT_VERSION.to_string())),
            Ok(false) => {},
            Err(error) => return Outcome::Failed(error),
        }
    }
    if molf_git::review_base(canonical_root).as_ref() != Ok(&base) { return Outcome::Moving; }
    let versions = Versions {
        base: Some(base.clone()),
        reviewed: reviewed.clone(),
        index_content: if *side == DiffSide::Staged { new.content_version.clone() } else { old.content_version.clone() },
        worktree: if *side == DiffSide::Changes { worktree_version(&new) } else { String::new() },
        old: old.version.clone(),
        new: new.version.clone(),
    };
    let (old_identity, new_identity) = (old.identity(), new.identity());
    let size = if new.absent { old.size } else { new.size };
    let Some(body) = build_body(path, request.language, old, new, request.cancel) else { return Outcome::Cancelled };
    Outcome::Settled(Box::new(Content {
        fingerprint: Fingerprint::Diff { base, reviewed, old: old_identity, new: new_identity, language: body.language },
        header: Header { status: DocumentStatus::Ready, error: None, language: Some(body.language.to_string()), size },
        body: Some(DocumentBody::Diff { old: body.old, new: body.new, ops: body.ops }),
        versions: Some(versions),
    }))
}

fn missing() -> Content {
    Content {
        fingerprint: Fingerprint::Missing,
        header: Header { status: DocumentStatus::Missing, ..Header::default() },
        body: None,
        versions: Some(Versions { worktree: ABSENT_VERSION.to_string(), ..Versions::default() }),
    }
}

/// `reason` is a stable word — `binary`, `invalid_utf8`, `invalid_utf16`,
/// `directory`, `special_file` — in the diagnostic message: the wire has no
/// typed field for it, and the window needs no more than the code to say
/// "cannot be shown as text".
fn unsupported(version: String, reason: &'static str, size: u64) -> Content {
    let versions = (!version.is_empty()).then(|| Versions {
        worktree: version.clone(),
        new: version.clone(),
        ..Versions::default()
    });
    Content {
        fingerprint: Fingerprint::Unsupported { version, reason },
        header: Header {
            status: DocumentStatus::Unsupported,
            error: Some(CallError::new(ErrorCode::Unsupported).with_message(reason)),
            language: None,
            size,
        },
        body: None,
        versions,
    }
}

fn too_large(size: u64) -> Content {
    Content {
        fingerprint: Fingerprint::TooLarge { size },
        header: Header {
            status: DocumentStatus::TooLarge,
            error: Some(CallError {
                code: ErrorCode::TooLarge,
                details: Some(ErrorDetails {
                    limit: Some(LIMIT_NAME.to_string()),
                    max: Some(MAX_TEXT_BYTES),
                    ..Default::default()
                }),
                message: None,
            }),
            language: None,
            size,
        },
        body: None,
        versions: None,
    }
}

pub(crate) fn io_failure(error: &io::Error) -> CallError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => CallError::failed("permission_denied"),
        _ => CallError::failed(error.to_string()),
    }
}
