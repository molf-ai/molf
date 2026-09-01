//! Strings that belong to a plugin.
//!
//! The host shows some of a plugin's text *before the plugin runs at all*: the
//! command palette lists its commands, the keymap editor names them, the plugin
//! list shows its title — and all of that has to work while the plugin is
//! disabled, broken, or simply not activated yet. Those strings cannot be "ask
//! the plugin"; they are data, and the host renders them.
//!
//! So the host translates somebody else's catalogue at runtime, for keys it
//! never saw at compile time. That is precisely what a runtime loader does and
//! what generated code cannot: the domain is chosen at runtime, the key is a
//! string, and the catalogue arrives as bytes from inside the plugin's own
//! artefact — no file next to the executable, so D12 still holds.

use std::{borrow::Cow, collections::HashMap};

use fluent_bundle::FluentArgs;
use i18n_embed::{I18nAssets, fluent::FluentLanguageLoader};
use unic_langid::LanguageIdentifier;

/// What a plugin sends instead of a finished sentence.
///
/// The alternative — the plugin renders its own text and the host prints it —
/// looks simpler until three questions are asked: who translates a plugin
/// nobody's author still maintains; how the host checks a catalogue it never
/// sees; and what a Fluent runtime costs inside every `.wasm`. A key with
/// arguments answers all three: the strings stay data, in one place, and the
/// plugin carries no localisation machinery at all.
#[derive(Debug, Clone)]
pub struct Message {
    pub key: String,
    pub args: Vec<(String, ArgValue)>,
}

/// Fluent substitutes strings and numbers, so the contract carries exactly
/// those two. Anything richer is formatting, and formatting belongs to the
/// catalogue.
#[derive(Debug, Clone)]
pub enum ArgValue {
    Text(String),
    Number(f64),
}

/// Anywhere the contract holds text a person reads, it holds this instead of a
/// bare string. The three cases are not a convenience — they are the three
/// different things a plugin can mean, and today's contract cannot tell them
/// apart:
///
///   * a **message** of the plugin's own, rendered by the host from the
///     plugin's catalogue in the user's language;
///   * **data** — a branch name, a path, a line of command output. Never
///     translated, and marking it so is the only way the host can know;
///   * a **standard label** — "Cancel", "Retry". The plugin names the role and
///     the host supplies the word, exactly as it already names a tone
///     (`danger`) instead of a colour. Otherwise every plugin ships its own
///     "Cancel" and the interface speaks in five slightly different voices.
#[derive(Debug, Clone)]
pub enum Label {
    Message(Message),
    Data(String),
    Standard(Standard),
}

/// The closed set the host owns. Closed on purpose: it is a vocabulary, and a
/// vocabulary that anyone can extend is just strings again.
///
/// Note that entries **carry their arguments**. A standard label is not always
/// a bare word — "Delete { $name }?" is just as common as "Cancel" — and if the
/// vocabulary were an enum without payload, every plugin needing a parameter
/// would fall back to writing its own sentence, which is precisely what the
/// vocabulary exists to prevent.
///
/// In WIT this is a `variant`, so the arguments and their types are part of the
/// contract: the plugin cannot pass a string where the sentence counts things,
/// and the host cannot change the shape of a message without breaking the build
/// of everyone who sends it.
#[derive(Debug, Clone)]
pub enum Standard {
    Cancel,
    Retry,
    /// `$name` — what is about to be deleted. The plugin supplies data, the
    /// host supplies the sentence around it.
    DeleteItem(String),
    /// `$count` — the plural form is picked by the host's catalogue, so the
    /// plugin ships no grammar at all.
    CloseTabs(f64),
}

/// A plugin's catalogues, exactly as they travel inside its artefact.
#[derive(Clone)]
pub struct PluginCatalogue {
    pub plugin: String,
    /// Language tag → the `.ftl` text the plugin ships.
    pub languages: HashMap<String, String>,
}

/// Catalogue bytes, addressed the way the loader asks for them.
struct PluginAssets {
    files: HashMap<String, Vec<u8>>,
}

impl I18nAssets for PluginAssets {
    fn get_files(&self, file_path: &str) -> Vec<Cow<'_, [u8]>> {
        self.files
            .get(file_path)
            .map(|bytes| vec![Cow::Borrowed(bytes.as_slice())])
            .unwrap_or_default()
    }

    fn filenames_iter(&self) -> Box<dyn Iterator<Item = String> + '_> {
        Box::new(self.files.keys().cloned())
    }
}

/// Every installed plugin's strings: one loader per plugin, one namespace per
/// plugin, and no way for one plugin's key to collide with another's.
///
/// The catalogues are kept, not just the loaders, because the language can
/// change while molf runs and every plugin has to follow. Pumpkin — the only
/// project found that ships this same model — bakes the locale into the
/// message itself (`Custom { locale }`), and pays for it: a message built for
/// one player cannot be sent to another who reads a different language. The
/// language belongs to the moment of rendering, not to the message.
#[derive(Default)]
pub struct PluginStrings {
    loaders: HashMap<String, FluentLanguageLoader>,
    catalogues: HashMap<String, PluginCatalogue>,
    language: String,
}

