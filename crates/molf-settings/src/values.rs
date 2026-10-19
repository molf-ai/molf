//! Values with a rule the plain types cannot state, stated as types.
//!
//! A value that breaks the rule fails to deserialize, so it is rejected by the
//! same repair loop as a value of the wrong type — its key keeps its last
//! valid value (S7) — and the schema says the same rule to the person's
//! editor. There is no second place where the rule is checked.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "f32")]
pub struct Percent(f32);

impl Percent {
    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f32> for Percent {
    type Error = String;
    fn try_from(value: f32) -> Result<Self, Self::Error> {
        if value.is_finite() && (0.0..=100.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(format!("{value} is not a percent between 0 and 100"))
        }
    }
}

impl JsonSchema for Percent {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "Percent".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "number", "minimum": 0, "maximum": 100 })
    }
}

/// `#rrggbb`, kept as `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct HexColor(u32);

impl HexColor {
    pub fn rgb(self) -> u32 {
        self.0
    }
}

/// Written the way it is read, `#rrggbb`: a project's colour goes back into
/// the file (D290).
impl Serialize for HexColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("#{:06x}", self.0))
    }
}

impl TryFrom<String> for HexColor {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        // Checked digit by digit: `from_str_radix` alone takes a sign, and
        // `#+abcde` is not a colour.
        text.strip_prefix('#')
            .filter(|hex| hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map(HexColor)
            .ok_or_else(|| format!("`{text}` is not #rrggbb"))
    }
}

impl JsonSchema for HexColor {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "HexColor".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string", "pattern": "^#[0-9a-fA-F]{6}$" })
    }
}

/// A finite number above zero: a font size.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "f32")]
pub struct PositiveF32(f32);

impl PositiveF32 {
    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f32> for PositiveF32 {
    type Error = String;

    fn try_from(value: f32) -> Result<Self, String> {
        if value.is_finite() && value > 0.0 {
            Ok(PositiveF32(value))
        } else {
            Err(format!("{value} is not above zero"))
        }
    }
}

impl JsonSchema for PositiveF32 {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "PositiveNumber".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "number", "exclusiveMinimum": 0 })
    }
}

/// How opaque the window is, from half to whole: below a half the text of a
/// terminal stands on whatever is behind the window more than on its own
/// background.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "f32")]
pub struct Opacity(f32);

impl Opacity {
    pub const MIN: f32 = 0.5;

    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f32> for Opacity {
    type Error = String;

    fn try_from(value: f32) -> Result<Self, String> {
        if (Self::MIN..=1.0).contains(&value) {
            Ok(Opacity(value))
        } else {
            Err(format!("{value} is not between {} and 1", Self::MIN))
        }
    }
}

impl JsonSchema for Opacity {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Opacity".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "number", "minimum": Self::MIN, "maximum": 1 })
    }
}

/// How loud flof plays its own sounds (`agent.volume`, D380): 0 is
/// silent, 1 the system's output as it is set.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "f32")]
pub struct Volume(f32);

impl Volume {
    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f32> for Volume {
    type Error = String;

    fn try_from(value: f32) -> Result<Self, String> {
        if (0.0..=1.0).contains(&value) { Ok(Volume(value)) } else { Err(format!("{value} is not between 0 and 1")) }
    }
}

impl JsonSchema for Volume {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Volume".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "number", "minimum": 0, "maximum": 1 })
    }
}

/// A program to run: a name or a path, never empty. An empty string would
/// otherwise be a third way of saying "the login shell" next to `null`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Program(String);

impl Program {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Program {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, &'static str> {
        if text.is_empty() { Err("an empty program; null is the login shell") } else { Ok(Program(text)) }
    }
}

impl JsonSchema for Program {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Program".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string", "minLength": 1 })
    }
}

/// A program and its arguments: `"python3"`, or `["uv", "run", "python"]`
/// when one word is not enough. Never empty, and the program never blank: an
/// empty one would be a second way of saying `null`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "CommandLineForm")]
pub struct CommandLine(Vec<String>);

