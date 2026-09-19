//! `daemon.json`: the daemon reads it, watches it and is the only one that
//! writes it (S1, S17, PR17). A window edits it through `ConfigureDaemon` with
//! the revision it saw; two windows never race by last-writer-wins, and a
//! client connecting never pushes its own idea of the configuration.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use molf_proto::{CallError, DaemonSettingsSnapshot, ErrorCode, SettingsEdit, SettingsProblem, Update};
use molf_settings::{ApplyError, DaemonSettings, Edit, Platform, Snapshot, Store, Watch, paths::Dirs};

use crate::{config::Config, hub::Hub};

pub struct Loaded {
    pub config: Config,
    store: Store<DaemonSettings>,
}

/// The store, where a call and the file watcher both reach it.
pub struct DaemonConfigFile {
    store: Mutex<Store<DaemonSettings>>,
    _watch: Mutex<Option<Watch>>,
}

pub fn load(dirs: &Dirs) -> Loaded {
    let store = Store::<DaemonSettings>::open(dirs.daemon_file(), Platform::current());
    for problem in &store.snapshot().problems {
        // A place and a reason; never the content of the file (DM3).
        eprintln!("daemon.json:{}:{}: {}", problem.line, problem.column, problem.message);
    }
    // Written only when it differs: the schema is what makes the file
    // checkable in an editor (S6).
    if let Err(error) = molf_settings::schema::write_all(&dirs.schemas_dir(), Platform::current()) {
        eprintln!("schemas not written: {error}");
    }
    Loaded { config: to_config(store.settings()), store }
}

pub fn to_config(settings: &DaemonSettings) -> Config {
    Config {
        shell: settings.terminal.shell.clone(),
        scrollback: settings.terminal.scrollback,
        shell_integration: settings.terminal.shell_integration,
        names_from_prompt: settings.projects.names_from_prompt,
        elsewhere_after: Duration::from_secs(settings.projects.elsewhere_after_seconds),
        idle_exit: Duration::from_secs(settings.idle_exit_seconds),
        watch_mode: match settings.watch.mode {
            molf_settings::daemon::WatchMode::Auto => molf_watch::WatchMode::Auto,
            molf_settings::daemon::WatchMode::Poll => molf_watch::WatchMode::Poll,
        },
        reconcile_interval: Duration::from_secs(settings.watch.reconcile_interval_seconds),
        poll_interval: Duration::from_secs(settings.watch.poll_interval_seconds),
    }
}

/// Starts watching the directory — not the inode, so an editor that saves
/// through a rename is still seen (S11) — and hangs the store on the hub.
pub fn watch(hub: &Arc<Hub>, loaded: Loaded) {
    let file = Arc::new(DaemonConfigFile { store: Mutex::new(loaded.store), _watch: Mutex::new(None) });
    let weak_hub = Arc::downgrade(hub);
    let weak_file = Arc::downgrade(&file);
    let started = Watch::start(
        &hub.dirs.config,
        &["daemon.json"],
        molf_settings::watch::DEBOUNCE,
        move |_, content| {
            let (Some(hub), Some(file)) = (weak_hub.upgrade(), weak_file.upgrade()) else { return };
            // `ingest` dedupes by content, our own writes included.
            let changed = file.store.lock().unwrap().ingest(content);
            if changed {
                applied(&hub, &file);
            }
        },
    );
    match started {
        Ok(watch) => *file._watch.lock().unwrap() = Some(watch),
        Err(error) => eprintln!("daemon.json is not watched: {error}"),
    }
    let _ = hub.config_file.set(file);
}

/// New values take effect where that is safe (S11): the shell and its
/// environment for processes started from now on, intervals and the watch mode
/// at once, and nothing by quietly killing work.
fn applied(hub: &Arc<Hub>, file: &DaemonConfigFile) {
    let (config, snapshot) = {
        let store = file.store.lock().unwrap();
        (to_config(store.settings()), to_wire(store.snapshot()))
    };
    hub.set_config(config.clone());
    if let Some(services) = hub.services.get() {
        services.apply_config(&config);
    }
    hub.broadcast_settings(Update::DaemonSettings(snapshot));
}

fn to_wire(snapshot: &Snapshot) -> DaemonSettingsSnapshot {
    DaemonSettingsSnapshot {
        revision: snapshot.revision.clone(),
        values: snapshot.values.clone(),
        overridden: snapshot.overridden.clone(),
        problems: snapshot
            .problems
            .iter()
            .map(|p| SettingsProblem { message: p.message.clone(), line: p.line, column: p.column })
            .collect(),
        path: snapshot.path.clone(),
    }
}

pub fn snapshot(hub: &Arc<Hub>) -> Result<DaemonSettingsSnapshot, CallError> {
    let file = hub.config_file.get().ok_or_else(|| CallError::new(ErrorCode::Unsupported))?;
    Ok(to_wire(file.store.lock().unwrap().snapshot()))
}

pub fn configure(hub: &Arc<Hub>, expected_revision: &str, patch: Vec<SettingsEdit>) -> Result<DaemonSettingsSnapshot, CallError> {
    let file = hub.config_file.get().ok_or_else(|| CallError::new(ErrorCode::Unsupported))?;
    let edits: Vec<Edit> = patch
        .into_iter()
        .map(|edit| match edit {
            SettingsEdit::Set { path, value } => Edit::Set { path, value },
            SettingsEdit::Reset { path } => Edit::Reset { path },
        })
        .collect();
    let outcome = {
        let mut store = file.store.lock().unwrap();
        store.apply(expected_revision, &edits).map(to_wire)
    };
    match outcome {
        Ok(snapshot) => {
            applied(hub, file);
            Ok(snapshot)
        }
        // Somebody's editor got there first. Nothing was written; the caller
        // keeps its draft and is told what the file says now (PR17).
        Err(ApplyError::Conflict(current)) => {
            Err(CallError::mismatch(ErrorCode::Conflict, expected_revision, &current.revision))
        }
        Err(ApplyError::Broken(problem)) => Err(CallError::new(ErrorCode::Refused).with_message(problem.message)),
        Err(ApplyError::Invalid(problems)) => Err(CallError::new(ErrorCode::Refused)
            .with_message(problems.into_iter().map(|p| p.message).collect::<Vec<_>>().join("; "))),
        Err(ApplyError::Edit(error)) => Err(CallError::failed(error.to_string())),
        // Never reported as saved (S10).
        Err(ApplyError::Io(error)) => Err(CallError::failed(error.to_string())),
    }
}