impl PluginStrings {
    /// Install a plugin's catalogue for the given language.
    ///
    /// English is mandatory: it is the fallback, and a plugin without it would
    /// show raw keys to everyone whose language it did not translate.
    pub fn install(&mut self, catalogue: &PluginCatalogue, language: &str) -> Result<(), String> {
        self.load(catalogue, language)?;
        self.language = language.to_string();
        self.catalogues.insert(catalogue.plugin.clone(), catalogue.clone());
        Ok(())
    }

    /// Switch every installed plugin to a new language.
    ///
    /// Rebuilding the loaders is the whole of it — the catalogues never left.
    pub fn set_language(&mut self, language: &str) -> Result<(), String> {
        let catalogues: Vec<PluginCatalogue> = self.catalogues.values().cloned().collect();
        for catalogue in &catalogues {
            self.load(catalogue, language)?;
        }
        self.language = language.to_string();
        Ok(())
    }

    /// Which language the plugin strings are currently rendered in.
    pub fn language(&self) -> &str {
        &self.language
    }

    fn load(&mut self, catalogue: &PluginCatalogue, language: &str) -> Result<(), String> {
        if !catalogue.languages.contains_key("en") {
            return Err(format!("{}: no English catalogue", catalogue.plugin));
        }

        // The namespace is the plugin's id, and the host is what makes it so —
        // not a convention the plugin is asked to follow. Pumpkin lets a plugin
        // pick its own namespace string and documents the write as "adds or
        // overrides"; a plugin there can quietly overwrite system messages.
        let domain = format!("plugin:{}", catalogue.plugin);
        let files = catalogue
            .languages
            .iter()
            .map(|(tag, source)| (format!("{tag}/{domain}.ftl"), source.clone().into_bytes()))
            .collect();
        let assets = PluginAssets { files };

        let english: LanguageIdentifier = "en".parse().expect("en parses");
        let loader = FluentLanguageLoader::new(domain, english);
        let requested: LanguageIdentifier = language.parse().map_err(|_| "bad language tag")?;

        i18n_embed::select(&loader, &assets, &[requested]).map_err(|error| error.to_string())?;
        loader.set_use_isolating(false);

        self.loaders.insert(catalogue.plugin.clone(), loader);
        Ok(())
    }

    /// Render a message a plugin sent for display.
    ///
    /// Note what is *not* here: no way for a plugin to name another plugin's
    /// key, and no way to name one of ours. Its keys are looked up in its own
    /// loader, and there is no syntax for anything else — the same shape as
    /// plugin settings, where the path is relative and a wider one cannot be
    /// spelled.
    pub fn render(&self, plugin: &str, message: &Message) -> String {
        let Some(loader) = self.loaders.get(plugin) else {
            return message.key.clone();
        };
        if !loader.has(&message.key) {
            // Visibly wrong, and it names the culprit.
            return format!("{}:{}", plugin, message.key);
        }
        if message.args.is_empty() {
            return loader.get(&message.key);
        }

        // The types have to survive the crossing: `count` as a string makes
        // Fluent pick the "other" form for 1, and nothing warns about it.
        let mut args = FluentArgs::new();
        for (name, value) in &message.args {
            match value {
                ArgValue::Text(text) => args.set(name.as_str(), text.as_str()),
                ArgValue::Number(number) => args.set(name.as_str(), *number),
            }
        }
        loader.get_args_fluent(&message.key, Some(&args))
    }

    /// Render anything the contract calls a label.
    ///
    /// The standard vocabulary comes from the *host's* catalogue, so a
    /// plugin's "Cancel" is our "Cancel", in every language we ship, without
    /// the plugin carrying the word at all.
    ///
    /// Note the `t!` calls rather than `loader.get("common-cancel")`: the
    /// catalogue gate finds keys by looking for the macro, so a key fetched any
    /// other way reads to it as dead. Discovered by the gate failing on exactly
    /// this — which is the gate doing its job.
    pub fn render_label(&self, plugin: &str, label: &Label) -> String {
        match label {
            Label::Message(message) => self.render(plugin, message),
            // Data crosses untouched. This is the case that a bare `string` in
            // the contract silently merged with the others.
            Label::Data(text) => text.clone(),
            Label::Standard(Standard::Cancel) => crate::t!("common-cancel"),
            Label::Standard(Standard::Retry) => crate::t!("common-retry"),
            Label::Standard(Standard::DeleteItem(name)) => {
                crate::t!("common-delete-item", name = name.clone())
            }
            Label::Standard(Standard::CloseTabs(count)) => {
                crate::t!("common-close-tabs", count = count)
            }
        }
    }

