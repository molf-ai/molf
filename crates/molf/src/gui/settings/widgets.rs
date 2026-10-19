//! The pieces every page of the settings window is made of (C13): a card of
//! rows, a row with its label, description and control, a caption over a
//! card, a note under it, a segmented choice, a select, a stepper.
//!
//! Colours come from the theme on screen, not from the mock-up: the page
//! has to look right in every one of the built-in themes, light ones too.
//! Where the design wants a shade no theme names — the grey of a
//! description — it is mixed from two that every theme has.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    switch::Switch,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Hsla, IntoElement, ParentElement as _, SharedString, Styled as _, Window,
    div, prelude::*,
};

use crate::gui::assets::Glyph;
use crate::gui::scale::{rems_from_px, scaled_px};

/// The shades a page is drawn with, taken from the theme once a frame.
#[derive(Clone, Copy)]
pub struct Colors {
    pub background: Hsla,
    pub card: Hsla,
    pub border: Hsla,
    /// The line between two rows of a card: quieter than the card's edge.
    pub line: Hsla,
    pub text: Hsla,
    pub strong: Hsla,
    /// A row's description: between the text and the faintest grey.
    pub description: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub success: Hsla,
    pub control: Hsla,
    pub selected: Hsla,
    pub input: Hsla,
}

pub fn colors(cx: &App) -> Colors {
    let theme = cx.theme();
    let mix = |a: Hsla, b: Hsla, t: f32| {
        let (a, b) = (gpui_kit::Rgba::from(a), gpui_kit::Rgba::from(b));
        let lerp = |x: f32, y: f32| x + (y - x) * t;
        Hsla::from(gpui_kit::Rgba { r: lerp(a.r, b.r), g: lerp(a.g, b.g), b: lerp(a.b, b.b), a: 1.0 })
    };
    Colors {
        background: theme.background,
        card: theme.sidebar,
        border: theme.border,
        line: theme.secondary,
        text: theme.foreground,
        strong: theme.foreground,
        description: mix(theme.foreground, theme.muted_foreground, 0.45),
        faint: theme.muted_foreground,
        accent: theme.primary,
        danger: theme.danger,
        warning: theme.warning,
        success: theme.success,
        control: theme.secondary,
        selected: theme.accent,
        input: theme.input,
    }
}

/// A card: rows on one surface, a line between each two.
pub fn card(colors: Colors, rows: impl IntoIterator<Item = AnyElement>) -> gpui_kit::Div {
    let mut out = v_flex().border_1().border_color(colors.border).rounded(rems_from_px(8.)).bg(colors.card);
    for (index, row) in rows.into_iter().enumerate() {
        out = out.child(if index == 0 {
            div().child(row)
        } else {
            div().border_t_1().border_color(colors.line).child(row)
        });
    }
    out
}

/// A caption above what follows it.
pub fn section(colors: Colors, caption: impl Into<SharedString>, body: impl IntoElement) -> gpui_kit::Div {
    v_flex().gap_2().child(caption_text(colors, caption)).child(body)
}

pub fn caption_text(colors: Colors, caption: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .px_1()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(colors.description)
        .child(caption.into())
}

/// A line of small print under a card.
pub fn note(colors: Colors, text: impl Into<SharedString>) -> gpui_kit::Div {
    div().px_1().text_xs().line_height(rems_from_px(17.)).text_color(colors.description).child(text.into())
}

/// What a row's text keeps beside its control, in pixels at 100 % (D442):
/// where the control leaves less, it goes under the text. A select of 260
/// stays beside the text down to a page of about 510, a switch always.
const TEXT_BESIDE: f32 = 200.;

/// A setting: what it is called and what it does on the left, how it is
/// changed on the right — or, in a narrow window, under the text, from its
/// left edge (D442). Each row decides by its own control, so a switch stays
/// beside its text where a list already went under; and the control is never
/// wider than the row, so nothing leaves the page.
pub fn row(
    colors: Colors,
    label: impl IntoElement,
    description: Option<SharedString>,
    control: impl IntoElement,
) -> AnyElement {
    let text = label_block(colors, label, description).flex_basis(rems_from_px(TEXT_BESIDE));
    let control = div().flex_none().max_w_full().child(control);
    #[cfg(test)]
    let (text, control) = numbered(text, control);
    h_flex()
        .flex_wrap()
        .min_h(rems_from_px(56.))
        .px_4()
        .py(rems_from_px(10.))
        .gap_x_4()
        .gap_y(rems_from_px(10.))
        .items_center()
        .child(text)
        .child(control)
        .into_any_element()
}

