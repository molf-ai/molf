//! `daemon.json`: the daemon reads and watches it; nobody else touches it
//! (C1). A window opens the file in an editor like any other (C5), and a
//! client connecting never pushes its own idea of the configuration.

use std::{
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use molf_platform::{Dirs, Platform};
use molf_settings::{
    DaemonSettings, Store, Watch,
    daemon::{OptionAsAlt, OptionSide},
};

use crate::{config::Config, hub::Hub};

/// The store, the watch that feeds it, and the hub it feeds. Dropping it
/// stops the watch.
pub struct DaemonConfigFile {
    store: Arc<Mutex<Store<DaemonSettings>>>,
    /// Set once the hub exists; before that a change only lands in the store,
    /// and `attach` hands the hub whatever the store holds by then.
    hub: Arc<OnceLock<Weak<Hub>>>,
    _watch: Option<Watch>,
}

/// Read `daemon.json` and start watching it — the directory, not the inode,
/// so an editor that saves through a rename is still seen (C4). The watch
/// starts from what the store read, so a save in between is not lost.
pub fn open(dirs: &Dirs) -> DaemonConfigFile {
    let store = Store::<DaemonSettings>::open(dirs.daemon_file(), Platform::current());
    log_problems(&store);
    // Written only when it differs: the schema is what makes the file
    // checkable in an editor (C2).
    if let Err(error) = molf_settings::schema::write_all(&dirs.schemas_dir(), Platform::current()) {
        tracing::warn!("schemas not written: {error}");
    }

    let files = vec![((), dirs.daemon_file(), store.snapshot().revision)];
    let store = Arc::new(Mutex::new(store));
    let hub: Arc<OnceLock<Weak<Hub>>> = Arc::new(OnceLock::new());
    let (watched_store, watched_hub) = (store.clone(), hub.clone());
    let watch = Watch::start(files, molf_settings::watch::DEBOUNCE, move |(), content| {
        let mut store = watched_store.lock().unwrap();
        // `ingest` dedupes by content.
        if store.ingest(content) {
            log_problems(&store);
            // New values take effect for what starts from now on: a running
            // shell is never restarted to apply a setting.
            if let Some(hub) = watched_hub.get().and_then(Weak::upgrade) {
                hub.set_config(to_config(store.settings()));
            }
        }
    });
    let watch = match watch {
        Ok(watch) => Some(watch),
        Err(error) => {
            tracing::warn!("daemon.json is not watched: {error}");
            None
        }
    };
    DaemonConfigFile { store, hub, _watch: watch }
}

impl DaemonConfigFile {
    /// What the store holds now, to build the hub with.
    pub fn config(&self) -> Config {
        to_config(self.store.lock().unwrap().settings())
    }

    /// From now on every change goes to `hub`. Under the store's lock, so a
    /// change that arrived after `config` was taken is handed over here
    /// rather than dropped.
    pub fn attach(&self, hub: &Arc<Hub>) {
        let store = self.store.lock().unwrap();
        let _ = self.hub.set(Arc::downgrade(hub));
        hub.set_config(to_config(store.settings()));
    }
}

fn to_config(settings: &DaemonSettings) -> Config {
    Config {
        shell: settings.terminal.shell.as_ref().map(|program| program.as_str().to_string()),
        scrollback: settings.terminal.scrollback,
        shell_integration: settings.terminal.shell_integration,
        option_as_alt: match settings.terminal.option_as_alt {
            OptionAsAlt::Both(false) => molf_session::OptionAsAlt::False,
            OptionAsAlt::Both(true) => molf_session::OptionAsAlt::True,
            OptionAsAlt::Side(OptionSide::Left) => molf_session::OptionAsAlt::Left,
            OptionAsAlt::Side(OptionSide::Right) => molf_session::OptionAsAlt::Right,
        },
        names_from_prompt: settings.sessions.names_from_prompt,
        names_from_agent: settings.sessions.names_from_agent,
        idle_exit: Duration::from_secs(settings.idle_exit_seconds),
        tray: settings.tray,
        voice: settings.voice.clone(),
        remote: settings.remote.clone(),
        extra_keys: settings
            .mobile
            .extra_keys
            .iter()
            .map(|row| {
                row.iter()
                    .map(|key| molf_proto::ExtraKey {
                        key: key.key().to_string(),
                        popup: key.popup().map(str::to_string),
                    })
                    .collect()
            })
            .collect(),
    }
}

fn log_problems(store: &Store<DaemonSettings>) {
    for problem in &store.snapshot().problems {
        // A place and a reason; never the content of the file.
        tracing::warn!("{problem}");
    }
}
