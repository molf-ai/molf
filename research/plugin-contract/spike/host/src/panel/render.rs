//! Snapshot → GPUI elements.
//!
//! This is where that single translation function from the plugin's form into
//! the renderer's style lives ([`Painter::styled`]) — twenty fields, not one
//! mirrored method, not a line of code generation. That is what a narrow
//! layout type of our own was started for, instead of mirroring someone else's
//! style layer.
//!
//! The second thing visible here is the ownership boundary. Everything that
//! gets drawn comes from the snapshot; everything that answers faster than a
//! frame — the hover highlight, the selection, the expansion, a letter in a
//! field — is taken from the host's state and changes without a single trip to
//! the plugin.

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px};

use molf_contract::{
    Align, Border, ButtonRole, Dir, Icon, Justify, Length, Style, TextRole, Tone,
};

use crate::icons::glyph;
use crate::theme::Theme;

/// Everything needed to draw a node, apart from the node itself.
pub struct Painter<'a> {
    pub theme: &'a Theme,
}

impl Painter<'_> {
    /// The translation of the plugin's form into GPUI's style.
    pub fn styled(&self, style: &Style, base: Div) -> Div {
        let t = self.theme;
        let mut d = match style.dir {
            Dir::Row => base.flex().flex_row(),
            Dir::Col => base.flex().flex_col(),
        };

        d = d.gap(t.space(style.gap));

        if style.pad.top != molf_contract::Space::None {
            d = d.pt(t.space(style.pad.top));
        }
        if style.pad.bottom != molf_contract::Space::None {
            d = d.pb(t.space(style.pad.bottom));
        }
        if style.pad.left != molf_contract::Space::None {
            d = d.pl(t.space(style.pad.left));
        }
        if style.pad.right != molf_contract::Space::None {
            d = d.pr(t.space(style.pad.right));
        }

        if style.grow {
            d = d.flex_grow_1();
        }
        if !style.shrink {
            d = d.flex_shrink_0();
        }
        if style.wrap {
            d = d.flex_wrap();
        }

        d = match style.align {
            Align::Start => d.items_start(),
            Align::Center => d.items_center(),
            Align::End => d.items_end(),
            Align::Stretch => d,
            Align::Baseline => d.items_baseline(),
        };
        d = match style.justify {
            Justify::Start => d,
            Justify::Center => d.justify_center(),
            Justify::End => d.justify_end(),
            Justify::Between => d.justify_between(),
        };

        d = match style.width {
            Length::Auto => d,
            Length::Fill => d.w_full(),
            Length::Steps(n) => d.w(t.step * n as f32),
        };
        d = match style.height {
            Length::Auto => d,
            Length::Fill => d.h_full(),
            Length::Steps(n) => d.h(t.step * n as f32),
        };

        if let Some(surface) = style.surface {
            d = d.bg(t.surface_of(surface));
        }
        match style.border {
            Border::None => {}
            Border::All => d = d.border_1().border_color(t.border),
            Border::Top => d = d.border_t_1().border_color(t.border),
            Border::Bottom => d = d.border_b_1().border_color(t.border),
        }
        if style.radius != molf_contract::Radius::None {
            d = d.rounded(t.radius(style.radius));
        }
        // Without this a long file name stretches the row and pushes the
        // actions past the edge of the panel: flex takes its minimum size from
        // the content until told otherwise.
        d.min_w_0()
    }

    /// Text.
    pub fn text(&self, value: &str, role: TextRole, tone: Tone, ellipsis: bool) -> AnyElement {
        let t = self.theme;
        let mut d = div().text_color(t.tone(tone));
        d = match role {
            TextRole::Body => d.text_size(px(13.)),
            TextRole::Heading => d.text_size(px(12.)).font_weight(gpui::FontWeight::BOLD),
            TextRole::Caption => d.text_size(px(11.)),
            TextRole::Mono => d.text_size(px(12.)).font_family(t.mono_font.clone()),
        };
        if ellipsis {
            d = d.text_ellipsis().overflow_hidden().min_w_0();
        }
        d.child(SharedString::from(value.to_string())).into_any_element()
    }

    pub fn icon(&self, icon: Icon, tone: Tone) -> AnyElement {
        div()
            .w(px(14.))
            .flex_shrink_0()
            .text_size(px(12.))
            .text_color(self.theme.tone(tone))
            .child(glyph(icon))
            .into_any_element()
    }

    pub fn divider(&self) -> AnyElement {
        div().h(px(1.)).w_full().bg(self.theme.border).into_any_element()
    }

    /// A button's presentation without its handler: the handler is attached
    /// by the panel, because only the panel knows who to send the event to.
    pub fn button_shell(
        &self,
        role: ButtonRole,
        tone: Tone,
        enabled: bool,
        id: SharedString,
    ) -> gpui::Stateful<Div> {
        let t = self.theme;
        let (bg, fg) = match role {
            ButtonRole::Primary => (Some(t.primary), t.primary_foreground),
            ButtonRole::Normal => (Some(t.surface_raised), t.tone(tone)),
            ButtonRole::Ghost => (None, t.tone(tone)),
        };
        let hover = t.hover;
        let mut d = div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(t.space(molf_contract::Space::Xs))
            .px(t.space(molf_contract::Space::Sm))
            .py(t.space(molf_contract::Space::Xs))
            .rounded(px(4.))
            .text_size(px(12.))
            .text_color(if enabled { fg } else { t.muted });
        if let Some(bg) = bg {
            d = d.bg(if enabled { bg } else { t.surface_raised });
        }
        if enabled {
            // Hover is host state: a round trip to the plugin on every mouse
            // movement would be absurd, and the plugin knows nothing about
            // hover at all.
            d = d.cursor_pointer().hover(move |s| s.bg(hover));
        }
        d
    }

    /// The placeholder line for a list with no rows.
    pub fn empty_note(&self, text: &str) -> AnyElement {
        div()
            .px(self.theme.space(molf_contract::Space::Md))
            .py(self.theme.space(molf_contract::Space::Xs))
            .text_size(px(11.))
            .text_color(self.theme.muted)
            .child(SharedString::from(text.to_string()))
            .into_any_element()
    }
}
