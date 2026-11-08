//! The one home of everything molf says beside the terminals: a button in
//! the window's top bar, right before the settings, and the list it opens
//! (D342). Nothing to say — no button. One entry — the button says it in
//! its words; more — it counts them by kind, as VS Code's status bar counts
//! problems. The list goes most urgent first, each row with where it is and
//! its buttons.

use std::{rc::Rc, time::Duration};

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex,
};
use gpui_kit::{Animation, AnimationExt as _, AnyElement, App, SharedString, WeakEntity, div, prelude::*};
use molf_core::activity::{Kind, Scope, Source, What};
use molf_layout::WindowId;

use super::{
    Entry,
    row::{self, Size},
    words,
};
use crate::{
    gui::{
        scale::rems_from_px,
        shell::{self, Shell},
        window::WindowView,
    },
    t,
};

/// The entries a window's button shows: all of them but a dictation whose
/// terminal this window has on screen — its pill says it there (V5).
pub fn shown(shell: &Shell, window: WindowId) -> Vec<&Entry> {
    shell
        .activity()
        .list()
        .into_iter()
        .filter(|entry| match (&entry.source, shell.dictation()) {
            (Source::Voice, Some(dictation)) => !shell.shows_session(window, dictation.target.session),
            _ => true,
        })
        .collect()
}

/// The button, or nothing when there is nothing to say.
pub fn button(
    shell: &Shell,
    window: WindowId,
    open: bool,
    view: WeakEntity<WindowView>,
    cx: &App,
) -> Option<AnyElement> {
    let entries = shown(shell, window);
    if entries.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let count = |kind: Kind| entries.iter().filter(|entry| entry.kind == kind).count();
    let ring = entries.iter().filter(|e| e.kind == Kind::Progress).find_map(|e| e.progress?.fraction());
    let face = match entries.as_slice() {
        // One: in its own words.
        [only] => {
            let text = div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_color(if only.kind == Kind::Note { theme.muted_foreground } else { theme.foreground });
            let text = match (&only.what, shell.dictation()) {
                // A recording's clock moves while nothing else does: the
                // words are read again as it ticks, as the pill's are.
                (What::Recording, Some(dictation)) => {
                    let started = dictation.started();
                    text.with_animation(
                        "activity-recording",
                        Animation::new(Duration::from_secs(1)).repeat().with_max_fps(4.0),
                        move |text, _| text.child(SharedString::from(crate::gui::voice::recording_short(started))),
                    )
                    .into_any_element()
                }
                _ => text.child(SharedString::from(words::of(shell, only).short)).into_any_element(),
            };
            h_flex()
                .gap(rems_from_px(6.))
                .max_w(rems_from_px(320.))
                .child(row::mark("activity-button-mark", only.kind, ring, cx))
                .child(text)
        }
        // Several: a count per kind, the most urgent first.
        _ => h_flex().gap(rems_from_px(10.)).children(
            [Kind::Failure, Kind::Action, Kind::Progress, Kind::Note].into_iter().filter(|kind| count(*kind) > 0).map(
                |kind| {
                    let share = if kind == Kind::Progress { ring } else { None };
                    h_flex()
                        .gap(rems_from_px(4.))
                        .child(row::mark(format!("activity-count-{}", kind as usize), kind, share, cx))
                        .child(SharedString::from(count(kind).to_string()))
                },
            ),
        ),
    };
    let spoken = entries.iter().map(|entry| words::of(shell, entry).short).collect::<Vec<_>>().join("; ");
    let trigger = Button::new("activity")
        .debug_selector(|| "activity".into())
        .ghost()
        .xsmall()
        .accessibility_label(t!("activity-button", entries = spoken))
        .child(face.text_xs());
    let on_change = {
        let view = view.clone();
        move |open: &bool, _: &mut gpui_kit::Window, cx: &mut App| {
            let open = *open;
            let _ = view.update(cx, |view, cx| view.set_activity_open(open, cx));
        }
    };
    Some(
        Popover::new("activity-popover")
            .anchor(gpui_kit::Anchor::TopRight)
            .trigger(trigger)
            .open(open)
            .on_open_change(on_change)
            .content(move |_, _, cx| panel(window, view.clone(), cx))
            .into_any_element(),
    )
}

/// The list: read from the shell each time it draws, so an entry that
/// goes while it is open leaves it at once.
fn panel(
    window: WindowId,
    view: WeakEntity<WindowView>,
    cx: &mut gpui_kit::Context<gpui_kit::component::popover::PopoverState>,
) -> AnyElement {
    let shell = shell::shell(cx);
    let shell = shell.read(cx);
    let entries = shown(shell, window);
    let border = cx.theme().border;
    let close: row::After = Rc::new(move |_, cx| {
        let _ = view.update(cx, |view, cx| view.set_activity_open(false, cx));
    });
    let rows =
        entries.iter().enumerate().map(|(index, entry)| {
            let words = words::of(shell, entry);
            let id = format!("activity-{index}");
            let where_ = place(shell, entry);
            v_flex()
                .py_2()
                .gap_1()
                .when(index > 0, |this| this.border_t_1().border_color(border))
                .children(where_.map(|name| {
                    div().text_xs().text_color(cx.theme().muted_foreground).child(SharedString::from(name))
                }))
                .child(row::row(entry, &words, Size::Compact, &id, Some(close.clone()), cx))
        });
    v_flex()
        .debug_selector(|| "activity-list".into())
        .w(rems_from_px(400.))
        .max_h(rems_from_px(480.))
        .px_1()
        .child(div().text_sm().font_weight(gpui_kit::FontWeight::SEMIBOLD).pb_1().child(t!("activity-title")))
        .children(rows)
        .into_any_element()
}

/// Where it is, above a row: the computer's name, and the session's.
fn place(shell: &Shell, entry: &Entry) -> Option<String> {
    let several = shell.hosts().len() > 1;
    match &entry.scope {
        Scope::App => None,
        // A host's standing names its host in its own sentence.
        Scope::Host(_) if matches!(entry.what, What::Host(_)) => None,
        Scope::Host(host) => several.then(|| shell.host_name(*host)),
        Scope::Session(key) => {
            let session = shell.session(*key).map(|s| s.name.clone())?;
            Some(match shell.far_name(key.host) {
                Some(host) => t!("activity-place-session-on", session = session, host = host),
                None => session,
            })
        }
    }
}

/// The entry of this machine's link, large, in place of a window's
/// terminals when it has none to show: a daemon that did not come up, one
/// of another build, the keyring's password window waited at (D342).
pub fn large(shell: &Shell, cx: &App) -> Option<AnyElement> {
    let entry = shell.activity().get(&Source::Link(crate::gui::table::LOCAL))?;
    let words = words::of(shell, entry);
    let theme = cx.theme();
    Some(
        div()
            .debug_selector(|| "activity-large".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(row::row(entry, &words, Size::Large, "activity-large-row", None, cx))
            .into_any_element(),
    )
}

/// The marks of a kind beside a name: a host in the settings sidebar, a
/// section with something to settle.
pub fn dot(kind: Option<Kind>, id: String, cx: &App) -> Option<AnyElement> {
    let kind = kind?;
    Some(
        div()
            .debug_selector(move || id.clone())
            .flex_none()
            .child(Icon::new(row::glyph(kind)).size_3().text_color(row::color(kind, cx)))
            .into_any_element(),
    )
}
