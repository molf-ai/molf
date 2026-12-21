//! Agent notifications on the desktop, one per session: the
//! freedesktop server on Linux, GPUI's system notifications on Windows and
//! macOS — the shell's toasts, `UNUserNotificationCenter`.
//!
//! On Linux they go to `org.freedesktop.Notifications` from here rather than
//! through GPUI's system notifications: those carry a title and a body and
//! nothing else — no icon, no desktop entry — and cannot take one back
//! (`dismiss` is a no-op there). A session that waits, then finishes, would
//! leave two notes behind, and both would stay after the person has looked.
//! Here a session's newer note replaces its older one, and a note goes once
//! the session has been seen or has ended.

/// What a note says: the session as the list names it, and what happened.
/// The name leads because it is what tells one note from the next;
/// anything more — the folder, the agent's words — is read once and
/// skipped ever after.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub title: String,
    /// The event in the catalogue's words; a program's own words for its
    /// notice.
    pub body: String,
    /// Shown without the desktop's sound (`agent.sound`).
    pub quiet: bool,
}

/// How much of a program's words a note carries: a notification is a
/// glance, and the session holds the rest.
const WORDS: usize = 200;

/// A program's words for one line of a note: on one line, cut to size.
pub fn shorten(words: &str) -> String {
    let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= WORDS {
        return line;
    }
    let mut cut: String = line.chars().take(WORDS).collect();
    cut.push('…');
    cut
}

// The tests show notes through GPUI's on every platform: the test platform
// records them, and a session bus is not the tests' to talk to.
#[cfg(all(target_os = "linux", not(test)))]
pub use linux::Desktop;
#[cfg(any(windows, target_os = "macos", test))]
pub use system::Desktop;
#[cfg(target_os = "macos")]
pub use system::allowed;

/// The system's own notifications through GPUI, which can take one back —
/// `Hide` of the toast on Windows, the delivered request on macOS — tagged
/// with the session, so a newer note replaces its older one and a seen or
/// ended session takes it away, as on Linux. A note the Kit pushes
/// (`in_app_and_system`) did neither: on macOS it came twice, a toast and
/// the system's, and stayed; on Windows a toast left on screen is what the
/// shell gives the front to when a window goes (seen on the stand).
///
/// No delegate of molf's on macOS: the notification center has one, GPUI's,
/// and a second would take the clicks from it.
#[cfg(any(windows, target_os = "macos", test))]
mod system {
    use super::{super::table::Key, Note};

    pub struct Desktop;

    impl Desktop {
        /// `None` where the system would show nothing: on macOS outside a
        /// bundle (`cargo run`), where GPUI turns its notifications off.
        /// Not under test: the test binary is no bundle either, and the
        /// test platform records the notes all the same.
        pub fn connect(clicked: impl Fn(Key) + Send + 'static, cx: &gpui_kit::App) -> Option<Self> {
            #[cfg(all(target_os = "macos", not(test)))]
            objc2_foundation::NSBundle::mainBundle().bundleIdentifier()?;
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
                body: note.body.clone().into(),
                actions: Vec::new(),
                sound: !note.quiet,
            });
        }

        pub fn retract(&self, session: Key, cx: &gpui_kit::App) {
            cx.dismiss_system_notification(&note_tag(session)).detach();
        }
    }

    /// Whether macOS lets molf notify: `false` once the person said no, in
    /// the prompt or in System Settings. Posting says nothing either way —
    /// a turned-off notification is accepted and never shown (orca met the
    /// same). Reading the settings needs no delegate, so GPUI's stays.
    #[cfg(target_os = "macos")]
    pub fn allowed(answer: impl FnOnce(bool) + Send + 'static) {
        use objc2_user_notifications::{UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter};
        let answer = parking_lot::Mutex::new(Some(answer));
        let block = block2::RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
            // SAFETY: the center hands a valid settings object for the
            // duration of the call.
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            if let Some(answer) = answer.lock().take() {
                answer(status != UNAuthorizationStatus::Denied);
            }
        });
        UNUserNotificationCenter::currentNotificationCenter().getNotificationSettingsWithCompletionHandler(&block);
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
#[cfg_attr(test, allow(dead_code))]
mod linux {
    use std::{collections::HashMap, future::Future};

    use futures::{
        StreamExt as _,
        channel::mpsc::{self, UnboundedReceiver, UnboundedSender},
    };
    use gpui_kit::AppContext as _;
    use zbus::{Connection, MatchRule, MessageStream, Proxy, Variant, message::Message};

    use super::{super::table::Key, Note};
    use crate::t;

    const DESTINATION: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    /// The name the installed icon and `.desktop` file go by (`nix/package.nix`).
    const APP: &str = "molf";
    /// The action a click on the note itself invokes.
    const DEFAULT_ACTION: &str = "default";

