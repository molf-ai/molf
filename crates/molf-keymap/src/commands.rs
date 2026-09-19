//! One namespace for every command, whoever contributed it.
//!
//! A user writing `keymap.json` should not have to know whether `scm::commit`
//! is built in or comes from a plugin — the name is the name. The registry is
//! what makes that possible: built-in names come from GPUI's action registry,
//! plugin names come from manifests, and both resolve to a `Box<dyn Action>`.
//!
//! The alternative — a separate syntax for plugin commands, as orca does with
//! `contributes.keybindings` — was rejected here: it makes the file explain an
//! implementation detail of the host to the person editing it.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use gpui::{Action, App};
use serde::Deserialize;

use crate::actions;

/// What a plugin declares about itself. Only the part this spike needs: the
/// commands it contributes and what they are called in front of a human.
#[derive(Debug, Clone, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    #[serde(default)]
    pub commands: Vec<PluginCommand>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PluginCommand {
    /// Id inside the plugin. The full name is `<plugin>::<command>`.
    pub id: String,
    /// What a human sees in the palette. English, and a whole string —
    /// see D3 in docs/decisions.md.
    pub title: String,
    /// The key the plugin asks for. A wish, not a claim: the user's keymap and
    /// the conflict rules decide whether it is granted.
    #[serde(default)]
    pub key: Option<String>,
    /// Where the command applies, as a key context predicate.
    #[serde(default)]
    pub context: Option<String>,
}

/// A command that can be bound to a key or shown in the palette.
#[derive(Debug, Clone)]
pub struct Command {
    pub name: String,
    pub title: String,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Registered by the binary itself.
    Builtin,
    /// Contributed by a plugin, by its id.
    Plugin(String),
}

/// Every command the application knows about right now.
#[derive(Default)]
pub struct Commands {
    by_name: BTreeMap<String, Command>,
    /// Default keys asked for by plugins, kept apart from the user's keymap.
    wishes: Vec<(String, PluginCommand)>,
}

impl Commands {
    /// Take the built-in half from GPUI: the names are exactly the actions the
    /// binary linked in, so a command cannot exist without something to run.
    pub fn from_app(cx: &App) -> Self {
        let mut this = Self::default();
        for name in cx.all_action_names() {
            // The plugin carrier is machinery, not a command a human picks.
            if *name == <actions::Run as Action>::name_for_type() {
                continue;
            }
            this.by_name.insert(
                (*name).to_string(),
                Command {
                    name: (*name).to_string(),
                    title: humanise(name),
                    source: Source::Builtin,
                },
            );
        }
        this
    }

    /// Add what a plugin brought. Names are prefixed with the plugin id, so a
    /// plugin cannot shadow a built-in command or another plugin's.
    pub fn add_plugin(&mut self, manifest: &PluginManifest) {
        for command in &manifest.commands {
            let name = format!("{}::{}", manifest.id, command.id);
            self.by_name.insert(
                name.clone(),
                Command {
                    name: name.clone(),
                    title: command.title.clone(),
                    source: Source::Plugin(manifest.id.clone()),
                },
            );
            if command.key.is_some() {
                self.wishes.push((manifest.id.clone(), command.clone()));
            }
        }
    }

    pub fn get(&self, name: &str) -> Option<&Command> {
        self.by_name.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.by_name.keys().map(String::as_str)
    }

    pub fn all(&self) -> impl Iterator<Item = &Command> {
        self.by_name.values()
    }

    pub fn plugin_wishes(&self) -> &[(String, PluginCommand)] {
        &self.wishes
    }

    /// Turn a name from the keymap into something GPUI can dispatch.
    ///
    /// Built-in names go through GPUI's registry, which also validates the
    /// arguments against the action's own type. A plugin name has no type to
    /// validate against, so it becomes `plugin::Run` with the ids inside.
    pub fn build(
        &self,
        cx: &App,
        name: &str,
        args: Option<serde_json::Value>,
    ) -> Result<Box<dyn Action>> {
        match self.by_name.get(name).map(|command| &command.source) {
            Some(Source::Plugin(plugin)) => {
                let command = name
                    .strip_prefix(&format!("{plugin}::"))
                    .expect("plugin command names are built with that prefix");
                Ok(actions::Run { plugin: plugin.clone(), command: command.to_string() }
                    .boxed_clone())
            }
            _ => cx
                .build_action(name, args)
                .map_err(|error| anyhow!("{error}")),
        }
    }
}

/// `workspace::SplitRight` → `Split right`. A stopgap with a deliberate shape:
/// the day a command needs a real name in a real language, the name has to come
/// from the same place the command does — the action's own declaration or the
/// plugin's manifest — not from a transformation of its identifier.
fn humanise(name: &str) -> String {
    let tail = name.rsplit("::").next().unwrap_or(name);
    let mut out = String::new();
    for (index, ch) in tail.char_indices() {
        if ch.is_uppercase() && index > 0 {
            out.push(' ');
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}