/// A row whose control goes under the text, full width: lists of chips,
/// a text field.
pub fn stacked_row(
    colors: Colors,
    label: impl IntoElement,
    description: Option<SharedString>,
    body: impl IntoElement,
) -> AnyElement {
    let text = label_block(colors, label, description);
    let body = div().max_w_full().child(body);
    #[cfg(test)]
    let (text, body) = numbered(text, body);
    v_flex()
        .min_h(rems_from_px(56.))
        .px_4()
        .py(rems_from_px(10.))
        .gap(rems_from_px(10.))
        .child(text)
        .child(body)
        .into_any_element()
}

#[cfg(test)]
thread_local! {
    /// The rows of the page being built, numbered for the tests (D442):
    /// a selector names one element, and every row has the same parts.
    static ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A new page is being built: its rows count from zero.
#[cfg(test)]
pub fn start_rows() {
    ROWS.with(|rows| rows.set(0));
}

/// How many rows the last page built.
#[cfg(test)]
pub fn rows_built() -> usize {
    ROWS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn numbered(text: gpui_kit::Div, control: gpui_kit::Div) -> (gpui_kit::Div, gpui_kit::Div) {
    let index = ROWS.with(|rows| {
        let index = rows.get();
        rows.set(index + 1);
        index
    });
    (
        text.debug_selector(move || format!("settings-row-{index}-text")),
        control.debug_selector(move || format!("settings-row-{index}-control")),
    )
}

fn label_block(colors: Colors, label: impl IntoElement, description: Option<SharedString>) -> gpui_kit::Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(rems_from_px(2.))
        .child(div().text_sm().text_color(colors.text).child(label))
        .children(
            description
                .map(|text| div().text_xs().line_height(rems_from_px(17.)).text_color(colors.description).child(text)),
        )
}

/// A row that is only text: what cannot be changed here, said.
pub fn text_row(colors: Colors, label: impl IntoElement, description: Option<SharedString>) -> AnyElement {
    div()
        .min_h(rems_from_px(56.))
        .px_4()
        .py(rems_from_px(10.))
        .flex()
        .items_center()
        .child(label_block(colors, label, description))
        .into_any_element()
}

pub type Pick<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// One of a few, all on view: the mode, the cursor, the bell.
pub fn segmented<T: Copy + PartialEq + 'static>(
    colors: Colors,
    id: &'static str,
    options: Vec<(T, SharedString)>,
    current: T,
    pick: impl Fn(T, &mut Window, &mut App) + 'static,
) -> gpui_kit::Div {
    let pick: Pick<T> = Rc::new(pick);
    h_flex()
        .flex_none()
        .p(rems_from_px(2.))
        .gap(rems_from_px(2.))
        .rounded(rems_from_px(6.))
        .bg(colors.control)
        .children(options.into_iter().enumerate().map(|(index, (value, label))| {
            let on = value == current;
            let pick = pick.clone();
            // A radio button to whoever reads the window from outside: its
            // words, and which one is picked (TS7).
            div()
                .id(ElementId::NamedInteger(id.into(), index as u64))
                .role(gpui_kit::Role::RadioButton)
                .aria_label(label.clone())
                .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                .debug_selector(move || format!("{id}-{index}"))
                .h(rems_from_px(26.))
                .px_3()
                .flex()
                .items_center()
                .rounded(rems_from_px(4.))
                .text_size(rems_from_px(13.))
                .whitespace_nowrap()
                .cursor_pointer()
                .when(on, |this| this.bg(colors.background).text_color(colors.strong))
                .when(!on, |this| this.text_color(colors.description).hover(|this| this.text_color(colors.text)))
                .on_click(move |_, window, cx| pick(value, window, cx))
                .child(label)
        }))
}

/// A switch that says what it turns.
pub fn switch(
    id: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div().debug_selector(move || id.into()).child(
        Switch::new(id)
            .checked(on)
            .accessibility_label(label)
            .on_click(move |checked, window, cx| toggle(*checked, window, cx)),
    )
}

