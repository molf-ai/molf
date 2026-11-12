//! The one row an entry is drawn as, in three sizes: `Compact` in the list
//! (and as `Toast`, the same less its cross), `Inline` beside a setting, on
//! a host's page, in a dialog, `Large` in the window's empty area. Its kind decides its colour
//! and its mark, in one function for the whole window ([`look`]).

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    progress::ProgressCircle,
    v_flex,
};
use gpui_kit::{AnyElement, App, Hsla, SharedString, Window, div, prelude::*, px, relative};
use molf_core::activity::Kind;

use super::{Entry, closable, words::Words};
use crate::gui::{assets::Glyph, scale::rems_from_px};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Compact,
    /// `Compact` in a toast: no cross of its own. The toast's cross hides
    /// the toast; the entry it says stays in the list until its own.
    Toast,
    Inline,
    Large,
}

/// One colour for one meaning, everywhere (D342): grey a fact, the accent
/// work under way, the warning colour what only the person can settle,
/// danger a try that did not work.
pub fn color(kind: Kind, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        Kind::Note => theme.muted_foreground,
        Kind::Progress => theme.primary,
        Kind::Action => theme.warning,
        Kind::Failure => theme.danger,
    }
}

/// The kind's sign: never the colour alone.
pub fn glyph(kind: Kind) -> Glyph {
    match kind {
        Kind::Note => Glyph::Info,
        Kind::Progress => Glyph::ArrowUp,
        Kind::Action => Glyph::Alert,
        Kind::Failure => Glyph::CircleX,
    }
}

/// The mark of a kind: its sign, or for a task a ring that fills.
pub fn mark(id: impl Into<SharedString>, kind: Kind, share: Option<f32>, cx: &App) -> AnyElement {
    let color = color(kind, cx);
    if kind == Kind::Progress {
        return ProgressCircle::new(gpui_kit::ElementId::Name(id.into()))
            .color(color)
            .value(share.unwrap_or(0.) * 100.)
            .loading(share.is_none())
            .xsmall()
            .into_any_element();
    }
    Icon::new(glyph(kind)).size_4().text_color(color).into_any_element()
}

/// A thin bar of how far.
pub fn bar(share: f32, cx: &App) -> gpui_kit::Div {
    let theme = cx.theme();
    div()
        .w_full()
        .h(px(3.))
        .rounded_full()
        .bg(theme.border)
        .child(div().h_full().rounded_full().bg(theme.primary).w(relative(share.clamp(0., 1.))))
}

/// What runs after a button of the row did its work: the list closes, the
/// toast goes.
pub type After = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn row(entry: &Entry, words: &Words, size: Size, id: &str, after: Option<After>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let mono = theme.mono_font_family.clone();
    let share = entry.progress.and_then(|progress| progress.fraction());
    let buttons: Vec<AnyElement> = entry
        .acts
        .iter()
        .enumerate()
        .map(|(index, act)| {
            let selector = format!("{id}-act-{index}");
            let (entry, act, after) = (entry.clone(), act.clone(), after.clone());
            let button = Button::new(SharedString::from(selector.clone()))
                .label(SharedString::from(super::words::label(&act)))
                .small()
                .when(index > 0 || matches!(size, Size::Compact | Size::Toast), |button| button.ghost())
                .on_click(move |_, window, cx| {
                    super::carry_out(&entry, act.clone(), cx);
                    if let Some(after) = &after {
                        after(window, cx);
                    }
                });
            div().flex_none().debug_selector(move || selector.clone()).child(button).into_any_element()
        })
        .collect();
    let close = (size == Size::Compact && closable(entry)).then(|| {
        let selector = format!("{id}-close");
        let (entry, after) = (entry.clone(), after.clone());
        let button = Button::new(SharedString::from(selector.clone()))
            .icon(gpui_kit::component::IconName::Close)
            .ghost()
            .xsmall()
            .accessibility_label(crate::t!("remedy-dismiss"))
            .on_click(move |_, window, cx| {
                super::carry_out(&entry, molf_core::activity::Act::Dismiss, cx);
                if let Some(after) = &after {
                    after(window, cx);
                }
            });
        div().flex_none().debug_selector(move || selector.clone()).child(button)
    });
    let title = div()
        .when(size == Size::Large, |this| this.text_base().font_weight(gpui_kit::FontWeight::MEDIUM))
        .when(size != Size::Large, |this| this.text_sm())
        .child(SharedString::from(words.title.clone()));
    let text = v_flex()
        .flex_1()
        .min_w_0()
        .gap(rems_from_px(3.))
        .children(
            words.place.clone().map(|place| {
                div().font_family(mono.clone()).text_xs().text_color(muted).child(SharedString::from(place))
            }),
        )
        .child(title)
        .children(
            words.detail.clone().map(|detail| div().text_xs().text_color(muted).child(SharedString::from(detail))),
        )
        .children(words.said.clone().map(|said| {
            div()
                .debug_selector(|| "activity-said".into())
                .font_family(mono.clone())
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(said))
        }))
        .children(share.map(|share| bar(share, cx)))
        .children(
            words.progress.clone().map(|amount| div().text_xs().text_color(muted).child(SharedString::from(amount))),
        );
    let selector = id.to_string();
    let body = h_flex()
        .debug_selector(move || selector.clone())
        .w_full()
        .gap_2()
        .items_start()
        .child(div().flex_none().pt(rems_from_px(2.)).child(mark(format!("{id}-mark"), entry.kind, share, cx)))
        .child(text);
    match size {
        // Large: the buttons under the words, as a page says it.
        Size::Large => v_flex()
            .w(rems_from_px(380.))
            .gap_3()
            .child(body)
            .when(!buttons.is_empty(), |this| this.child(h_flex().gap_2().pl(rems_from_px(24.)).children(buttons)))
            .into_any_element(),
        // Beside a setting the line is as wide as the page.
        Size::Inline => body.children(buttons).into_any_element(),
        // A narrow list or toast: buttons beside the words would squeeze the
        // sentence into a column one word wide. The left inset is the mark's
        // less a small button's own padding, so the labels line up with the
        // words.
        Size::Compact | Size::Toast => v_flex()
            .w_full()
            .gap_1()
            .child(body.children(close))
            .when(!buttons.is_empty(), |this| {
                this.child(h_flex().flex_wrap().gap_1().pl(rems_from_px(16.)).children(buttons))
            })
            .into_any_element(),
    }
}
