//! `daemon.json`: the daemon reads it, watches it and is its one writer (C1,
//! C13). A window does not touch the file: it asks for the values with
//! `SubscribeDaemonSettings` and hands edits over with `EditDaemonSettings`,
//! which land here and go through the same syntax-tree edit as the window's
//! own file, comments kept. An editor's save and an edit end the same way:
//! the hub gets the new configuration, and every settings window hears the
//! new values.

use std::sync::{Arc, Mutex, OnceLock, Weak};

use molf_platform::{Dirs, Platform};
use molf_proto::{
    About, CallError, Condition, ConditionKind, ConfigFile, ConfigProblem, DaemonSettingsState, FilePlace, Level,
    Remedy, SettingEdit,
};
use molf_settings::{ApplyError, DaemonSettings, Edit, Problem, ProblemKind, Store, Watch};

use crate::hub::Hub;

type Shared = Arc<Mutex<Store<DaemonSettings>>>;

/// The store, the watch that feeds it, and the hub it feeds. Dropping it
/// stops the watch.
pub struct DaemonConfigFile {
    file: Arc<SettingsFile>,
    _watch: Option<Watch>,
}

/// What the hub holds of the file: the store behind a lock, and the hub to
/// tell once it exists.
pub struct SettingsFile {
    store: Shared,
    /// Set once the hub exists; before that a change only lands in the store,
    /// and `attach` hands the hub whatever the store holds by then.
    hub: OnceLock<Weak<Hub>>,
}

/// Read `daemon.json` and start watching it — the directory, not the inode,
/// so an editor that saves through a rename is still seen (C4). The watch
/// starts from what the store read, so a save in between is not lost.
pub fn open(dirs: &Dirs) -> DaemonConfigFile {
    let store = Store::<DaemonSettings>::open(dirs.daemon_file(), Platform::current());
    // Written only when it differs: the schema is what makes the file
    // checkable in an editor (C2).
    if let Err(error) = molf_settings::schema::write_all(&dirs.schemas_dir(), Platform::current()) {
        tracing::warn!("schemas not written: {error}");
    }

    let files = vec![((), dirs.daemon_file(), store.snapshot().revision)];
    let file = Arc::new(SettingsFile { store: Arc::new(Mutex::new(store)), hub: OnceLock::new() });
    let watched = Arc::downgrade(&file);
    let watch = Watch::start(files, molf_settings::watch::DEBOUNCE, move |(), content| {
        let Some(file) = watched.upgrade() else { return };
        let mut store = file.store.lock().unwrap();
        // `ingest` dedupes by content: an edit of ours coming back as an
        // event is no change.
        if store.ingest(content) {
            file.changed(&store);
        }
    });
    let watch = match watch {
        Ok(watch) => Some(watch),
        Err(error) => {
            tracing::warn!("daemon.json is not watched: {error}");
            None
        }
    };
    DaemonConfigFile { file, _watch: watch }
}

impl DaemonConfigFile {
    /// What the store holds now, to build the hub with.
    pub fn config(&self) -> DaemonSettings {
        self.file.store.lock().unwrap().settings().clone()
    }

    pub fn file(&self) -> Arc<SettingsFile> {
        self.file.clone()
    }

    /// From now on every change goes to `hub`. Under the store's lock, so a
    /// change that arrived after `config` was taken is handed over here
    /// rather than dropped.
    pub fn attach(&self, hub: &Arc<Hub>) {
        let store = self.file.store.lock().unwrap();
        let _ = self.file.hub.set(Arc::downgrade(hub));
        hub.set_config(store.settings().clone());
        hub.set_settings_conditions(conditions(&store));
    }
}

impl SettingsFile {
    /// The values and, under the same lock, whatever `then` does with them:
    /// a subscriber registered there cannot miss a change made in between.
    pub fn with_state<R>(&self, then: impl FnOnce(DaemonSettingsState) -> R) -> R {
        let store = self.store.lock().unwrap();
        then(state(&store))
    }

