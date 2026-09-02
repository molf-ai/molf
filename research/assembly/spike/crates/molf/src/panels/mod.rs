//! The panels of the first version, as the widget library's `Panel`s: a
//! terminal, the projects list, source control. The dock owns where they are;
//! the workspace owns what they show.

pub mod git;
pub mod project_dialogs;
pub mod projects;
pub mod terminal;

use gpui::{Hsla, Rgba};
use molf_session::Rgb;

/// A theme colour as the engine wants it.
pub fn engine_rgb(color: Hsla) -> Rgb {
    let c: Rgba = color.into();
    Rgb { r: (c.r * 255.0).round() as u8, g: (c.g * 255.0).round() as u8, b: (c.b * 255.0).round() as u8 }
}
