//! A choice among a few named things, in the palette's dialog: the computer
//! a new session goes to, a host to add (plan/remote.md). Fuzzy search over
//! the names; with `typed`, what is typed and matches none is offered too —
//! a host `~/.ssh/config` does not list is still a host `ssh` can reach.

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

/// What is typed, worded as the row that offers it; `None` offers nothing.
pub type Typed = Box<dyn Fn(&str) -> Option<String>>;

struct Picker {
    search: Entity<CommandState>,
    choices: Vec<Choice>,
    typed: Option<Typed>,
    placeholder: SharedString,
    empty: SharedString,
    visible: Vec<String>,
    chosen: Chosen,
}

pub fn open(
    choices: Vec<Choice>,
    typed: Option<Typed>,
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
        typed,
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
        // A name typed whole that none of the rows is: a row of its own.
        if let Some(row) = self.typed.as_ref().filter(|_| !query.is_empty()).and_then(|typed| typed(&query))
            && !self.choices.iter().any(|c| c.value == query)
        {
            self.visible.push(query.clone());
            items.push(item(row, None));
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

/// The hosts `~/.ssh/config` names, one by one, wildcards and negations
/// left out: what a person reaches with `ssh NAME`. `Include` is not
/// followed — the common case is one file.
pub fn ssh_hosts(config: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    for line in config.lines() {
        let line = line.trim();
        let Some((keyword, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for host in rest.split_whitespace() {
            if !host.contains(['*', '?', '!']) && !hosts.iter().any(|h| h == host) {
                hosts.push(host.to_string());
            }
        }
    }
    hosts
}

#[cfg(test)]
mod tests {
    use super::ssh_hosts;

    #[test]
    fn the_hosts_of_an_ssh_config_without_patterns() {
        let config = "# mine\nHost devbox gpu-01\n  HostName 10.0.0.2\nHost *.internal !bad\nHost=jump\nhost devbox\nMatch all\n";
        assert_eq!(ssh_hosts(config), ["devbox", "gpu-01", "jump"]);
    }
}
