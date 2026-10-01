//! Values with a rule the plain types cannot state, stated as types.
//!
//! A value that breaks the rule fails to deserialize, so it is rejected by the
//! same repair loop as a value of the wrong type — its key keeps its last
//! valid value (S7) — and the schema says the same rule to the person's
//! editor. There is no second place where the rule is checked.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;

/// `#rrggbb`, kept as `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct HexColor(u32);

impl HexColor {
    pub fn rgb(self) -> u32 {
        self.0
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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct GhosttyTheme {
    pub background: u32,
    pub foreground: u32,
    pub cursor: Option<u32>,
    pub cursor_text: Option<u32>,
    pub selection_background: Option<u32>,
    pub selection_foreground: Option<u32>,
    pub palette: [Option<u32>; 16],
}

impl TryFrom<String> for GhosttyTheme {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        GhosttyTheme::parse(&text)
    }
}

impl GhosttyTheme {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (mut background, mut foreground) = (None, None);
        let mut theme = GhosttyTheme {
            background: 0,
            foreground: 0,
            cursor: None,
            cursor_text: None,
            selection_background: None,
            selection_foreground: None,
            palette: [None; 16],
        };
        for (number, line) in text.lines().enumerate().map(|(index, line)| (index + 1, line.trim())) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("line {number}: `{line}` is not `key = value`"));
            };
            let value = value.trim();
            let color = || ghostty_color(value).ok_or_else(|| format!("line {number}: `{value}` is not a colour"));
            match key.trim() {
                "background" => background = Some(color()?),
                "foreground" => foreground = Some(color()?),
                "cursor-color" => theme.cursor = Some(color()?),
                "cursor-text" => theme.cursor_text = Some(color()?),
                "selection-background" => theme.selection_background = Some(color()?),
                "selection-foreground" => theme.selection_foreground = Some(color()?),
                "palette" => {
                    let entry = value.split_once('=').and_then(|(index, hex)| Some((index.trim().parse::<usize>().ok()?, ghostty_color(hex.trim())?)));
                    let Some((index, rgb)) = entry else {
                        return Err(format!("line {number}: `{value}` is not `N=#rrggbb`"));
                    };
                    if let Some(slot) = theme.palette.get_mut(index) {
                        *slot = Some(rgb);
                    }
                }
                _ => {}
            }
        }
        theme.background = background.ok_or("a theme needs `background`")?;
        theme.foreground = foreground.ok_or("a theme needs `foreground`")?;
        Ok(theme)
    }
}

fn ghostty_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

impl JsonSchema for GhosttyTheme {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "GhosttyTheme".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string" })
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
    fn a_program_has_a_name() {
        assert!(Program::deserialize(json!("")).is_err());
        assert_eq!(Program::deserialize(json!("/bin/zsh")).unwrap().as_str(), "/bin/zsh");
    }
}
