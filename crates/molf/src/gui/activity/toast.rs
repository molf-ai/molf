//! Toasts: an entry popping out of the Activity button's corner — never a
//! message of its own (D342). It carries the entry's buttons; a note goes
//! after 5 s, the rest after 10 s, the count paused while the pointer is
//! over it. A failure with something to do stays in the list after its
//! toast has gone. Each source has one toast at a time: a new one replaces
//! it rather than piling up.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui_kit::{
    App, Role, SharedString, Window,
    component::{
        WindowExt as _,
        notification::{Notification, NotificationType},
    },
    div,
    prelude::*,
};
use molf_core::activity::{Kind, Source};

use super::{
    Entry,
    row::{self, Size},
    words,
};
use crate::gui::shell::shell;

/// How long a toast stays, by its kind (decided 2026-11-08).
fn stays(kind: Kind) -> Duration {
    match kind {
        Kind::Note => Duration::from_secs(5),
        _ => Duration::from_secs(10),
    }
}

/// The id a toast goes by: its source's, so a second one replaces it.
struct Toast;

fn id(entry: &Entry) -> SharedString {
    match &entry.source {
        Source::Said(_) => format!("said-{}", entry.seq),
        source => format!("{source:?}"),
    }
    .into()
}

/// The toasts waiting, into the window the person is in (D157): the
/// settings window when it has the focus — a change made there that was
/// not saved, said behind it in the main window, was never seen — else the
/// active main window.
pub fn show(cx: &mut App) {
    let shell = shell(cx);
    let main = shell.read(cx).handle(shell.read(cx).layout.model().active_window());
    let settings = shell.read(cx).settings_window().map(|(handle, _)| handle);
    let focused = cx.active_window();
    let Some(handle) = focused.filter(|focused| Some(*focused) == settings).or(main) else { return };
    let toasts = shell.update(cx, |shell, _| shell.activity.toasts());
    if toasts.is_empty() {
        return;
    }
    let shown = handle.update(cx, |_, window, cx| {
        for entry in &toasts {
            pop(entry, window, cx);
        }
    });
    // The window closed in between: they wait for the next one.
    if shown.is_err() {
        shell.update(cx, |shell, _| {
            for entry in toasts {
                shell.activity.say(entry);
            }
        });
    }
}

fn pop(entry: &Entry, window: &mut Window, cx: &mut App) {
    let key = id(entry);
    let words = {
        let shell = shell(cx);
        words::of(shell.read(cx), entry)
    };
    let hovered = Rc::new(Cell::new(false));
    let close: row::After = {
        let key = key.clone();
        Rc::new(move |window, cx| window.remove_notification1::<Toast>(key.clone(), cx))
    };
    let kind = match entry.kind {
        Kind::Failure => NotificationType::Error,
        Kind::Action => NotificationType::Warning,
        _ => NotificationType::Info,
    };
    let content = {
        let (entry, words, hovered, close) = (entry.clone(), words.clone(), hovered.clone(), close.clone());
        move |_: &mut Notification, _: &mut Window, cx: &mut gpui_kit::Context<Notification>| {
            let hovered = hovered.clone();
            div()
                .id("toast")
                .role(Role::Status)
                .aria_label(SharedString::from(words.spoken()))
                .on_hover(move |over, _, _| hovered.set(*over))
                .child(row::row(&entry, &words, Size::Compact, "toast", Some(close.clone()), cx))
                .into_any_element()
        }
    };
    // Our own clock rather than the library's: it knows one length only,
    // and none at all for a toast with buttons.
    let note = Notification::new().id1::<Toast>(key.clone()).with_type(kind).content(content).autohide(false);
    window.push_notification(note, cx);
    let wait = stays(entry.kind);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(wait).await;
            if !hovered.get() {
                break;
            }
        }
        let _ = handle.update(cx, |_, window, cx| window.remove_notification1::<Toast>(key, cx));
    })
    .detach();
}
