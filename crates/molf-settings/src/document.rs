//! What a settings file has to declare about itself to be loaded, validated,
//! edited and described by a schema: its name, its embedded defaults, its type
//! and the rules the type cannot express.

use jsonc_parser::ParseOptions;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::Platform;

/// A check the type system cannot make: a range, or an invariant across keys.
///
/// `keys` is the unit of rejection (S7): when the check fails, *all* of them
/// fall back together to their last valid values, because a half-applied
/// dependent set is a third state nobody chose. A plain range names one key.
pub struct Rule<T> {
    /// Dotted keys, e.g. `terminal.font_size`.
    pub keys: &'static [&'static str],
    /// `Err` carries an English diagnostic for the problem list (L5).
    pub check: fn(&T) -> Result<(), String>,
}

/// One owner's settings file (S1).
pub trait Document: DeserializeOwned + JsonSchema + Default + Clone + 'static {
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

    fn rules() -> &'static [Rule<Self>] {
        &[]
    }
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
