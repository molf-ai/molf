//! Theme tokens: the only place colours exist.

use gpui::{Hsla, SharedString, WindowAppearance, rgb};
use molf_session::Rgb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dark,
    Light,
}

impl Kind {
    pub fn of(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Kind::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Kind::Dark,
        }
    }
}

pub struct Theme {
    pub kind: Kind,
    /// What a program gets when it sets no colours of its own.
    pub terminal_fg: Rgb,
    pub terminal_bg: Rgb,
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
    pub fn for_kind(kind: Kind) -> Self {
        match kind {
            Kind::Dark => Self::dark(),
            Kind::Light => Self::light(),
        }
    }

    pub fn light() -> Self {
        Self {
            kind: Kind::Light,
            terminal_fg: Rgb { r: 0x1c, g: 0x1c, b: 0x21 },
            terminal_bg: Rgb { r: 0xfb, g: 0xfb, b: 0xfc },
            background: rgb(0xf4f4f6).into(),
            surface: rgb(0xebebee).into(),
            surface_raised: rgb(0xffffff).into(),
            surface_sunken: rgb(0xe3e3e8).into(),
            hover: rgb(0xdfdfe5).into(),
            border: rgb(0xd3d3da).into(),
            foreground: rgb(0x1c1c21).into(),
            muted: rgb(0x6b6b74).into(),
            accent: rgb(0x1f8f86).into(),
            success: rgb(0x2f8f52).into(),
            warning: rgb(0xa37b12).into(),
            danger: rgb(0xb8484d).into(),
            projects: [
                rgb(0x1f8f86).into(),
                rgb(0xa37b12).into(),
                rgb(0x7a55b8).into(),
                rgb(0x3a6fb0).into(),
                rgb(0x2f8f52).into(),
                rgb(0xb8642f).into(),
                rgb(0xb0498a).into(),
                rgb(0x6f8a2e).into(),
            ],
            ui_font: SharedString::from(crate::fonts::UI_FAMILY),
            mono_font: SharedString::from(crate::fonts::MONO_FAMILY),
        }
    }

    pub fn dark() -> Self {
        Self {
            kind: Kind::Dark,
            terminal_fg: Rgb { r: 0xe6, g: 0xe6, b: 0xe8 },
            terminal_bg: Rgb { r: 0x0a, g: 0x0a, b: 0x0b },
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
