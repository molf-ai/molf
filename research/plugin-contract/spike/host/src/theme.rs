//! Theme tokens — the only place in the application where colours exist.
//!
//! The plugin does not see them and should not: it sends a role (`Danger`,
//! `Heading`, `Raised`), and the role is turned into a colour here. Changing
//! the theme is therefore an edit to a single struct rather than a walk over
//! the installed plugins, and a plugin's panel cannot look alien inside the
//! application.
//!
//! The set of roles was not pulled out of thin air:
//! `background`/`foreground`, `surface`, `primary`, `muted`, `destructive`,
//! `border` is the same backbone that `gpui-component` and our earlier spike
//! independently arrived at. The coincidence means the roles really are few
//! and they are stable.

use gpui::{Hsla, Pixels, SharedString, px, rgb};

use molf_contract::{Radius, Space, Surface, Tone};

pub struct Theme {
    pub background: Hsla,
    pub surface: Hsla,
    pub surface_raised: Hsla,
    pub surface_sunken: Hsla,
    pub surface_selected: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub foreground: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub primary: Hsla,
    pub primary_foreground: Hsla,
    /// The base grid step. All gaps and padding are computed from it: the
    /// plugin sends steps rather than pixels, and scale remains our
    /// business.
    pub step: Pixels,
    /// Font families — the ones that actually exist on this machine.
    ///
    /// A font name must never be written at random. GPUI looks a family up by
    /// its exact name and knows nothing of the generic CSS names: to it,
    /// "sans-serif" and "monospace" are simply missing fonts, and a missing
    /// family is expensive — every text measurement rebuilds an error and
    /// captures a backtrace, which once turned an 8 ms frame into a 745 ms one.
    ///
    /// These two names are safe because the families are shipped inside the
    /// binary (see `fonts.rs`). A user may override them with anything; if the
    /// override does not resolve, the renderer lands on ours.
    pub ui_font: SharedString,
    pub mono_font: SharedString,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            background: rgb(0x14141c).into(),
            surface: rgb(0x1a1a24).into(),
            surface_raised: rgb(0x22222f).into(),
            surface_sunken: rgb(0x101017).into(),
            surface_selected: rgb(0x2c3350).into(),
            hover: rgb(0x262633).into(),
            border: rgb(0x2e2e3d).into(),
            foreground: rgb(0xd6dbe8).into(),
            muted: rgb(0x7d8296).into(),
            accent: rgb(0x86a9ef).into(),
            success: rgb(0x9bd88f).into(),
            warning: rgb(0xe8cd7a).into(),
            danger: rgb(0xef8fa3).into(),
            primary: rgb(0x3d5fbe).into(),
            primary_foreground: rgb(0xeef2ff).into(),
            step: px(4.),
            ui_font: SharedString::from(crate::fonts::UI_FAMILY),
            mono_font: SharedString::from(crate::fonts::MONO_FAMILY),
        }
    }

    /// Tone → colour. Everything a plugin can say about colour passes
    /// through here.
    pub fn tone(&self, tone: Tone) -> Hsla {
        match tone {
            Tone::Normal => self.foreground,
            Tone::Dim => self.muted,
            Tone::Accent => self.accent,
            Tone::Success => self.success,
            Tone::Warning => self.warning,
            Tone::Danger => self.danger,
        }
    }

    pub fn surface_of(&self, surface: Surface) -> Hsla {
        match surface {
            Surface::Base => self.surface,
            Surface::Raised => self.surface_raised,
            Surface::Sunken => self.surface_sunken,
            Surface::Selected => self.surface_selected,
        }
    }

    /// Step → pixels. The half-step exists for the sake of dense lists:
    /// without it, file rows either stick together or drift apart.
    pub fn space(&self, space: Space) -> Pixels {
        match space {
            Space::None => px(0.),
            Space::Hair => self.step * 0.5,
            Space::Xs => self.step,
            Space::Sm => self.step * 2.,
            Space::Md => self.step * 3.,
            Space::Lg => self.step * 5.,
        }
    }

    pub fn radius(&self, radius: Radius) -> Pixels {
        match radius {
            Radius::None => px(0.),
            Radius::Sm => px(3.),
            Radius::Md => px(6.),
            Radius::Full => px(999.),
        }
    }
}
