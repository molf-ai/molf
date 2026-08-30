//! The registry: what the plugins have put into the application.
//!
//! The registry parses the manifests and files the contributions into a single
//! list — the same one that holds the built-in commands and panels. That is
//! the customisation mechanism itself: the user moves, rebinds and hides a
//! plugin's contribution exactly as they would a built-in one, because to them
//! the two are of the same kind.
//!
//! An important consequence: **a contribution exists even if the plugin's code
//! never ran.** The icon in the side strip, the panel title, the command in
//! the palette — these are data from the manifest. A plugin that failed to
//! start stays visible and switchable, instead of disappearing together with
//! its button.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use molf_contract::{Dock, Icon, Manifest, Permission};

/// An installed plugin.
#[derive(Debug, Clone)]
pub struct Installed {
    pub manifest: Manifest,
    /// The directory it was installed from.
    pub dir: PathBuf,
    /// The user's consent to the current set of permissions.
    pub consent: Consent,
    /// Switched off by the user — the contributions stay visible, the code
    /// does not run.
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// The permissions have not been shown yet.
    NotAsked,
    Granted,
    Denied,
}

/// A panel that made it into the side strip.
#[derive(Debug, Clone)]
pub struct ViewSlot {
    pub plugin: String,
    pub view: String,
    pub title: String,
    pub icon: Icon,
    /// The side the panel currently sits on: the default comes from the
    /// manifest, but the user is entitled to override it.
    pub dock: Dock,
    /// Hidden by the user.
    pub hidden: bool,
}

/// A command in the palette.
#[derive(Debug, Clone)]
pub struct CommandSlot {
    pub plugin: String,
    pub id: String,
    pub title: String,
    pub key: Option<String>,
}

#[derive(Debug, Default)]
pub struct Registry {
    plugins: Vec<Installed>,
    views: Vec<ViewSlot>,
    commands: Vec<CommandSlot>,
    /// The user's overrides: `plugin.contribution` → side.
    dock_overrides: HashMap<String, Dock>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the manifest from a directory and parse its contributions.
    pub fn install(&mut self, dir: &Path) -> anyhow::Result<&Installed> {
        let path = dir.join("plugin.json");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        let manifest: Manifest = serde_json::from_str(&text)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;

        for view in &manifest.contributes.views {
            let key = format!("{}.{}", manifest.id, view.id);
            self.views.push(ViewSlot {
                plugin: manifest.id.clone(),
                view: view.id.clone(),
                title: view.title.clone(),
                icon: view.icon,
                dock: self.dock_overrides.get(&key).copied().unwrap_or(view.dock),
                hidden: false,
            });
        }
        for cmd in &manifest.contributes.commands {
            self.commands.push(CommandSlot {
                plugin: manifest.id.clone(),
                id: cmd.id.clone(),
                title: cmd.title.clone(),
                key: cmd.default_key.clone(),
            });
        }

        self.plugins.push(Installed {
            manifest,
            dir: dir.to_path_buf(),
            consent: Consent::NotAsked,
            enabled: true,
        });
        Ok(self.plugins.last().unwrap())
    }

    pub fn plugins(&self) -> &[Installed] {
        &self.plugins
    }

    pub fn views(&self) -> impl Iterator<Item = &ViewSlot> {
        self.views.iter().filter(|v| !v.hidden)
    }

    pub fn commands(&self) -> &[CommandSlot] {
        &self.commands
    }

    pub fn plugin(&self, id: &str) -> Option<&Installed> {
        self.plugins.iter().find(|p| p.manifest.id == id)
    }

    pub fn grant(&mut self, id: &str) {
        if let Some(p) = self.plugins.iter_mut().find(|p| p.manifest.id == id) {
            p.consent = Consent::Granted;
        }
    }

    pub fn deny(&mut self, id: &str) {
        if let Some(p) = self.plugins.iter_mut().find(|p| p.manifest.id == id) {
            p.consent = Consent::Denied;
        }
    }

    /// The user moved the panel to the other side.
    pub fn set_dock(&mut self, plugin: &str, view: &str, dock: Dock) {
        self.dock_overrides.insert(format!("{plugin}.{view}"), dock);
        if let Some(v) = self
            .views
            .iter_mut()
            .find(|v| v.plugin == plugin && v.view == view)
        {
            v.dock = dock;
        }
    }

    /// The user hid the panel.
    pub fn set_hidden(&mut self, plugin: &str, view: &str, hidden: bool) {
        if let Some(v) = self
            .views
            .iter_mut()
            .find(|v| v.plugin == plugin && v.view == view)
        {
            v.hidden = hidden;
        }
    }

    /// Whether the plugin is allowed to run this program.
    ///
    /// The host checks it, not the plugin, and it checks by program name
    /// rather than by command string: a string can be composed to look like
    /// one thing and run another.
    pub fn may_run(&self, plugin: &str, program: &str) -> bool {
        let Some(p) = self.plugin(plugin) else {
            return false;
        };
        if p.consent != Consent::Granted {
            return false;
        }
        p.manifest.permissions.iter().any(|perm| match perm {
            Permission::ProcessRun { programs } => programs.iter().any(|x| x == program),
        })
    }
}
