//! What is said in a window: a problem stays until dismissed, news goes by
//! itself; and a refused call, said with its computer's name (D217).

use gpui_kit::{App, Context};
use molf_proto::CallError;

use crate::gui::{
    shell::{Shell, shell},
    table::Computer,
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

    /// A call to `computer` was refused: said with the computer's name when
    /// the window has several (D258), and logged with the daemon's own words — "That
    /// did not work." alone says neither what nor where (D217).
    pub fn fail(&mut self, computer: Computer, error: &CallError, cx: &mut Context<Self>) {
        let name = self.far_name(computer);
        tracing::warn!(computer, name = name.as_deref().unwrap_or("here"), "refused: {error}");
        // Another computer off the line has its own row at the foot of the
        // session list saying so; a notice on top would say it twice.
        if name.is_some() && !self.connected_to(computer) {
            return;
        }
        let named = self.daemon_named(computer);
        self.notice(crate::errors::describe_on(error, named.as_deref()), cx);
    }

    /// News that needs no answer, said in the active window and gone by
    /// itself.
    pub fn inform(&mut self, text: String, cx: &mut Context<Self>) {
        self.notices.push(Notice::Info(text));
        cx.defer(show_notices);
    }
}

/// The notices waiting for a window, into the active one.
pub(in crate::gui) fn show_notices(cx: &mut App) {
    let shell = shell(cx);
    let Some(handle) = shell.read(cx).handle(shell.read(cx).layout.model().active_window()) else { return };
    let notices = shell.update(cx, |shell, _| std::mem::take(&mut shell.notices));
    if notices.is_empty() {
        return;
    }
    let shown = handle.update(cx, |_, window, cx| {
        use gpui_kit::component::{WindowExt as _, notification::Notification};
        for notice in &notices {
            let note = match notice {
                // A problem stays until it is read and dismissed.
                Notice::Problem(text) => Notification::error(text.clone()).autohide(false),
                Notice::Titled { title, text } => {
                    Notification::error(text.clone()).title(title.clone()).autohide(false)
                }
                Notice::Info(text) => Notification::info(text.clone()),
            };
            window.push_notification(note, cx);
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
