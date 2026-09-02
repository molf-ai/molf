//! How a keystroke becomes an action in molf.
//!
//! The spike's claim is that the host writes almost none of this: GPUI already
//! owns the matcher, the chord state and the dispatch tree, so what is left is
//! the *policy* — which layers exist, who may contribute a command, what
//! happens to a broken line, and who ends up owning a key when a terminal is
//! sitting under the cursor wanting all of them.

pub mod actions;
pub mod commands;
pub mod edit;
pub mod file;
pub mod schema;


use gpui::App;

pub use commands::{Commands, PluginManifest};
pub use file::{Entry, Layer, Loaded, Platform, Problem};

/// Everything that was read, in the order it is applied.
#[derive(Default)]
pub struct Keymaps {
    pub problems: Vec<Problem>,
    entries: Vec<Entry>,
}

impl Keymaps {
    /// Apply the layers, weakest first.
    ///
    /// Order is the whole priority mechanism — the same choice VSCode makes
    /// (its resolver walks the concatenated list backwards) and Zed makes
    /// (later bindings win at equal context depth). No weights, no numbers in
    /// the file, nothing for a user to reason about beyond "mine wins".
    pub fn apply(
        cx: &mut App,
        commands: &Commands,
        layers: &[(Layer, &str)],
    ) -> Self {
        let mut this = Self::default();
        // Nothing is cleared: the widget library installed its own bindings
        // (an input field's editing keys, a menu's arrows) before us, and they
        // stay. Ours are added on top; a context that is deeper on the focus
        // path wins, which is how the terminal keeps `tab` and `ctrl-c`.

        // Weakest first: default → plugin → user.
        let mut ordered: Vec<_> = layers.iter().collect();
        ordered.sort_by_key(|(layer, _)| std::cmp::Reverse(*layer as u32));

        for (layer, text) in ordered {
            let loaded = file::load(text, *layer, commands, cx);
            this.problems.extend(loaded.problems);
            this.entries.extend(loaded.entries);
            cx.bind_keys(loaded.bindings);
        }

        this
    }

    /// Which key runs this command right now, and which layer decided that.
    ///
    /// The layer is half the answer and the more useful half: "cmd-d · platform
    /// default" tells a person both what to press and where to change it. It is
    /// what VSCode puts in the "Source" column of its keyboard shortcuts editor.
    pub fn binding_for(&self, command: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.command == command)
            .min_by_key(|entry| entry.layer as u32)
    }

    /// Everything bound, strongest layer first. The list a shortcuts screen is.
    pub fn entries(&self) -> Vec<&Entry> {
        let mut entries: Vec<&Entry> = self.entries.iter().collect();
        entries.sort_by_key(|entry| (entry.layer as u32, entry.command.clone()));
        entries
    }

    /// What to show a human. One line per problem, with a place in it.
    pub fn report(&self) -> Option<String> {
        if self.problems.is_empty() {
            return None;
        }
        let mut report = format!("{} problems in the keymap:\n", self.problems.len());
        for problem in &self.problems {
            report.push_str(&format!("  {problem}\n"));
        }
        Some(report)
    }
}

/// Turn the keys a plugin asked for into a keymap layer.
///
/// A plugin does not get to *bind* anything: it names a wish, and the wish
/// enters as the weakest layer above the defaults, so the user's file always
/// wins and a plugin can never take a key away from the built-in one.
pub fn plugin_layer(commands: &Commands) -> String {
    let mut sections = Vec::new();
    for (plugin, command) in commands.plugin_wishes() {
        let Some(key) = &command.key else { continue };
        sections.push(serde_json::json!({
            "context": command.context.clone().unwrap_or_else(|| "Workspace".to_string()),
            "bindings": { key: format!("{plugin}::{}", command.id) },
        }));
    }
    serde_json::to_string_pretty(&serde_json::Value::Array(sections)).unwrap_or_else(|_| "[]".into())
}
