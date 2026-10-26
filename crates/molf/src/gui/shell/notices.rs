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
    Titled {
        title: String,
        text: String,
    },
    Info(String),
    /// News with an address to open: what was published (D405).
    Link {
        text: String,
        url: String,
    },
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
        self.fail_about(host, None, error, cx);
    }

    /// [`Shell::fail`] of a call about the integration `integration`: its
    /// failure said in that service's name (D459) — the failure itself
    /// does not say whose it is.
    pub fn fail_about(&mut self, host: HostId, integration: Option<&str>, error: &CallError, cx: &mut Context<Self>) {
        let name = self.far_name(host);
        tracing::warn!(host, name = name.as_deref().unwrap_or("here"), "refused: {error}");
        // Another host off the link has its own row at the foot of the
        // session list saying so; a notice on top would say it twice.
        if name.is_some() && !self.connected_to(host) {
            return;
        }
        // A session that ended under a call — closed, deleted, gone with
        // its host — leaves nothing to do: the list already says it is
        // gone. Said for every view still holding it, it stacked up.
        if error.code == molf_proto::ErrorCode::NoSuchSession {
            return;
        }
        let named = self.daemon_named(host);
        let words = match integration {
            Some(id) => crate::errors::describe_for(id, error, named.as_deref()),
            None => crate::errors::describe_on(error, named.as_deref()),
        };
        self.notice(words, cx);
    }

    /// News with the address it is about and a button that opens it, gone
    /// by itself: the address is on the clipboard already (D405).
    pub fn notice_link(&mut self, text: String, url: String, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.said.push(format!("{text} {url}"));
        self.notices.push(Notice::Link { text, url });
        cx.defer(show_notices);
    }

    /// News that needs no answer, said in the active window and gone by
    /// itself.
    pub fn inform(&mut self, text: String, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.informed.push(text.clone());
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
        use gpui_kit::component::{
            WindowExt as _,
            notification::{Notification, NotificationType},
        };
        for notice in &notices {
            if let Notice::Link { text, url } = notice {
                window.push_notification(link(text, url), cx);
                continue;
            }
            // A problem stays until it is read and dismissed.
            let (kind, stays, title, text) = match notice {
                Notice::Problem(text) => (NotificationType::Error, true, None, text),
                Notice::Titled { title, text } => (NotificationType::Error, true, Some(title), text),
                Notice::Info(text) | Notice::Link { text, .. } => (NotificationType::Info, false, None, text),
            };
            // The toast draws its own title and message as bare text, which
            // no screen reader sees — nor a live test (TS7): the words go in
            // as content of our own, each with its name.
            let (title, text) = (title.cloned().map(SharedString::from), SharedString::from(text.clone()));
            let same = SharedString::from(format!("{}\n{text}", title.as_deref().unwrap_or_default()));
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
            // One of each: the same words said again replace the toast
            // showing them rather than stacking a second under it.
            let note = note.id1::<Notice>(same);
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

/// What was published: the words, the address under them, and Open. Gone
/// by itself like other news — the address is on the clipboard.
fn link(text: &str, url: &str) -> gpui_kit::component::notification::Notification {
    use gpui_kit::component::{
        button::{Button, ButtonVariants as _},
        notification::{Notification, NotificationType},
    };
    let (text, url) = (SharedString::from(text.to_string()), SharedString::from(url.to_string()));
    let shown = url.clone();
    Notification::new()
        .with_type(NotificationType::Success)
        .content(move |_, _, _| {
            div()
                .flex()
                .flex_col()
                .child(words("notice-text", text.clone()))
                .child(words("notice-link", shown.clone()).text_xs().debug_selector(|| "notice-link".into()))
                .into_any_element()
        })
        .action(move |_, _, _| {
            let url = url.clone();
            Button::new("paste-open")
                .debug_selector(|| "paste-open".into())
                .label(crate::t!("publish-open"))
                .primary()
                .on_click(move |_, _, cx| {
                    // Only a page: the service's answer was checked for it,
                    // and is checked again where it is opened.
                    if url.starts_with("https://") || url.starts_with("http://") {
                        cx.open_url(&url);
                    }
                })
        })
        // `action` keeps a toast up; this one is news.
        .autohide(true)
}

/// A line of a notice, named for whoever reads the window from outside. A
/// label's words are its value, as GPUI's own text gives them: UI Automation
/// names a label by its value and leaves a name set beside it unread.
fn words(id: &'static str, text: SharedString) -> Stateful<Div> {
    div().id(id).role(Role::Label).aria_label(text.clone()).aria_value(text.clone()).text_sm().child(text)
}

impl super::Shell {
    pub(in crate::gui) fn take_restarted(
        &mut self,
        host: crate::gui::table::HostId,
        restarted: &[molf_proto::RestartedSession],
        cx: &mut gpui_kit::Context<Self>,
    ) {
        for restored in restarted {
            if !self.told_restarted.insert((host, restored.event)) {
                continue;
            }
            let project = self.folder_at(host, restored.folder.as_path()).map(|f| f.name).unwrap_or_else(|| {
                restored
                    .folder
                    .as_path()
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| restored.folder.display())
            });
            let said = match self.far_name(host) {
                None => crate::t!("session-restarted-continued", project = project),
                Some(host) => crate::t!("session-restarted-continued-on", project = project, host = host),
            };
            self.inform(said, cx);
        }
    }
}