    enum Command {
        Show(Key, Note),
        Retract(Key),
    }

    /// The desktop's notification server, spoken to from a task of its own:
    /// a call is a round trip to another process, which may be slow or gone,
    /// and the window must not wait on it. The task ends with this handle.
    pub struct Desktop {
        commands: UnboundedSender<Command>,
    }

    impl Desktop {
        /// Without a session bus the notes go nowhere: the dot in the list
        /// and on the tab is still there.
        pub fn connect(clicked: impl Fn(Key) + Send + 'static, cx: &gpui_kit::App) -> Option<Self> {
            let (desktop, serving) = Self::over(Connection::session(), clicked);
            cx.background_spawn(async move {
                if let Err(error) = serving.await {
                    tracing::warn!("notifications: {error}");
                }
            })
            .detach();
            Some(desktop)
        }

        /// The handle, and the task that carries out what it is told.
        fn over(
            bus: impl Future<Output = zbus::Result<Connection>>,
            clicked: impl Fn(Key),
        ) -> (Self, impl Future<Output = zbus::Result<()>>) {
            let (commands, received) = mpsc::unbounded();
            (Desktop { commands }, async move { serve(bus.await?, received, clicked).await })
        }

        pub fn show(&self, session: Key, note: Note, _cx: &gpui_kit::App) {
            let _ = self.commands.unbounded_send(Command::Show(session, note));
        }

        pub fn retract(&self, session: Key, _cx: &gpui_kit::App) {
            let _ = self.commands.unbounded_send(Command::Retract(session));
        }
    }

    async fn serve(
        connection: Connection,
        mut commands: UnboundedReceiver<Command>,
        clicked: impl Fn(Key),
    ) -> zbus::Result<()> {
        // Clicks, and notes the person or the server closed. One stream for
        // both, in the order sent — a click is followed by the note closing,
        // and read apart the close could win and lose the click.
        let rule =
            MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(DESTINATION).path(PATH).build()?;
        let mut signals = MessageStream::for_match_rule(rule, &connection, None).await?.fuse();
        let server = Proxy::new(&connection, DESTINATION, PATH, DESTINATION).await?;
        // A server that reads the body as markup would take a `<` in a
        // folder's name for a tag. Asked once; a server that comes later is
        // assumed to be alike.
        let markup = server
            .call::<_, _, Vec<String>>("GetCapabilities", &())
            .await
            .is_ok_and(|caps| caps.iter().any(|cap| cap == "body-markup"));
        let mut notes = Notes { server, markup, shown: HashMap::new() };
        loop {
            futures::select! {
                command = commands.next() => match command {
                    Some(Command::Show(session, note)) => notes.show(session, note).await,
                    Some(Command::Retract(session)) => notes.retract(session).await,
                    None => return Ok(()),
                },
                signal = signals.select_next_some() => {
                    if let Some(session) = signal.ok().and_then(|signal| notes.heard(&signal)) {
                        clicked(session);
                    }
                }
            }
        }
    }