/// A choice from a list that does not fit on the row: a button that shows
/// the current one and opens the list.
pub fn select(
    colors: Colors,
    id: impl Into<ElementId>,
    width: f32,
    current: impl IntoElement,
    menu: impl Fn(PopupMenu, &mut Window, &mut gpui_kit::Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    select_tall(colors, id, width, 32., current, menu)
}

/// [`select`] of a given height: two lines of a model and its provider.
pub fn select_tall(
    colors: Colors,
    id: impl Into<ElementId>,
    width: f32,
    height: f32,
    current: impl IntoElement,
    menu: impl Fn(PopupMenu, &mut Window, &mut gpui_kit::Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    select_button(colors, id, width, height, current)
        .dropdown_menu(move |popup, window, cx| menu(popup.max_h(scaled_px(420., window)).scrollable(true), window, cx))
}

/// A [`select`] whose list is a window of its own rather than a menu: the
/// theme picker with its preview (D442).
pub fn opener(
    colors: Colors,
    id: impl Into<ElementId>,
    width: f32,
    current: impl IntoElement,
    open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    select_button(colors, id, width, 32., current).on_click(open)
}

/// The button of a [`select`]: the current choice, cut short when it is too
/// long, and a chevron. As wide as asked where there is room, narrower in a
/// narrow window (D442).
fn select_button(
    colors: Colors,
    id: impl Into<ElementId>,
    width: f32,
    height: f32,
    current: impl IntoElement,
) -> Button {
    let content = h_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .items_center()
        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(current))
        .child(Icon::new(Glyph::ChevronDown).size_3p5().text_color(colors.text));
    Button::new(id).outline().small().w(rems_from_px(width)).max_w_full().h(rems_from_px(height)).child(content)
}

/// A menu entry with a mark when it is the current one.
pub fn choice(
    label: impl Into<SharedString>,
    checked: bool,
    pick: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(label).checked(checked).on_click(move |_, window, cx| pick(window, cx))
}

/// `−`, the value, `+`.
pub fn stepper(
    colors: Colors,
    id: &'static str,
    value: impl Into<SharedString>,
    width: f32,
    minus: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    plus: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    font: SharedString,
) -> impl IntoElement {
    let button = |suffix: &'static str, text: &'static str| {
        div()
            .id(ElementId::Name(format!("{id}-{suffix}").into()))
            .debug_selector(move || format!("{id}-{suffix}"))
            .w(rems_from_px(30.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(colors.text)
            .hover(|this| this.bg(colors.control))
            .child(text)
    };
    h_flex()
        .h(rems_from_px(32.))
        .flex_none()
        .border_1()
        .border_color(colors.input)
        .rounded(rems_from_px(6.))
        .overflow_hidden()
        .child(button("minus", "−").on_click(minus))
        .child(
            div()
                .w(rems_from_px(width))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .border_l_1()
                .border_r_1()
                .border_color(colors.input)
                .font_family(font)
                .text_sm()
                .debug_selector(move || format!("{id}-value"))
                .child(value.into()),
        )
        .child(button("plus", "+").on_click(plus))
}

/// A key cap, as keys are shown in a menu.
pub fn key_cap(colors: Colors, text: impl Into<SharedString>, font: SharedString) -> impl IntoElement {
    div()
        .h(rems_from_px(22.))
        .min_w(rems_from_px(22.))
        .px(rems_from_px(6.))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_b_2()
        .border_color(colors.input)
        .rounded(rems_from_px(4.))
        .bg(colors.control)
        .font_family(font)
        .text_xs()
        .text_color(colors.text)
        .child(text.into())
}

/// A small word in a frame beside a label: "new sessions".
pub fn tag(colors: Colors, text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px(rems_from_px(6.))
        .border_1()
        .border_color(colors.border)
        .rounded(rems_from_px(4.))
        .text_size(rems_from_px(11.))
        .line_height(rems_from_px(16.))
        .text_color(colors.description)
        .child(text.into())
}

/// A removable word: a language, a vocabulary entry.
pub fn chip(
    colors: Colors,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    font: Option<SharedString>,
    remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    remove_label: SharedString,
) -> impl IntoElement {
    h_flex()
        .h(rems_from_px(26.))
        .pl(rems_from_px(10.))
        .pr_1()
        .gap_1()
        .items_center()
        .rounded(rems_from_px(4.))
        .bg(colors.control)
        .text_size(rems_from_px(13.))
        .when_some(font, |this, font| this.font_family(font))
        .child(text.into())
        .child(
            Button::new(id)
                .icon(Icon::new(Glyph::X).size_2p5())
                .ghost()
                .xsmall()
                .tooltip(remove_label.clone())
                .accessibility_label(remove_label)
                .on_click(remove),
        )
}

/// A tile with a letter, standing for an agent or a provider.
pub fn letter(colors: Colors, text: impl Into<SharedString>, side: f32) -> impl IntoElement {
    div()
        .size(rems_from_px(side))
        .flex_none()
        .rounded(rems_from_px(6.))
        .bg(colors.control)
        .flex()
        .items_center()
        .justify_center()
        .text_size(rems_from_px(side * 0.46))
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(colors.strong)
        .child(text.into())
}

/// A button that ends something and asks first: tinted, not filled.
pub fn danger_button(colors: Colors, id: &'static str, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .label(label)
        .small()
        .h(rems_from_px(32.))
        .bg(colors.danger.opacity(0.2))
        .text_color(colors.danger)
        .border_0()
}
