//! Theme tokens: the only place colours exist.

use gpui::{Hsla, SharedString, rgb};

pub struct Theme {
    pub background: Hsla,
    pub surface: Hsla,
    pub surface_raised: Hsla,
    pub surface_sunken: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub foreground: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    /// One per project, assigned in order of appearance. Eight is plenty for
    /// a sidebar; a ninth project wraps around.
    pub projects: [Hsla; 8],
    pub ui_font: SharedString,
    pub mono_font: SharedString,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            background: rgb(0x111113).into(),
            surface: rgb(0x131316).into(),
            surface_raised: rgb(0x1b1b20).into(),
            surface_sunken: rgb(0x0e0e10).into(),
            hover: rgb(0x232329).into(),
            border: rgb(0x232329).into(),
            foreground: rgb(0xe6e6e8).into(),
            muted: rgb(0x8a8a93).into(),
            accent: rgb(0x7fd6cf).into(),
            success: rgb(0x8fc9a0).into(),
            warning: rgb(0xd8b25e).into(),
            danger: rgb(0xd78d8d).into(),
            projects: [
                rgb(0x7fd6cf).into(),
                rgb(0xd8b25e).into(),
                rgb(0xb79ae0).into(),
                rgb(0x7fa8d7).into(),
                rgb(0x8fc9a0).into(),
                rgb(0xe0a17f).into(),
                rgb(0xd78dbf).into(),
                rgb(0xa8c47f).into(),
            ],
            ui_font: SharedString::from(crate::fonts::UI_FAMILY),
            mono_font: SharedString::from(crate::fonts::MONO_FAMILY),
        }
    }

    pub fn project(&self, color: u8) -> Hsla {
        self.projects[color as usize % self.projects.len()]
    }
}
