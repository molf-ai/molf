//! Agent notifications on the desktop (S11), one per session.
//!
//! On Linux they go to `org.freedesktop.Notifications` from here rather than
//! through GPUI's system notifications: those carry a title and a body and
//! nothing else — no icon, no desktop entry — and cannot take one back
//! (`dismiss` is a no-op there). A session that waits, then finishes, would
//! leave two notes behind, and both would stay after the person has looked.
//! Here a session's newer note replaces its older one, and a note goes once
//! the session has been seen or has ended. On macOS GPUI's own go to the
//! notification center, which replaces and takes back by tag, and carries
//! buttons.

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use molf_proto::SessionId;

/// What a note says: the session as the list names it, what happened, and
/// where. The name leads because it is what tells one note from the next.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub title: String,
    pub status: String,
    pub folder: String,
    /// The agent asks for a permission: `Yes` can answer it from the note.
    pub answerable: bool,
    /// Shown without the desktop's sound (`agent.sound`).
    pub quiet: bool,
}

/// What the person did with a note.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reply {
    Show,
    /// Enter into the session: the prompt's first choice (D161).
    Yes,
}

impl Note {
    /// The body as plain text, one fact per line.
    pub fn body(&self) -> String {
        format!("{}\n{}", self.status, self.folder)
    }
}

#[cfg(target_os = "linux")]
pub use linux::Desktop;
#[cfg(target_os = "macos")]
pub use mac::Desktop;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub struct Desktop;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl Desktop {
    /// Elsewhere the window's own notifications serve (`Shell` falls back
    /// to them when this is `None`).
    pub fn connect(_replied: impl Fn(SessionId, Reply) + Send + 'static, _cx: &mut gpui::App) -> Option<Self> {
        None
    }
    pub fn show(&self, _session: SessionId, _note: Note) {}
    pub fn retract(&self, _session: SessionId) {}
}

#[cfg(target_os = "macos")]
mod mac {
    use futures::{StreamExt as _, channel::mpsc};
    use gpui::{App, SystemNotification, SystemNotificationAction};
    use molf_proto::SessionId;

    use super::{Note, Reply};
    use crate::t;

    const YES: &str = "yes";
    const SHOW: &str = "show";

    enum Command {
        Show(SystemNotification),
        Retract(String),
    }

    /// GPUI's notifications need the app; this hands them to it from a
    /// caller that has none at hand.
    pub struct Desktop {
        commands: mpsc::UnboundedSender<Command>,
    }

    fn tag(session: SessionId) -> String {
        format!("molf-session-{}", session.0)
    }

    impl Desktop {
        /// `None` outside an app bundle: the notification center aborts the
        /// process there, and the window's own notes serve instead.
        pub fn connect(replied: impl Fn(SessionId, Reply) + Send + 'static, cx: &mut App) -> Option<Self> {
            if !crate::gui::mac::in_bundle() {
                return None;
            }
            cx.on_system_notification_response(move |response, _| {
                let Some(session) = response.tag.strip_prefix("molf-session-").and_then(|id| id.parse().ok()) else {
                    return;
                };
                let reply = if response.action_id.as_deref() == Some(YES) { Reply::Yes } else { Reply::Show };
                replied(SessionId(session), reply);
            });
            let (commands, mut received) = mpsc::unbounded();
            cx.spawn(async move |cx| {
                while let Some(command) = received.next().await {
                    cx.update(|cx| match command {
                        Command::Show(note) => cx.show_system_notification(note),
                        Command::Retract(tag) => cx.dismiss_system_notification(&tag),
                    });
                }
            })
            .detach();
            Some(Desktop { commands })
        }

        pub fn show(&self, session: SessionId, note: Note) {
            let actions = if note.answerable {
                vec![
                    SystemNotificationAction { id: YES.into(), label: t!("notify-yes").into() },
                    SystemNotificationAction { id: SHOW.into(), label: t!("notify-show").into() },
                ]
            } else {
                Vec::new()
            };
            let body = note.body();
            let _ = self.commands.unbounded_send(Command::Show(SystemNotification {
                tag: tag(session).into(),
                title: note.title.into(),
                body: body.into(),
                actions,
            }));
        }

        pub fn retract(&self, session: SessionId) {
            let _ = self.commands.unbounded_send(Command::Retract(tag(session)));
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex, PoisonError, mpsc},
    };

    use molf_proto::SessionId;
    use zbus::{
        MatchRule,
        blocking::{Connection, MessageIterator, Proxy},
    };

    use super::Note;
    use crate::t;

    const DESTINATION: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    /// The name the installed icon and `.desktop` file go by (`flake.nix`).
    const APP: &str = "molf";
    /// The action a click on the note itself invokes.
    const DEFAULT_ACTION: &str = "default";

    enum Command {
        Show(SessionId, Note),
        Retract(SessionId),
    }

    /// The server's id of each session's note on screen. Both threads need
    /// it: the sender to replace and close, the listener to name the
    /// session a click was on.
    #[derive(Default)]
    struct Shown(HashMap<SessionId, u32>);

    impl Shown {
        fn session_of(&self, id: u32) -> Option<SessionId> {
            self.0.iter().find(|(_, shown)| **shown == id).map(|(session, _)| *session)
        }
    }

