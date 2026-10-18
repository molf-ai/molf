//! The command palette (C11): every command the registry offers, by its name
//! and its key, with fuzzy search over the name and the identifier. A command
//! that cannot run here is shown dimmed, with why. A choice dispatches the
//! same action a key would, into the focus the palette was opened from.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    command::{Command, CommandItem, CommandState},
    h_flex, v_flex,
};
use gpui_kit::{
    Action, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Global, SharedString, Window, div,
    prelude::*,
};
use molf_keymap::{COMMANDS, Need};
use serde_json::Value;

use super::shell::{self, Shell};
use super::themes;
use crate::gui::scale::{rems_from_px, scaled_px};
use crate::{i18n, t};

/// A command with an argument, as the palette offers it and remembers it.
type Invocation = (&'static str, Option<Value>);

/// One row, with everything that does not change while the palette is open
/// worked out when it opens: the action, its key, the text searched.
struct Row {
    invocation: Invocation,
    label: SharedString,
    requires: &'static [Need],
    /// Built from the registry's id; a command GPUI does not know is shown
    /// but cannot run.
    action: Option<Box<dyn Action>>,
    /// Whether the focus it runs in has a handler for it.
    available: bool,
    shortcut: SharedString,
    haystack: Vec<char>,
}

/// Commands by when they were last run from here, newest first.
#[derive(Default)]
struct RecentCommands(Vec<Invocation>);

impl Global for RecentCommands {}

/// A query taken apart once per keystroke, not once per row.
pub(super) struct Needle(Vec<Vec<char>>);

impl Needle {
    pub fn new(query: &str) -> Self {
        Needle(query.to_lowercase().split_whitespace().map(|word| word.chars().collect()).collect())
    }
}

/// What a needle is looked for in: case folded on a copy, the labels shown
/// are never changed.
pub(super) fn haystack(text: &str) -> Vec<char> {
    text.to_lowercase().chars().collect()
}

/// A subsequence matcher, shared with the session switcher. Space-separated
/// words may match different parts of the text in any order.
pub(super) fn fuzzy_score(needle: &Needle, hay: &[char]) -> Option<usize> {
    let mut total = 0;
    for word in &needle.0 {
        let mut offset = 0;
        let mut last = None;
        for needle in word {
            let at = offset + hay[offset..].iter().position(|c| c == needle)?;
            total += match last {
                Some(previous) => at - previous - 1,
                None => at,
            };
            last = Some(at);
            offset = at + 1;
        }
    }
    Some(total)
}

struct Palette {
    window: molf_layout::WindowId,
    /// Where the keyboard was when the palette opened: commands run there.
    origin: FocusHandle,
    search: Entity<CommandState>,
    rows: Vec<Row>,
    visible: Vec<usize>,
}

pub fn open(window_id: molf_layout::WindowId, fallback: FocusHandle, window: &mut Window, cx: &mut App) {
    let origin = window.focused(cx).unwrap_or(fallback);
    let search = cx.new(|cx| CommandState::new(window, cx));
    let mut offered: Vec<(Invocation, SharedString)> = COMMANDS
        .iter()
        .filter(|spec| spec.palette)
        .flat_map(|spec| {
            spec.invocations()
                .into_iter()
                .map(|invocation| ((spec.id, invocation.args), i18n::label(invocation.label).into()))
        })
        .collect();
    // Commands whose argument only the moment knows: the themes there are,
    // the other windows there are (W11, C12).
    for (name, _) in themes::available(cx) {
        let label = t!("cmd-appearance-select-theme", name = name.as_ref()).into();
        offered.push((("appearance::SelectTheme", Some(serde_json::json!({ "name": name.as_ref() }))), label));
    }
    let others: Vec<u32> =
        shell::shell(cx).read(cx).model().windows().iter().filter(|w| w.id != window_id).map(|w| w.number).collect();
    for number in others {
        let label = t!("cmd-workspace-move-tab-to-window", window = number).into();
        offered.push((("workspace::MoveTabToWindow", Some(serde_json::json!({ "window": number }))), label));
    }
    let mut rows: Vec<Row> = offered
        .into_iter()
        .map(|(invocation, label)| {
            let (id, args) = &invocation;
            let action = cx.build_action(id, args.clone()).ok();
            let available =
                action.as_ref().is_some_and(|action| window.is_action_available_in(action.as_ref(), &origin));
            let shortcut = action
                .as_ref()
                .and_then(|action| window.highest_precedence_binding_for_action_in(action.as_ref(), &origin))
                .map(|binding| binding.keystrokes().iter().map(ToString::to_string).collect::<Vec<_>>().join(" "))
                .unwrap_or_default()
                .into();
            // What the command needs comes from where it is declared.
            let requires = molf_keymap::command(id).map_or(&[][..], |spec| spec.requires);
            let haystack = haystack(&format!("{label} {id}"));
            Row { invocation, label, requires, action, available, shortcut, haystack }
        })
        .collect();
    let recent = &cx.default_global::<RecentCommands>().0;
    rows.sort_by_cached_key(|row| {
        (recent.iter().position(|r| *r == row.invocation).unwrap_or(usize::MAX), row.label.clone())
    });
    let view = cx.new(|cx| {
        cx.observe(&shell::shell(cx), |_, _, cx| cx.notify()).detach();
        Palette { window: window_id, origin, search: search.clone(), rows, visible: Vec::new() }
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .w(scaled_px(660., window))
            .p_0()
            .close_button(false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| {
        let handle = search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
}

/// A command of an integration the host has not connected: not offered at
/// all (D405), where a missing terminal only dims its commands.
fn hidden(row: &Row, paste: bool) -> bool {
    row.requires.contains(&Need::Paste) && !paste
}

impl Palette {
    /// Why a command cannot run from here, or `None` when it can. What it
    /// needs may come and go while the palette is open — the daemon, the
    /// last tab — so that part is asked every time.
    fn reason(&self, row: &Row, shell: &Shell) -> Option<String> {
        let has_tab = shell.model().window(self.window).is_some_and(|w| !w.is_empty());
        for need in row.requires {
            match need {
                Need::Terminal if !has_tab => return Some(t!("palette-no-terminal")),
                Need::Tab if !has_tab => return Some(t!("palette-no-tab")),
                // The host a new terminal of this window would go to.
                Need::Daemon if !shell.connected_to(shell.host_for(self.window)) => {
                    return Some(shell.disconnected(shell.host_for(self.window)));
                }
                // Not listed at all (`hidden`); said should it be run.
                Need::Paste if !shell.paste_ready(shell.host_for(self.window)) => {
                    return Some(t!("palette-no-paste"));
                }
                Need::Voice => {
                    if let Some(why) = shell.voice_unavailable() {
                        // Off in every daemon: with several, none is named.
                        let several = shell.hosts().len() > 1;
                        return Some(why.sentence(|| {
                            if several { t!("palette-no-voice-anywhere") } else { t!("palette-no-voice") }
                        }));
                    }
                }
                _ => {}
            }
        }
        (!row.available).then(|| t!("palette-unavailable"))
    }

    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.visible.get(index).and_then(|index| self.rows.get(*index)) else { return };
        let shell = shell::shell(cx);
        if self.reason(row, shell.read(cx)).is_some() {
            return;
        }
        let Some(action) = row.action.as_ref().map(|action| action.boxed_clone()) else { return };
        let invocation = row.invocation.clone();
        let recent = &mut cx.default_global::<RecentCommands>().0;
        recent.retain(|r| *r != invocation);
        recent.insert(0, invocation);
        window.close_dialog(cx);
        let origin = self.origin.clone();
        window.defer(cx, move |window, cx| {
            window.focus(&origin, cx);
            window.dispatch_action(action, cx);
        });
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).query(cx);
        let needle = Needle::new(&query);
        let exact = query.trim();
        let paste = {
            let shell = shell::shell(cx).read(cx);
            shell.paste_ready(shell.host_for(self.window))
        };
        let mut matches: Vec<(usize, usize)> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| !hidden(row, paste))
            .filter_map(|(index, row)| {
                let score = fuzzy_score(&needle, &row.haystack)?;
                Some((index, if exact.eq_ignore_ascii_case(row.invocation.0) { 0 } else { score + 1 }))
            })
            .collect();
        matches.sort_by_key(|(_, score)| *score);
        self.visible = matches.iter().map(|(index, _)| *index).collect();
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let items: Vec<CommandItem> = self
            .visible
            .iter()
            .map(|index| {
                let row = &self.rows[*index];
                let label = row.label.clone();
                let reason = self.reason(row, shell);
                let shortcut = row.shortcut.clone();
                let disabled = reason.is_some();
                let detail = SharedString::from(reason.unwrap_or_else(|| row.invocation.0.to_string()));
                let id = row.invocation.0;
                CommandItem::new().label(label.clone()).disabled(disabled).child(move |_, cx| {
                    v_flex()
                        .debug_selector(move || format!("palette-row-{id}"))
                        .w_full()
                        .gap(rems_from_px(3.))
                        .child(
                            h_flex()
                                .w_full()
                                .gap(rems_from_px(16.))
                                .child(div().flex_1().child(label.clone()))
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(shortcut.clone())),
                        )
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail.clone()))
                })
            })
            .collect();
        let owner = cx.weak_entity();
        div().key_context("CommandPalette").child(
            Command::new(&self.search)
                .bordered(false)
                .filterable(false)
                .placeholder(t!("palette-placeholder"))
                .max_h(rems_from_px(420.))
                .items(items)
                .empty(|_, _, _| div().p_4().child(t!("palette-empty")))
                .on_query(|_, window, _| window.refresh())
                .on_confirm(move |index, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.confirm(index.row, window, cx));
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Needle, fuzzy_score, haystack};

    fn score(query: &str, text: &str) -> Option<usize> {
        fuzzy_score(&Needle::new(query), &haystack(text))
    }

    #[test]
    fn fuzzy_search_takes_abbreviations_and_words_in_any_order() {
        assert!(score("splrt", "Split right workspace::SplitRight").is_some());
        assert!(score("tmp build", "build /tmp/project").is_some());
        assert!(score("absent", "Split right").is_none());
        assert!(score("", "anything").is_some());
        assert!(score("фл", "Файл").is_some());
    }
}