/// The two ways of writing one: a string is the program alone.
#[derive(Deserialize)]
#[serde(untagged)]
enum CommandLineForm {
    Program(String),
    Words(Vec<String>),
}

impl CommandLine {
    /// The program first, then its arguments.
    pub fn words(&self) -> &[String] {
        &self.0
    }
}

impl TryFrom<CommandLineForm> for CommandLine {
    type Error = &'static str;

    fn try_from(form: CommandLineForm) -> Result<Self, &'static str> {
        let words = match form {
            CommandLineForm::Program(program) => vec![program],
            CommandLineForm::Words(words) => words,
        };
        match words.first() {
            Some(program) if !program.trim().is_empty() => Ok(CommandLine(words)),
            _ => Err("an empty command; null is the default"),
        }
    }
}

impl JsonSchema for CommandLine {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "CommandLine".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "oneOf": [
                { "type": "string", "minLength": 1 },
                { "type": "array", "items": { "type": "string" }, "minItems": 1 }
            ]
        })
    }
}

#[allow(
    clippy::float_cmp,
    reason = "each value compared is exact by construction (a table, a file, a literal, an exact division): equality is the claim"
)]
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_colour_is_six_hex_digits_and_nothing_else() {
        let color = |value: serde_json::Value| HexColor::deserialize(value).map(HexColor::rgb);
        assert_eq!(color(json!("#00ff7F")).unwrap(), 0x00ff7f);
        for bad in ["#+abcde", "#-12345", "00ff7f", "#00ff7", "#00ff7ff", "red", "#00ff7g"] {
            assert!(color(json!(bad)).is_err(), "{bad}");
        }
        let written = serde_json::to_value(HexColor::deserialize(json!("#EC4899")).unwrap()).unwrap();
        assert_eq!(written, json!("#ec4899"), "written back the way it is read");
    }

    #[test]
    fn a_size_is_above_zero() {
        let size = |value: serde_json::Value| PositiveF32::deserialize(value).map(PositiveF32::get);
        assert_eq!(size(json!(13)).unwrap(), 13.0);
        assert_eq!(size(json!(12.5)).unwrap(), 12.5);
        assert!(size(json!(0)).is_err());
        assert!(size(json!(-1)).is_err());
    }

    #[test]
    fn an_opacity_is_between_a_half_and_one() {
        let opacity = |value: serde_json::Value| Opacity::deserialize(value).map(Opacity::get);
        assert_eq!(opacity(json!(0.82)).unwrap(), 0.82);
        assert_eq!(opacity(json!(1)).unwrap(), 1.0);
        assert_eq!(opacity(json!(0.5)).unwrap(), 0.5);
        for bad in [json!(0.49), json!(1.01), json!(0), json!(-1)] {
            assert!(opacity(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_volume_is_between_silence_and_full() {
        let volume = |value: serde_json::Value| Volume::deserialize(value).map(Volume::get);
        assert_eq!(volume(json!(0.6)).unwrap(), 0.6);
        assert_eq!(volume(json!(0)).unwrap(), 0.0);
        assert_eq!(volume(json!(1)).unwrap(), 1.0);
        for bad in [json!(-0.1), json!(1.01), json!("loud")] {
            assert!(volume(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_program_has_a_name() {
        assert!(Program::deserialize(json!("")).is_err());
        assert_eq!(Program::deserialize(json!("/bin/zsh")).unwrap().as_str(), "/bin/zsh");
    }

    #[test]
    fn a_command_line_is_a_program_or_a_list_that_starts_with_one() {
        let words = |value: serde_json::Value| CommandLine::deserialize(value).map(|c| c.words().to_vec());
        assert_eq!(words(json!("~/venv/bin/python")).unwrap(), ["~/venv/bin/python"]);
        assert_eq!(words(json!(["uv", "run", "python"])).unwrap(), ["uv", "run", "python"]);
        for bad in [json!(""), json!([]), json!([" "]), json!(["", "x"]), json!(7), json!([1])] {
            assert!(words(bad.clone()).is_err(), "{bad}");
        }
    }
}
