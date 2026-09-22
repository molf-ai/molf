//! `daemon.json`: the daemon reads and watches it; nobody else touches it
//! (C1). A window opens the file in an editor like any other (C5), and a
//! client connecting never pushes its own idea of the configuration.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use molf_settings::{DaemonSettings, Platform, Store, Watch, paths::Dirs};

use crate::{config::Config, hub::Hub};

pub struct Loaded {
    pub config: Config,
    store: Store<DaemonSettings>,
}

/// The store and the watch that feeds it; dropping it stops the watch.
pub struct DaemonConfigFile {
    store: Mutex<Store<DaemonSettings>>,
    _watch: Mutex<Option<Watch>>,
}

pub fn load(dirs: &Dirs) -> Loaded {
    let store = Store::<DaemonSettings>::open(dirs.daemon_file(), Platform::current());
    for problem in &store.snapshot().problems {
        // A place and a reason; never the content of the file.
        eprintln!("daemon.json:{}:{}: {}", problem.line, problem.column, problem.message);
    }
    // Written only when it differs: the schema is what makes the file
    // checkable in an editor (C2).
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
        names_from_prompt: settings.sessions.names_from_prompt,
        idle_exit: Duration::from_secs(settings.idle_exit_seconds),
    }
}

/// Starts watching the directory — not the inode, so an editor that saves
/// through a rename is still seen (C4) — and hangs the store on the hub. New
/// values take effect for what starts from now on: a running shell is never
/// restarted to apply a setting.
pub fn watch(hub: &Arc<Hub>, loaded: Loaded) {
    let file = Arc::new(DaemonConfigFile { store: Mutex::new(loaded.store), _watch: Mutex::new(None) });
    let weak_hub = Arc::downgrade(hub);
    let weak_file = Arc::downgrade(&file);
    let started = Watch::start(&hub.dirs.config, &["daemon.json"], molf_settings::watch::DEBOUNCE, move |_, content| {
        let (Some(hub), Some(file)) = (weak_hub.upgrade(), weak_file.upgrade()) else { return };
        // `ingest` dedupes by content.
        let mut store = file.store.lock().unwrap();
        if store.ingest(content) {
            for problem in &store.snapshot().problems {
                eprintln!("daemon.json:{}:{}: {}", problem.line, problem.column, problem.message);
            }
            hub.set_config(to_config(store.settings()));
        }
    });
    match started {
        Ok(watch) => *file._watch.lock().unwrap() = Some(watch),
        Err(error) => eprintln!("daemon.json is not watched: {error}"),
    }
    let _ = hub.config_file.set(file);
}
