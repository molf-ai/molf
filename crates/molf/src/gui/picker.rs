//! A choice among a few named things, in the palette's dialog: the computer
//! a new session goes to, the one to disconnect (spec/remote.md RM12). Fuzzy
//! search over the names.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    command::{Command, CommandItem, CommandState},
    v_flex,
};
use gpui_kit::{App, AppContext as _, Context, Entity, Focusable as _, SharedString, Window, div, prelude::*};

use super::palette::{Needle, fuzzy_score, haystack};
use crate::gui::scale::{rems_from_px, scaled_px};

/// One thing to choose: what it is called, what is said under it, and the
/// value the choice hands back.
pub struct Choice {
    pub label: String,
    pub detail: Option<String>,
    pub value: String,
}

/// What happens to the value chosen.
type Chosen = Rc<dyn Fn(String, &mut App)>;

struct Picker {
    search: Entity<CommandState>,
    choices: Vec<Choice>,
    placeholder: SharedString,
    empty: SharedString,
    visible: Vec<String>,
    chosen: Chosen,
}

pub fn open(
    choices: Vec<Choice>,
    placeholder: String,
    empty: String,
    chosen: impl Fn(String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let search = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|_| Picker {
        search: search.clone(),
        choices,
        placeholder: placeholder.into(),
        empty: empty.into(),
        visible: Vec::new(),
        chosen: Rc::new(chosen),
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .w(scaled_px(520., window))
            .p_0()
            .close_button(false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| {
        let handle = search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
}

impl Picker {
    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(value) = self.visible.get(index).cloned() else { return };
        window.close_dialog(cx);
        let chosen = self.chosen.clone();
        cx.defer(move |cx| chosen(value, cx));
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).query(cx).trim().to_string();
        let needle = Needle::new(&query);
        self.visible.clear();
        let mut items = Vec::new();
        for choice in &self.choices {
            let text = format!("{} {}", choice.label, choice.detail.as_deref().unwrap_or_default());
            if fuzzy_score(&needle, &haystack(&text)).is_none() {
                continue;
            }
            self.visible.push(choice.value.clone());
            items.push(item(choice.label.clone(), choice.detail.clone()));
        }
        let owner = cx.weak_entity();
        let empty = self.empty.clone();
        div().child(
            Command::new(&self.search)
                .bordered(false)
                .filterable(false)
                .placeholder(self.placeholder.clone())
                .max_h(rems_from_px(360.))
                .items(items)
                .empty(move |_, _, _| div().p_4().child(empty.clone()))
                .on_query(|_, window, _| window.refresh())
                .on_confirm(move |index, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.confirm(index.row, window, cx));
                }),
        )
    }
}

fn item(label: String, detail: Option<String>) -> CommandItem {
    let label = SharedString::from(label);
    let detail = detail.map(SharedString::from);
    CommandItem::new().label(label.clone()).child(move |_, cx| {
        v_flex()
            .w_full()
            .gap(rems_from_px(3.))
            .child(div().child(label.clone()))
            .children(detail.clone().map(|d| div().text_xs().text_color(cx.theme().muted_foreground).child(d)))
    })
}
