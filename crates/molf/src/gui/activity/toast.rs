//! Toasts: an entry popping out of the Activity button's corner — never a
//! message of its own. It carries the entry's buttons; a note goes
//! after 5 s, the rest after 10 s, the count paused while the pointer is
//! over it. A failure with something to do stays in the list after its
//! toast has gone: the toast's own cross hides the toast, not the entry.
//! Each source has one toast at a time: a new one replaces it rather than
//! piling up.

use std::{cell::Cell, cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use gpui_kit::{
    App, SharedString, Window,
    component::{WindowExt as _, live_region::LiveRegion, notification::Notification},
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

/// How often a toast's clock looks whether the pointer is over it.
const TICK: Duration = Duration::from_millis(250);

/// The kind of id every toast goes by.
struct Toast;

thread_local! {
    /// The toast each source shows now, by its id: the next of the source
    /// takes it down. Every toast has an id of its own, so the clock of one
    /// taken down early can never take down the one that replaced it.
    static SHOWING: RefCell<HashMap<String, SharedString>> = RefCell::default();
}

/// The id of one toast: its source and the put it says.
fn id(entry: &Entry) -> SharedString {
    format!("{:?}-{}", entry.source, entry.seq).into()
}

/// The toasts waiting, into the window the person is in: the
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
    // Something said once is its own source: nothing to replace.
    if !matches!(entry.source, Source::Said(_)) {
        let source = format!("{:?}", entry.source);
        if let Some(shown) = SHOWING.with_borrow_mut(|showing| showing.insert(source, key.clone())) {
            window.remove_notification1::<Toast>(shown, cx);
        }
    }
    let words = {
        let shell = shell(cx);
        words::of(shell.read(cx), entry)
    };
    let hovered = Rc::new(Cell::new(false));
    let close: row::After = {
        let key = key.clone();
        Rc::new(move |window, cx| window.remove_notification1::<Toast>(key.clone(), cx))
    };
    let failure = matches!(entry.kind, Kind::Failure);
    let content = {
        let (entry, words, hovered, close) = (entry.clone(), words.clone(), hovered.clone(), close.clone());
        move |_: &mut Notification, _: &mut Window, cx: &mut gpui_kit::Context<Notification>| {
            let hovered = hovered.clone();
            // Read out as it comes up, over whatever is being read when it
            // is a failure: a toast takes no focus, and nothing else tells
            // who does not see it.
            let said = LiveRegion::new("said", words.spoken()).absolute().size_0().overflow_hidden();
            let said = if failure { said.assertive() } else { said };
            div()
                .id("toast")
                .on_hover(move |over, _, _| hovered.set(*over))
                .child(said)
                .child(row::row(&entry, &words, Size::Toast, "toast", Some(close.clone()), cx))
                .into_any_element()
        }
    };
    // Our own clock rather than the library's: it knows one length only,
    // and none at all for a toast with buttons. No type either: the row
    // draws the kind's own mark, and a type would draw a second icon.
    let note = Notification::new().id1::<Toast>(key.clone()).content(content).autohide(false);
    window.push_notification(note, cx);
    let mut left = stays(entry.kind);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        // Only the time the pointer is away counts.
        while !left.is_zero() {
            cx.background_executor().timer(TICK).await;
            if !hovered.get() {
                left = left.saturating_sub(TICK);
            }
        }
        SHOWING.with_borrow_mut(|showing| showing.retain(|_, shown| *shown != key));
        let _ = handle.update(cx, |_, window, cx| window.remove_notification1::<Toast>(key, cx));
    })
    .detach();
}
