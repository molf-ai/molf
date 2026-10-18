//! What a settings file has to declare about itself to be loaded, validated,
//! edited and described by a schema: its name, its embedded defaults and its
//! type. Rules a plain type cannot state are stated by the types of its
//! fields (`values`), so the type is the whole of the validation.

use jsonc_parser::ParseOptions;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::Value;

use molf_platform::Platform;

/// One owner's settings file (S1).
pub trait Document: DeserializeOwned + JsonSchema + Clone + 'static {
    /// `settings.json`, `daemon.json` — both the file in the config directory
    /// and the schema in `schemas/` carry this name.
    const FILE_NAME: &'static str;

    /// The embedded JSONC with every default (S2).
    const DEFAULTS: &'static str;

    /// Human title of the schema; shown by editors, never by molf.
    const TITLE: &'static str;

    /// Keys of `DEFAULTS` that do not exist on this platform. They are removed
    /// from the defaults, from the schema and from the effective values, so an
    /// interface built from any of the three shows no dead knob.
    fn absent_on(_platform: Platform) -> &'static [&'static str] {
        &[]
    }

    /// Top-level keys that were renamed, with their new names. Before the
    /// first release nothing is kept for compatibility (D209); an old key
    /// is said, with its new name, instead of being ignored in silence.
    const RENAMED: &'static [(&'static str, &'static str)] = &[];

    /// The person's layer as this build reads it, from a shape an earlier
    /// one wrote: an old key's value moved under the keys that replaced it,
    /// where the file does not set those itself. It runs on every read,
    /// before anything else looks at the layer, and never writes the file:
    /// the old key leaves it when the person — or the settings window,
    /// writing the new keys — takes it out (D381).
    fn migrate(_user: &mut Value) {}
}

/// The defaults of `T` as a value tree, for one platform.
///
/// Panics if the embedded document is not valid JSONC. It is compiled into the
/// binary and parsed by a test for every platform, so the panic is a build
/// error that happens to be reported at run time.
pub fn defaults<T: Document>(platform: Platform) -> Value {
    let mut tree = all_defaults::<T>();
    for key in T::absent_on(platform) {
        crate::tree::remove(&mut tree, key);
    }
    tree
}

/// The defaults with every platform's keys in them: the list of keys that are
/// *known*, which is wider than the list that applies here.
pub(crate) fn all_defaults<T: Document>() -> Value {
    jsonc_parser::parse_to_serde_value::<Option<Value>>(T::DEFAULTS, &ParseOptions::default())
        .ok()
        .flatten()
        .filter(Value::is_object)
        .unwrap_or_else(|| panic!("the embedded defaults of {} are an object", T::FILE_NAME))
}
