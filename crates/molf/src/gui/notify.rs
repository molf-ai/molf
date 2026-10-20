//! Agent notifications on the desktop (S11), one per session: the
//! freedesktop server on Linux, the shell's toasts on Windows, the Kit's own
//! elsewhere.
//!
//! On Linux they go to `org.freedesktop.Notifications` from here rather than
//! through GPUI's system notifications: those carry a title and a body and
//! nothing else — no icon, no desktop entry — and cannot take one back
//! (`dismiss` is a no-op there). A session that waits, then finishes, would
//! leave two notes behind, and both would stay after the person has looked.
//! Here a session's newer note replaces its older one, and a note goes once
//! the session has been seen or has ended.

/// What a note says: the session as the list names it, what happened, and
/// where. The name leads because it is what tells one note from the next.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub title: String,
    pub status: String,
    /// The agent's own words when it said what it wants or how its turn
    /// ended; else the session's folder.
    pub detail: String,
    /// Shown without the desktop's sound (`agent.sound`).
    pub quiet: bool,
}

impl Note {
    /// The body as plain text, one fact per line.
    pub fn body(&self) -> String {
        format!("{}\n{}", self.status, self.detail)
    }
}

/// How much of an agent's words a note carries: a notification is a
/// glance, and the session holds the rest.
const WORDS: usize = 200;

/// An agent's words for one line of a note: on one line, cut to size.
pub fn shorten(words: &str) -> String {
    let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= WORDS {
        return line;
    }
    let mut cut: String = line.chars().take(WORDS).collect();
    cut.push('…');
    cut
}

#[cfg(target_os = "linux")]
pub use linux::Desktop;
#[cfg(windows)]
pub use windows::Desktop;

#[cfg(not(any(target_os = "linux", windows)))]
use super::table::Key;

/// Elsewhere — macOS — none: `Shell` falls back to the Kit's notifications
/// when this is `None`.
#[cfg(not(any(target_os = "linux", windows)))]
pub struct Desktop;

#[cfg(not(any(target_os = "linux", windows)))]
impl Desktop {
    pub fn connect(_clicked: impl Fn(Key) + Send + 'static, _cx: &gpui_kit::App) -> Option<Self> {
        None
    }
    pub fn show(&self, _session: Key, _note: Note, _cx: &gpui_kit::App) {}
    pub fn retract(&self, _session: Key, _cx: &gpui_kit::App) {}
}

/// The shell's own toast through GPUI, which on Windows can take one back
/// (`Hide`) — tagged with the session, so a newer note replaces its older
/// one and a seen or ended session takes it away, as on Linux. A note the
/// Kit pushes stays until it times out, and a toast left on screen is what
/// the shell gives the front to when a window goes (seen on the stand).
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod windows {
    use super::{super::table::Key, Note};

    pub struct Desktop;

    impl Desktop {
        pub fn connect(clicked: impl Fn(Key) + Send + 'static, cx: &gpui_kit::App) -> Option<Self> {
            cx.on_system_notification_response(move |response, _| {
                if let Some(session) = session_of_tag(&response.tag) {
                    clicked(session);
                }
            });
            Some(Desktop)
        }

        pub fn show(&self, session: Key, note: Note, cx: &gpui_kit::App) {
            cx.show_system_notification(gpui_kit::SystemNotification {
                tag: note_tag(session).into(),
                title: note.title.clone().into(),
                body: note.body().into(),
                actions: Vec::new(),
            });
        }

        pub fn retract(&self, session: Key, cx: &gpui_kit::App) {
            cx.dismiss_system_notification(&note_tag(session));
        }
    }

    /// A session's note: its tag, and the session back from it when the
    /// note is clicked.
    fn note_tag(session: Key) -> String {
        format!("session-{}-{}", session.host, session.id)
    }

    fn session_of_tag(tag: &str) -> Option<Key> {
        let (host, id) = tag.strip_prefix("session-")?.split_once('-')?;
        Some(Key::new(host.parse().ok()?, id.parse().ok()?))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_note_s_tag_names_its_session_back() {
            let session = Key::new(3, 4_503_599_627_370_495);
            assert_eq!(session_of_tag(&note_tag(session)), Some(session));
            assert_eq!(session_of_tag("session-x-1"), None);
            assert_eq!(session_of_tag("other"), None);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        collections::HashMap,
        sync::{Arc, mpsc},
    };

    use parking_lot::Mutex;

    use super::super::table::Key;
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
        Show(Key, Note),
        Retract(Key),
    }

    /// The server's id of each session's note on screen. Both threads need
    /// it: the sender to replace and close, the listener to name the
    /// session a click was on.
    #[derive(Default)]
    struct Shown(HashMap<Key, u32>);

    impl Shown {
        fn session_of(&self, id: u32) -> Option<Key> {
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
        pub fn connect(clicked: impl Fn(Key) + Send + 'static, _cx: &gpui_kit::App) -> Option<Self> {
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

        pub fn show(&self, session: Key, note: Note, _cx: &gpui_kit::App) {
            let _ = self.commands.send(Command::Show(session, note));
        }

        pub fn retract(&self, session: Key, _cx: &gpui_kit::App) {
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
                    let replaces = shown.lock().0.get(&session).copied();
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
                            shown.lock().0.insert(session, id);
                        }
                        Err(error) => tracing::warn!(?session, "notification not shown: {error}"),
                    }
                }
                Command::Retract(session) => {
                    let id = shown.lock().0.remove(&session);
                    if let Some(id) = id
                        && let Err(error) = server.call::<_, _, ()>("CloseNotification", &(id,))
                    {
                        tracing::debug!(?session, "notification not closed: {error}");
                    }
                }
            }
        }
    }

    /// Clicks, and notes the person or the server closed: a closed note is
    /// not replaced but shown anew, as its id may be given out again. One
    /// stream for both, in the order sent — a click is followed by the note
    /// closing, and read apart the close could win and lose the click.
    fn listen(connection: Connection, shown: Arc<Mutex<Shown>>, clicked: impl Fn(Key)) {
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
            let mut shown = shown.lock();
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