    /// Resolve a `%key%` reference out of a plugin's manifest.
    ///
    /// The `%…%` spelling is VSCode's and worth copying for one reason: the
    /// manifest stays readable as data. A field either holds a literal or names
    /// a message, and telling the two apart needs no schema.
    pub fn manifest_value<'a>(&self, plugin: &str, value: &'a str) -> Cow<'a, str> {
        let Some(key) = value.strip_prefix('%').and_then(|rest| rest.strip_suffix('%')) else {
            return Cow::Borrowed(value);
        };
        match self.loaders.get(plugin) {
            Some(loader) if loader.has(key) => Cow::Owned(loader.get(key)),
            // A key the plugin failed to declare shows as the key itself:
            // wrong on screen, but visibly wrong, and it names the culprit.
            _ => Cow::Borrowed(value),
        }
    }
}

/// What is wrong with a plugin's catalogue.
///
/// Validation happens **at install time**, and it is the only gate in this
/// design. Of seven platforms surveyed, exactly one validates a plugin's
/// catalogue at all (Home Assistant's `hassfest`: schema, placeholder
/// agreement, no markup in strings) — everywhere else a broken catalogue is
/// discovered by a user. It costs a hundred lines, so there is no excuse.
#[derive(Debug, PartialEq)]
pub enum Fault {
    /// No English catalogue. English is the fallback for every other language,
    /// so without it a user whose language is missing sees keys.
    NoEnglish,
    /// The catalogue is not valid Fluent. Refuse it rather than half-load it:
    /// a partially parsed catalogue fails one message at a time, in front of a
    /// person.
    Unparsable { language: String, detail: String },
    /// A translation substitutes different variables than English. This is the
    /// failure that silently produces sentences with holes in them.
    ArgumentsDiffer { language: String, key: String },
    /// A translation for a message English does not have — dead weight, and a
    /// sign the catalogues drifted apart.
    Orphaned { language: String, key: String },
}

/// Messages not translated in some language. Not a fault: falling back to
/// English per message is the *normal* mode, not an exception — every surveyed
/// platform relies on it, and none blocks publishing over it.
#[derive(Debug)]
pub struct Untranslated {
    pub language: String,
    pub keys: Vec<String>,
}

/// Check a plugin's catalogue before installing it.
pub fn validate(catalogue: &PluginCatalogue) -> (Vec<Fault>, Vec<Untranslated>) {
    use fluent_syntax::{ast, parser};

    let mut faults = Vec::new();
    let mut untranslated = Vec::new();

    let read = |source: &str| -> Result<HashMap<String, Vec<String>>, String> {
        let resource = parser::parse(source).map_err(|(_, errors)| format!("{errors:?}"))?;
        let mut messages = HashMap::new();
        for entry in &resource.body {
            let ast::Entry::Message(message) = entry else { continue };
            let mut variables = Vec::new();
            if let Some(value) = &message.value {
                collect_variables(value, &mut variables);
            }
            variables.sort();
            variables.dedup();
            messages.insert(message.id.name.to_string(), variables);
        }
        Ok(messages)
    };

    let Some(english_source) = catalogue.languages.get("en") else {
        return (vec![Fault::NoEnglish], untranslated);
    };
    let english = match read(english_source) {
        Ok(messages) => messages,
        Err(detail) => {
            faults.push(Fault::Unparsable { language: "en".to_string(), detail });
            return (faults, untranslated);
        }
    };

    for (language, source) in &catalogue.languages {
        if language == "en" {
            continue;
        }
        let translated = match read(source) {
            Ok(messages) => messages,
            Err(detail) => {
                faults.push(Fault::Unparsable { language: language.clone(), detail });
                continue;
            }
        };

        for (key, variables) in &translated {
            match english.get(key) {
                Some(expected) if expected != variables => faults.push(Fault::ArgumentsDiffer {
                    language: language.clone(),
                    key: key.clone(),
                }),
                None => faults.push(Fault::Orphaned {
                    language: language.clone(),
                    key: key.clone(),
                }),
                _ => {}
            }
        }

        let mut missing: Vec<String> = english
            .keys()
            .filter(|key| !translated.contains_key(*key))
            .cloned()
            .collect();
        if !missing.is_empty() {
            missing.sort();
            untranslated.push(Untranslated { language: language.clone(), keys: missing });
        }
    }

    (faults, untranslated)
}

fn collect_variables(pattern: &fluent_syntax::ast::Pattern<&str>, into: &mut Vec<String>) {
    use fluent_syntax::ast;
    for element in &pattern.elements {
        let ast::PatternElement::Placeable { expression } = element else { continue };
        collect_from_expression(expression, into);
    }
}

fn collect_from_expression(expression: &fluent_syntax::ast::Expression<&str>, into: &mut Vec<String>) {
    use fluent_syntax::ast;
    match expression {
        ast::Expression::Inline(inline) => collect_from_inline(inline, into),
        ast::Expression::Select { selector, variants } => {
            collect_from_inline(selector, into);
            for variant in variants {
                collect_variables(&variant.value, into);
            }
        }
    }
}

fn collect_from_inline(inline: &fluent_syntax::ast::InlineExpression<&str>, into: &mut Vec<String>) {
    use fluent_syntax::ast;
    if let ast::InlineExpression::VariableReference { id } = inline {
        into.push(id.name.to_string());
    }
}
