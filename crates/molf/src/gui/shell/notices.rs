//! What is said in a window: a problem stays until dismissed, news goes by
//! itself; and a refused call, said with its host's name (D217).

use gpui_kit::{App, Context, Div, Role, SharedString, Stateful, div, prelude::*};
use molf_proto::CallError;

use crate::gui::{
    shell::{Shell, shell},
    table::HostId,
};

/// Something said in a window: a problem stays until dismissed, news goes
/// by itself.
pub(in crate::gui) enum Notice {
    Problem(String),
    Titled { title: String, text: String },
    Info(String),
}

impl Shell {
    /// A problem, said in the active window; kept until there is one.
    pub fn notice(&mut self, text: String, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.said.push(text.clone());
        self.notices.push(Notice::Problem(text));
        // Outside the shell's update: showing it updates a window.
        cx.defer(show_notices);
    }

    /// A problem with a headline: what, and below it what it means.
    pub fn notice_titled(&mut self, title: String, text: String, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.said.push(format!("{title} / {text}"));
        self.notices.push(Notice::Titled { title, text });
        cx.defer(show_notices);
    }

    /// A call to `host` was refused: said with the host's name when
    /// the window has several (D258), and logged with the daemon's own words — "That
    /// did not work." alone says neither what nor where (D217).
    pub fn fail(&mut self, host: HostId, error: &CallError, cx: &mut Context<Self>) {
        let name = self.far_name(host);
        tracing::warn!(host, name = name.as_deref().unwrap_or("here"), "refused: {error}");
        // Another host off the link has its own row at the foot of the
        // session list saying so; a notice on top would say it twice.
        if name.is_some() && !self.connected_to(host) {
            return;
        }
        let named = self.daemon_named(host);
        self.notice(crate::errors::describe_on(error, named.as_deref()), cx);
    }

    /// News that needs no answer, said in the active window and gone by
    /// itself.
    pub fn inform(&mut self, text: String, cx: &mut Context<Self>) {
        self.notices.push(Notice::Info(text));
        cx.defer(show_notices);
    }
}

/// The notices waiting for a window, into the one the person is in (D157):
/// the settings window when it has the focus — a change made there that
/// was not saved, said behind it in the main window, was never seen —
/// else the active main window.
pub(in crate::gui) fn show_notices(cx: &mut App) {
    let shell = shell(cx);
    let main = shell.read(cx).handle(shell.read(cx).layout.model().active_window());
    let settings = shell.read(cx).settings_window().map(|(handle, _)| handle);
    let focused = cx.active_window();
    let Some(handle) = focused.filter(|focused| Some(*focused) == settings).or(main) else { return };
    let notices = shell.update(cx, |shell, _| std::mem::take(&mut shell.notices));
    if notices.is_empty() {
        return;
    }
    let shown = handle.update(cx, |_, window, cx| {
        use gpui_kit::component::{
            WindowExt as _,
            notification::{Notification, NotificationType},
        };
        for notice in &notices {
            // A problem stays until it is read and dismissed.
            let (kind, stays, title, text) = match notice {
                Notice::Problem(text) => (NotificationType::Error, true, None, text),
                Notice::Titled { title, text } => (NotificationType::Error, true, Some(title), text),
                Notice::Info(text) => (NotificationType::Info, false, None, text),
            };
            // The toast draws its own title and message as bare text, which
            // no screen reader sees — nor a live test (TS7): the words go in
            // as content of our own, each with its name.
            let (title, text) = (title.cloned().map(SharedString::from), SharedString::from(text.clone()));
            let note = Notification::new().with_type(kind).content(move |_, _, _| {
                div()
                    .flex()
                    .flex_col()
                    .when_some(title.clone(), |this, title| {
                        this.child(words("notice-title", title).font_weight(gpui_kit::FontWeight::SEMIBOLD))
                    })
                    .child(words("notice-text", text.clone()))
                    .into_any_element()
            });
            window.push_notification(note.autohide(!stays), cx);
        }
    });
    // The window closed in between: the notices wait for the next one,
    // ahead of any said since.
    if shown.is_err() {
        shell.update(cx, |shell, _| {
            let later = std::mem::replace(&mut shell.notices, notices);
            shell.notices.extend(later);
        });
    }
}

/// A line of a notice, named for whoever reads the window from outside. A
/// label's words are its value, as GPUI's own text gives them: UI Automation
/// names a label by its value and leaves a name set beside it unread.
fn words(id: &'static str, text: SharedString) -> Stateful<Div> {
    div().id(id).role(Role::Label).aria_label(text.clone()).aria_value(text.clone()).text_sm().child(text)
}