    struct Notes<'a> {
        server: Proxy<'a>,
        markup: bool,
        /// The server's id of each session's note on screen: to replace and
        /// close it, and to name the session a click was on.
        shown: HashMap<Key, u32>,
    }

    impl Notes<'_> {
        async fn show(&mut self, session: Key, note: Note) {
            let body = if self.markup { escape(&note.body) } else { note.body };
            // A server plays nothing without a sound named — GNOME Shell,
            // mako and dunst alike — so a note that sounds names the theme's
            // one for a message that wants an answer (the freedesktop sound
            // naming spec).
            let sound = if note.quiet {
                ("suppress-sound", Variant::from(true))
            } else {
                ("sound-name", Variant::from("message-new-instant"))
            };
            let hints = HashMap::from([("desktop-entry", Variant::from(APP)), sound]);
            let show = t!("notify-show");
            let actions = [DEFAULT_ACTION, show.as_str()];
            let replaces = self.shown.get(&session).copied().unwrap_or(0);
            let args = (APP, replaces, APP, note.title.as_str(), body.as_str(), &actions[..], hints, -1i32);
            match self.server.call::<_, _, u32>("Notify", &args).await {
                Ok(id) => {
                    self.shown.insert(session, id);
                }
                Err(error) => tracing::warn!(?session, "notification not shown: {error}"),
            }
        }

        async fn retract(&mut self, session: Key) {
            if let Some(id) = self.shown.remove(&session)
                && let Err(error) = self.server.call::<_, _, ()>("CloseNotification", &(id,)).await
            {
                tracing::debug!(?session, "notification not closed: {error}");
            }
        }

        /// The session a signal says was clicked. A closed note is not
        /// replaced but shown anew, as its id may be given out again.
        /// Signals are broadcast: only ids held here are this process's.
        fn heard(&mut self, signal: &Message) -> Option<Key> {
            let (header, body) = (signal.header(), signal.body());
            match header.member()?.as_str() {
                "ActionInvoked" => {
                    let (id, action) = body.deserialize::<(u32, String)>().ok()?;
                    let session = self.shown.iter().find(|(_, shown)| **shown == id).map(|(session, _)| *session);
                    session.filter(|_| action == DEFAULT_ACTION)
                }
                "NotificationClosed" => {
                    let (id, _reason) = body.deserialize::<(u32, u32)>().ok()?;
                    self.shown.retain(|_, shown| *shown != id);
                    None
                }
                _ => None,
            }
        }
    }

    /// The body markup's reserved characters, as the specification lists them.
    fn escape(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    #[cfg(test)]
    mod tests {
        use std::{
            io::{BufRead as _, BufReader},
            process::{self, Child, Stdio},
            sync::Arc,
            time::{Duration, Instant},
        };

        use parking_lot::Mutex;
        use zbus::connection::Builder;

        use super::*;

        #[test]
        fn markup_characters_in_a_body_are_text() {
            assert_eq!(escape("~/a<b>&c"), "~/a&lt;b&gt;&amp;c");
        }

        /// A notification server of the test's own, on a bus of its own:
        /// what it was asked, and the ids it gave.
        #[derive(Default)]
        struct Server {
            calls: Arc<Mutex<Vec<String>>>,
            next: u32,
        }

        #[zbus::interface(name = "org.freedesktop.Notifications")]
        impl Server {
            fn get_capabilities(&self) -> Vec<String> {
                vec!["body".into(), "actions".into()]
            }

            #[allow(clippy::too_many_arguments)]
            fn notify(
                &mut self,
                _app: String,
                replaces: u32,
                _icon: String,
                summary: String,
                body: String,
                _actions: Vec<String>,
                hints: HashMap<String, zbus::OwnedVariant>,
                _timeout: i32,
            ) -> u32 {
                let id = if replaces == 0 {
                    self.next += 1;
                    self.next
                } else {
                    replaces
                };
                let quiet = hints.contains_key("suppress-sound");
                self.calls.lock().push(format!("notify {id} {summary}: {body} quiet={quiet}"));
                id
            }

            fn close_notification(&self, id: u32) {
                self.calls.lock().push(format!("close {id}"));
            }
        }

        struct Bus(Child);

        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        fn until(what: impl Fn() -> bool) -> bool {
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                if what() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        }

        fn note(body: &str, quiet: bool) -> Note {
            Note { title: "build".into(), body: body.into(), quiet }
        }

        /// A session's note replaces its older one, goes when taken
        /// back, says whether it sounds, and a click names the session.
        #[test]
        fn a_note_is_replaced_closed_and_clicked_through_on_the_bus() {
            let mut daemon = process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("dbus-daemon from the dev shell");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
            let _bus = Bus(daemon);
            let address = address.trim();

            let server = Server::default();
            let calls = server.calls.clone();
            let serving = Builder::address(address).name(DESTINATION).serve_at(PATH, server).build();
            let served = zbus::block_on(serving).unwrap();
            let clicks = Arc::new(Mutex::new(Vec::new()));
            let (desktop, serving) = {
                let clicks = clicks.clone();
                Desktop::over(Builder::address(address).build(), move |session| clicks.lock().push(session))
            };
            let task = std::thread::spawn(move || zbus::block_on(serving));
            let session = Key::new(0, 7);
            let said = |n: usize| until(|| calls.lock().len() >= n);

            desktop.commands.unbounded_send(Command::Show(session, note("Waiting for you", false))).unwrap();
            assert!(said(1));
            desktop.commands.unbounded_send(Command::Show(session, note("Finished its turn", true))).unwrap();
            assert!(said(2));
            assert_eq!(
                calls.lock()[..],
                ["notify 1 build: Waiting for you quiet=false", "notify 1 build: Finished its turn quiet=true",],
                "the newer replaces the older"
            );

            let click = (1u32, DEFAULT_ACTION);
            zbus::block_on(served.emit_signal(None::<()>, PATH, DESTINATION, "ActionInvoked", &click)).unwrap();
            assert!(until(|| clicks.lock()[..] == [session]), "the click names the session");

            desktop.commands.unbounded_send(Command::Retract(session)).unwrap();
            assert!(said(3));
            assert_eq!(calls.lock()[2], "close 1");

            drop(desktop);
            task.join().unwrap().expect("ends with its handle");
        }
    }
}
