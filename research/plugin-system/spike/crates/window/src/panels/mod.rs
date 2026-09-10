//! The panels of the first version, as the widget library's `Panel`s: a
//! terminal, the projects list, source control. The dock owns where they are;
//! the workspace owns what they show.

pub mod git;
pub mod project_dialogs;
pub mod projects;
pub mod terminal;

use gpui::{Hsla, Rgba};

/// A theme colour as the protocol carries it: `0xRRGGBB`. The engine is on
/// the other side of a socket now, so its own colour type does not belong
/// here.
pub fn engine_rgb(color: Hsla) -> u32 {
    let c: Rgba = color.into();
    let (r, g, b) = (
        (c.r * 255.0).round() as u32,
        (c.g * 255.0).round() as u32,
        (c.b * 255.0).round() as u32,
    );
    (r << 16) | (g << 8) | b
}

pub mod plugin;
