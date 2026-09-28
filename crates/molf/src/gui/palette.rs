//! The palette (C11, S6): one panel shaped like Spotlight for sessions and
//! commands, as the macOS design draws it. `⇧⌘P` opens it on the commands,
//! `⌘K` on the sessions; typing searches both. A session is shown where it
//! is, or here with `switcher::ShowHere`; a command dispatches the same
//! action a key would, into the focus the panel was opened from. A command
//! that cannot run here is shown dimmed, with why.

use gpui::{
    Action, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Global, Keystroke, SharedString,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _, IndexPath, WindowExt as _,
    command::{Command, CommandGroup, CommandItem, CommandState},
    h_flex,
};
use molf_keymap::{COMMANDS, Need, actions::switcher::ShowHere};
use molf_layout::Place;
use molf_proto::SessionId;
use serde_json::Value;

use super::{
    chrome::chrome,
    shell::{self, Shell},
    status,
};
use crate::{i18n, t, themes};

/// A command with an argument, as the palette offers it and remembers it.
type Invocation = (&'static str, Option<Value>);

/// One command row, with everything that does not change while the panel is
/// open worked out when it opens: the action, its key, the text searched.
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

/// A subsequence matcher. Space-separated words may match different parts of
/// the text in any order.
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

/// A key as a Mac writes it: `⇧⌘D`, modifiers in the system's order.
pub(super) fn key_label(keystroke: &Keystroke) -> String {
    let m = &keystroke.modifiers;
    let mut label = String::new();
    for (on, symbol) in [(m.control, "⌃"), (m.alt, "⌥"), (m.shift, "⇧"), (m.platform, "⌘")] {
        if on {
            label.push_str(symbol);
        }
    }
    let key = match keystroke.key.as_str() {
        "enter" => "↩".to_string(),
        "escape" => "⎋".to_string(),
        "backspace" => "⌫".to_string(),
        "delete" => "⌦".to_string(),
        "tab" => "⇥".to_string(),
        "space" => "␣".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "pageup" => "⇞".to_string(),
        "pagedown" => "⇟".to_string(),
        "home" => "↖".to_string(),
        "end" => "↘".to_string(),
        key => key.to_uppercase(),
    };
    label.push_str(&key);
    label
}

pub(super) fn keys_label(keystrokes: &[gpui::KeybindingKeystroke]) -> String {
    let joined: Vec<String> = keystrokes
        .iter()
        .map(
            |keystroke| {
                if cfg!(target_os = "macos") { key_label(keystroke.inner()) } else { keystroke.inner().to_string() }
            },
        )
        .collect();
    joined.join(" ")
}

#[derive(Clone, Copy, PartialEq)]
pub enum Start {
    Commands,
    Sessions,
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Sessions,
    Commands,
}

struct Palette {
    window: molf_layout::WindowId,
    /// Where the keyboard was when the panel opened: commands run there.
    origin: FocusHandle,
    search: Entity<CommandState>,
    rows: Vec<Row>,
    /// What is on screen now, by section, as the list numbers them.
    sections: Vec<Section>,
    sessions: Vec<SessionId>,
    commands: Vec<usize>,
}

pub fn open(window_id: molf_layout::WindowId, fallback: FocusHandle, start: Start, window: &mut Window, cx: &mut App) {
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
                .map(|binding| keys_label(binding.keystrokes()))
                .unwrap_or_default()
                .into();
            // What the command needs comes from where it is declared.
            let requires = molf_keymap::command(id).map_or(&[][..], |spec| spec.requires);
            let haystack = haystack(&format!("{label} {id}"));
            Row { invocation, label, requires, action, available, shortcut, haystack }
        })
        .collect();
    // The ones run last first, then the registry's own order: the things
    // done most — a terminal, a split — lead.
    let recent = &cx.default_global::<RecentCommands>().0;
    let declared = |id: &str| COMMANDS.iter().position(|spec| spec.id == id).unwrap_or(usize::MAX);
    rows.sort_by_cached_key(|row| {
        (recent.iter().position(|r| *r == row.invocation).unwrap_or(usize::MAX), declared(row.invocation.0))
    });
    let view = cx.new(|cx| {
        cx.observe(&shell::shell(cx), |_, _, cx| cx.notify()).detach();
        Palette {
            window: window_id,
            origin,
            search: search.clone(),
            rows,
            sections: Vec::new(),
            sessions: Vec::new(),
            commands: Vec::new(),
        }
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let view = view.clone();
        dialog
            .w(px(620.))
            .margin_top(px(96.))
            .bg(super::chrome::chrome(cx).capsule)
            .p_0()
            .close_button(false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    // The first row of the section asked for, once the list has rows: the
    // list is filled when it is first drawn.
    let focused = search.clone();
    window.defer(cx, move |window, cx| {
        let handle = focused.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    window
        .spawn(cx, async move |cx| {
            for _ in 0..20 {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let placed = cx.update(|window, cx| {
                    let has_sessions = shell::shell(cx).read(cx).sessions().iter().next().is_some();
                    if search.read(cx).matched_count() == 0 {
                        return false;
                    }
                    let section = usize::from(start == Start::Commands && has_sessions);
                    search.update(cx, |state, cx| {
                        state.set_selected_index(Some(IndexPath::new(0).section(section)), window, cx)
                    });
                    true
                });
                if placed.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
}

impl Palette {
    /// Why a command cannot run from here, or `None` when it can. What it
    /// needs may come and go while the panel is open — the daemon, the last
    /// tab — so that part is asked every time.
    fn reason(&self, row: &Row, shell: &Shell) -> Option<String> {
        let has_tab = shell.model().window(self.window).is_some_and(|w| !w.is_empty());
        for need in row.requires {
            match need {
                Need::Terminal if !has_tab => return Some(t!("palette-no-terminal")),
                Need::Tab if !has_tab => return Some(t!("palette-no-tab")),
                Need::Daemon if !shell.connected() => return Some(t!("palette-disconnected")),
                Need::Voice if !shell.voice_enabled() => return Some(t!("palette-no-voice")),
                _ => {}
            }
        }
        (!row.available).then(|| t!("palette-unavailable"))
    }

    fn confirm(&mut self, index: IndexPath, here: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.sections.get(index.section) {
            Some(Section::Sessions) => {
                let Some(session) = self.sessions.get(index.row).copied() else { return };
                window.close_dialog(cx);
                let this_window = self.window;
                shell::later(cx, move |shell, cx| {
                    if shell.session(session).is_none() {
                        return;
                    }
                    if here {
                        shell.show_at(session, Place::Window(this_window), cx);
                    } else {
                        let window = shell.window_of_session(session).unwrap_or(this_window);
                        shell.reveal(session, window, cx);
                    }
                });
            }
            Some(Section::Commands) => {
                let Some(row) = self.commands.get(index.row).and_then(|index| self.rows.get(*index)) else { return };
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
            None => {}
        }
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).query(cx);
        let needle = Needle::new(&query);
        let exact = query.trim();
        let c = chrome(cx);
        let (secondary, dot) = (c.secondary, c.dot);
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let home = shell.dirs().home.clone();

        self.sessions.clear();
        let session_items: Vec<CommandItem> = shell
            .sessions_by_recency()
            .into_iter()
            .filter_map(|session| {
                let cwd = session.cwd.display_from(home.as_deref());
                fuzzy_score(&needle, &haystack(&format!("{} {} {}", session.name, cwd, session.title)))?;
                self.sessions.push(session.id);
                let label = SharedString::from(session.name.clone());
                let detail = SharedString::from(match shell.window_of_session(session.id) {
                    Some(window) if window != self.window => {
                        shell.model().window(window).map(|w| t!("session-in-window", n = w.number)).unwrap_or_default()
                    }
                    None if !status::needs_you(session) => t!("session-not-open"),
                    _ => status::line(session, home.as_deref()),
                });
                let needs_you = status::needs_you(session);
                Some(CommandItem::new().label(label.clone()).child(move |_, _| {
                    h_flex()
                        .w_full()
                        .gap(px(10.))
                        .child(div().size(px(8.)).flex_none().rounded_full().when(needs_you, |d| d.bg(dot)))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(div().flex_none().text_size(px(12.)).text_color(secondary).child(detail.clone()))
                }))
            })
            .collect();

        let mut matches: Vec<(usize, usize)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let score = fuzzy_score(&needle, &row.haystack)?;
                Some((index, if exact.eq_ignore_ascii_case(row.invocation.0) { 0 } else { score + 1 }))
            })
            .collect();
        matches.sort_by_key(|(_, score)| *score);
        self.commands = matches.iter().map(|(index, _)| *index).collect();
        let command_items: Vec<CommandItem> = self
            .commands
            .iter()
            .map(|index| {
                let row = &self.rows[*index];
                let label = row.label.clone();
                let reason = self.reason(row, shell);
                let disabled = reason.is_some();
                let right = SharedString::from(reason.unwrap_or_else(|| row.shortcut.to_string()));
                CommandItem::new().label(label.clone()).disabled(disabled).child(move |_, _| {
                    h_flex()
                        .w_full()
                        .gap(px(16.))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(div().flex_none().text_size(px(12.)).text_color(secondary).child(right.clone()))
                })
            })
            .collect();

        self.sections.clear();
        let mut list = Command::new(&self.search)
            .bordered(false)
            .filterable(false)
            .placeholder(t!("palette-placeholder"))
            .max_h(px(440.))
            .empty(|_, _, _| div().p_4().child(t!("palette-empty")))
            .on_query(|_, window, _| window.refresh());
        if !session_items.is_empty() {
            self.sections.push(Section::Sessions);
            list = list.group(CommandGroup::new().label(t!("palette-sessions")).items(session_items));
        }
        if !command_items.is_empty() {
            self.sections.push(Section::Commands);
            list = list.group(CommandGroup::new().label(t!("palette-commands")).items(command_items));
        }
        let owner = cx.weak_entity();
        let search = self.search.clone();
        div()
            .key_context("CommandPalette SessionSwitcher")
            .text_size(px(14.))
            .pb(px(6.))
            // Into this window rather than where it is (S6); a command of its
            // own, so the key is the person's to choose.
            .on_action(cx.listener(move |this, _: &ShowHere, window, cx| {
                if let Some(index) = search.read(cx).selected_index() {
                    this.confirm(index, true, window, cx);
                }
            }))
            .child(list.on_confirm(move |index, window, cx| {
                let _ = owner.update(cx, |this, cx| this.confirm(index, false, window, cx));
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Needle, fuzzy_score, haystack, key_label};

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

    #[test]
    fn a_key_is_written_as_a_mac_writes_it() {
        let key = |text: &str| key_label(&gpui::Keystroke::parse(text).unwrap());
        assert_eq!(key("cmd-shift-d"), "⇧⌘D");
        assert_eq!(key("ctrl-q"), "⌃Q");
        assert_eq!(key("cmd-,"), "⌘,");
        assert_eq!(key("ctrl-cmd-f"), "⌃⌘F");
        assert_eq!(key("cmd-alt-left"), "⌥⌘←");
    }
}