    /// The window's edits, written through the syntax tree. A save by an
    /// editor that the watch has not delivered yet makes the first attempt a
    /// conflict; the store has taken it in by then, and edits that set
    /// values outright mean the same against it — so once more, and no more.
    pub fn edit(&self, edits: Vec<SettingEdit>) -> Result<(), CallError> {
        let edits: Vec<Edit> = edits
            .into_iter()
            .filter(|edit| !edit.path.is_empty())
            .map(|edit| Edit::new(edit.path, edit.value))
            .collect();
        let mut store = self.store.lock().unwrap();
        let before = store.snapshot().revision;
        let mut result = store.apply(before, &edits).map(|_| ());
        if let Err(ApplyError::Conflict(_)) = result {
            let now = store.snapshot().revision;
            result = store.apply(now, &edits).map(|_| ());
        }
        // Even a refused edit may have brought the store up to date.
        if store.snapshot().revision != before {
            self.changed(&store);
        }
        result.map_err(|error| {
            tracing::warn!("daemon.json not edited: {error:?}");
            CallError::failed(match error {
                ApplyError::Conflict(_) => "daemon.json kept changing under the edit".to_string(),
                ApplyError::Broken(problem) => problem.to_string(),
                ApplyError::NotAnObject { key } => format!("{key} in daemon.json is not an object"),
                ApplyError::Io(error) => error.to_string(),
            })
        })
    }

    /// New values take effect for what starts from now on: a running shell
    /// is never restarted to apply a setting.
    fn changed(&self, store: &Store<DaemonSettings>) {
        if let Some(hub) = self.hub.get().and_then(Weak::upgrade) {
            hub.set_config(store.settings().clone());
            hub.set_settings_conditions(conditions(store));
            hub.settings_changed(state(store));
        }
    }
}

fn state(store: &Store<DaemonSettings>) -> DaemonSettingsState {
    let snapshot = store.snapshot();
    DaemonSettingsState { values: snapshot.values.clone(), overridden: snapshot.overridden.clone() }
}

/// The phone's extra key rows (MB6), in the protocol's shape.
pub fn extra_keys(settings: &DaemonSettings) -> Vec<Vec<molf_proto::ExtraKey>> {
    settings
        .mobile
        .extra_keys
        .iter()
        .map(|row| {
            row.iter()
                .map(|key| molf_proto::ExtraKey { key: key.key().to_string(), popup: key.popup().map(str::to_string) })
                .collect()
        })
        .collect()
}

/// What the file could not apply, as conditions every window shows (C3,
/// D330) — once only the daemon's log heard of them. Replaced whole on every
/// read: a fixed key is gone from the next set.
fn conditions(store: &Store<DaemonSettings>) -> Vec<Condition> {
    store.snapshot().problems.iter().filter_map(condition).collect()
}

fn condition(problem: &Problem) -> Option<Condition> {
    let (wire, key) = match &problem.kind {
        ProblemKind::Read { detail } => (ConfigProblem::Read { detail: detail.clone() }, None),
        ProblemKind::Syntax { detail } => (ConfigProblem::Syntax { detail: detail.clone() }, None),
        ProblemKind::NotAnObject => (ConfigProblem::NotAnObject, None),
        ProblemKind::UnknownKey { key, near } => {
            (ConfigProblem::UnknownKey { key: key.clone(), near: near.clone() }, Some(key))
        }
        ProblemKind::Renamed { key, now } => (ConfigProblem::Renamed { key: key.clone(), now: now.clone() }, Some(key)),
        ProblemKind::BadValue { key, detail } => {
            (ConfigProblem::BadValue { key: key.clone(), detail: detail.clone() }, Some(key))
        }
        ProblemKind::Unrepairable => (ConfigProblem::Unrepairable, None),
        // The kinds of keymap.json: never a problem of this file.
        _ => return None,
    };
    Some(Condition {
        kind: ConditionKind::Config { problem: wire },
        level: if problem.kind.stops_the_file() { Level::Error } else { Level::Attention },
        about: Some(About {
            file: ConfigFile::Daemon,
            key: key.map(|key| key.split('.').map(str::to_string).collect()).unwrap_or_default(),
            place: problem.place.map(|place| FilePlace { line: place.line, column: place.column }),
        }),
        // One button, Open file (D330): a fix written into the person's
        // file from a list is a decision the file's owner makes there.
        remedies: vec![Remedy::OpenFile],
    })
}