    /// The desktop's notification server, spoken to from a thread of its
    /// own: a call is a round trip to another process, which may be slow or
    /// gone, and the window must not wait on it.
    pub struct Desktop {
        commands: mpsc::Sender<Command>,
    }

    impl Desktop {
        /// `None` without a session bus: the dot in the list and on the tab
        /// is still there (S11).
        pub fn connect(
            replied: impl Fn(SessionId, super::Reply) + Send + 'static,
            _cx: &mut gpui::App,
        ) -> Option<Self> {
            let clicked = move |session| replied(session, super::Reply::Show);
            let connection = Connection::session()
                .inspect_err(|error| tracing::warn!("notifications: no session bus: {error}"))
                .ok()?;
            let shown = Arc::new(Mutex::new(Shown::default()));
            let (commands, received) = mpsc::channel();
            let sender = {
                let (connection, shown) = (connection.clone(), shown.clone());
                std::thread::Builder::new()
                    .name("notifications".into())
                    .spawn(move || send(connection, shown, received))
            };
            let listener = std::thread::Builder::new()
                .name("notification-clicks".into())
                .spawn(move || listen(connection, shown, clicked));
            if let Err(error) = sender.and(listener) {
                tracing::warn!("notifications: no thread for them: {error}");
                return None;
            }
            Some(Desktop { commands })
        }

        pub fn show(&self, session: SessionId, note: Note) {
            let _ = self.commands.send(Command::Show(session, note));
        }

        pub fn retract(&self, session: SessionId) {
            let _ = self.commands.send(Command::Retract(session));
        }
    }

    fn send(connection: Connection, shown: Arc<Mutex<Shown>>, commands: mpsc::Receiver<Command>) {
        let server = match Proxy::new(&connection, DESTINATION, PATH, DESTINATION) {
            Ok(server) => server,
            Err(error) => return tracing::warn!("notifications: {error}"),
        };
        // A server that reads the body as markup would take a `<` in a
        // folder's name for a tag. Asked once; a server that comes later is
        // assumed to be alike.
        let markup = server
            .call::<_, _, Vec<String>>("GetCapabilities", &())
            .is_ok_and(|caps| caps.iter().any(|cap| cap == "body-markup"));
        for command in commands {
            match command {
                Command::Show(session, note) => {
                    let replaces = shown.lock().unwrap_or_else(PoisonError::into_inner).0.get(&session).copied();
                    let body = if markup { escape(&note.body()) } else { note.body() };
                    let mut hints = HashMap::from([("desktop-entry", zbus::zvariant::Value::from(APP))]);
                    if note.quiet {
                        hints.insert("suppress-sound", zbus::zvariant::Value::from(true));
                    }
                    let show = t!("notify-show");
                    let actions = [DEFAULT_ACTION, show.as_str()];
                    let args = (
                        APP,
                        replaces.unwrap_or(0),
                        APP,
                        note.title.as_str(),
                        body.as_str(),
                        &actions[..],
                        hints,
                        -1i32,
                    );
                    match server.call::<_, _, u32>("Notify", &args) {
                        Ok(id) => {
                            shown.lock().unwrap_or_else(PoisonError::into_inner).0.insert(session, id);
                        }
                        Err(error) => tracing::warn!(%session, "notification not shown: {error}"),
                    }
                }
                Command::Retract(session) => {
                    let id = shown.lock().unwrap_or_else(PoisonError::into_inner).0.remove(&session);
                    if let Some(id) = id
                        && let Err(error) = server.call::<_, _, ()>("CloseNotification", &(id,))
                    {
                        tracing::debug!(%session, "notification not closed: {error}");
                    }
                }
            }
        }
    }

    /// Clicks, and notes the person or the server closed: a closed note is
    /// not replaced but shown anew, as its id may be given out again. One
    /// stream for both, in the order sent — a click is followed by the note
    /// closing, and read apart the close could win and lose the click.
    fn listen(connection: Connection, shown: Arc<Mutex<Shown>>, clicked: impl Fn(SessionId)) {
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(DESTINATION)
            .and_then(|rule| rule.path(PATH))
            .map(|rule| rule.build());
        let signals = match rule.and_then(|rule| MessageIterator::for_match_rule(rule, &connection, None)) {
            Ok(signals) => signals,
            Err(error) => return tracing::warn!("notifications: clicks not heard: {error}"),
        };
        for message in signals.flatten() {
            let header = message.header();
            let body = message.body();
            let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
            match header.member().map(|m| m.as_str()) {
                Some("ActionInvoked") => {
                    let Ok((id, action)) = body.deserialize::<(u32, String)>() else { continue };
                    // Signals are broadcast: only ids this process holds
                    // are its notes.
                    if action == DEFAULT_ACTION
                        && let Some(session) = shown.session_of(id)
                    {
                        drop(shown);
                        clicked(session);
                    }
                }
                Some("NotificationClosed") => {
                    if let Ok((id, _reason)) = body.deserialize::<(u32, u32)>() {
                        shown.0.retain(|_, shown| *shown != id);
                    }
                }
                _ => {}
            }
        }
    }

    /// The body markup's reserved characters, as the specification lists them.
    fn escape(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn markup_characters_in_a_body_are_text() {
            assert_eq!(escape("~/a<b>&c"), "~/a&lt;b&gt;&amp;c");
        }
    }
}
