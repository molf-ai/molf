//! The sessions, and the one place that turns an engine into a picture.
//!
//! The engine is here and only here. A client holds a copy of the picture and
//! never a parser, which is the whole point: two parsers on two machines have
//! to agree byte for byte, and they only do while they are the same build. The
//! screen is computed once per session per tick no matter how many clients are
//! watching, because walking the cells is the expensive part and doing it per
//! viewer is how a daemon ends up slower than the terminal it serves.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

use molf_proto::{Screen, ScrollTo, Scrollbar, SessionId, SessionInfo, Span, Update};
use serde_json::Value;
use molf_session::{Event, Launch, Session};

pub struct Entry {
    pub session: Arc<Session>,
    pub name: Mutex<String>,
    /// Set by the pty reader thread, cleared by the pump. The engine already
    /// knows what is dirty; this only says "worth asking".
    pub dirty: AtomicBool,
    /// The last picture the pump produced, and its number. Clients compare
    /// their own number against this one instead of polling the engine.
    screen: Mutex<Arc<Screen>>,
    generation: AtomicU64,
    exited: Mutex<Option<i32>>,
}

impl Entry {
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn set_colors(&self, fg: u32, bg: u32) {
        self.session.set_colors(to_rgb(fg), to_rgb(bg));
        self.dirty.store(true, Ordering::Release);
    }

    /// Moves the viewport and marks the session for the next pump: the picture
    /// changed although the program printed nothing.
    pub fn scroll(&self, to: ScrollTo) {
        let scroll = match to {
            ScrollTo::Top => molf_session::Scroll::Top,
            ScrollTo::Bottom => molf_session::Scroll::Bottom,
            ScrollTo::By { rows } => molf_session::Scroll::By(rows),
            ScrollTo::Row { row } => molf_session::Scroll::Row(row),
            ScrollTo::Unknown => return,
        };
        self.session.scroll(scroll);
        self.dirty.store(true, Ordering::Release);
    }

    pub fn screen(&self) -> Arc<Screen> {
        self.screen.lock().unwrap().clone()
    }

    pub fn info(&self) -> SessionInfo {
        let meta = self.session.meta();
        let (cols, rows) = self.session.size();
        SessionInfo {
            id: SessionId(self.session.id.0),
            name: self.name.lock().unwrap().clone(),
            cwd: self.session.cwd().to_string_lossy().into_owned(),
            title: meta.title,
            cols,
            rows,
            alive: self.session.is_alive(),
            foreground: self.session.foreground().as_ref().map(|f| f.comm.clone()),
            // What the kernel says the foreground process's folder is. The
            // only source of a session's folder when the shell has no OSC 7
            // integration, and it lives on this side because `/proc` does.
            foreground_cwd: self
                .session
                .foreground()
                .and_then(|f| f.cwd)
                .map(|p| p.to_string_lossy().into_owned()),
            scrollback: scrollbar(self.session.scrollbar()),
            bytes: meta.bytes,
        }
    }
}

/// Events that happened, kept as a numbered log rather than pushed at
/// connections. A client that reconnects picks up from the number it had, and
/// a slow client cannot stall a pty reader thread by not draining a queue.
#[derive(Default)]
struct EventLog {
    next: u64,
    entries: Vec<(u64, Update)>,
}

impl EventLog {
    fn push(&mut self, update: Update) {
        self.next += 1;
        self.entries.push((self.next, update));
        // A spike-sized bound: nobody needs the history of titles.
        if self.entries.len() > 512 {
            self.entries.drain(..256);
        }
    }

    fn since(&self, cursor: u64) -> (u64, Vec<Update>) {
        let out: Vec<Update> =
            self.entries.iter().filter(|(n, _)| *n > cursor).map(|(_, u)| u.clone()).collect();
        (self.next, out)
    }
}

pub struct Registry {
    entries: Mutex<HashMap<SessionId, Arc<Entry>>>,
    events: Mutex<EventLog>,
    next_id: AtomicU64,
    pub started: Instant,
    /// The shim and the hook socket. Installed once, here, because the pty is
    /// here: a window on another machine cannot put a shim into this PATH.
    pub agent: Option<crate::agent::Setup>,
    /// The daemon exists to keep sessions alive. With no sessions and nobody
    /// watching it has nothing to be, so it leaves — but only after somebody
    /// has been here, or a daemon spawned a moment before its first client
    /// would race itself to death.
    pub clients: AtomicU64,
    pub ever_had_client: AtomicBool,
}

impl Registry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            events: Mutex::new(EventLog::default()),
            next_id: AtomicU64::new(1),
            started: Instant::now(),
            agent: None,
            clients: AtomicU64::new(0),
            ever_had_client: AtomicBool::new(false),
        })
    }

    pub fn spawn(
        self: &Arc<Self>,
        cwd: PathBuf,
        program: Option<String>,
        args: Vec<String>,
        cols: u16,
        rows: u16,
        name: Option<String>,
        scrollback: Option<u32>,
        colors: Option<(u32, u32)>,
    ) -> std::io::Result<Arc<Entry>> {
        let id = molf_session::SessionId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let mut launch = Launch::shell(cwd);
        if let Some(program) = program {
            launch.program = program;
        }
        launch.args = args;
        launch.cols = cols;
        launch.rows = rows;
        if let Some(lines) = scrollback {
            launch.scrollback = lines as usize;
        }
        launch.colors = colors.map(|(fg, bg)| (to_rgb(fg), to_rgb(bg)));
        // The agent's own hooks reach us through a socket on this machine.
        // Nothing of the user's is edited: `--settings` carries the hooks for
        // one run (D17).
        if let Some(setup) = &self.agent {
            let path = std::env::var("PATH").unwrap_or_default();
            launch.env.push(("PATH".into(), format!("{}:{path}", setup.shim_dir.display())));
            launch.env.push(("MOLF_SOCKET".into(), setup.socket.to_string_lossy().into_owned()));
            launch.env.push(("MOLF_HOOKS".into(), setup.hooks_file.to_string_lossy().into_owned()));
        }

        let registry = Arc::downgrade(self);
        let listener: molf_session::Listener = Arc::new(move |id, event| {
            let Some(registry) = registry.upgrade() else { return };
            registry.on_event(SessionId(id.0), event);
        });

        let session = Arc::new(Session::spawn(id, launch, listener)?);
        let entry = Arc::new(Entry {
            session,
            name: Mutex::new(name.unwrap_or_default()),
            dirty: AtomicBool::new(true),
            screen: Mutex::new(Arc::new(Screen::default())),
            generation: AtomicU64::new(0),
            exited: Mutex::new(None),
        });
        let id = SessionId(id.0);
        self.entries.lock().unwrap().insert(id, entry.clone());
        self.events.lock().unwrap().push(Update::SessionAdded { session: entry.info() });
        Ok(entry)
    }

    fn on_event(&self, id: SessionId, event: Event) {
        let entries = self.entries.lock().unwrap();
        let Some(entry) = entries.get(&id).cloned() else { return };
        drop(entries);
        match event {
            Event::Output => {
                entry.dirty.store(true, Ordering::Release);
            }
            Event::Title(title) => {
                self.events.lock().unwrap().push(Update::Meta(molf_proto::SessionMeta {
                    session: id,
                    title: Some(title),
                    cwd: None,
                    bell: false,
                }));
            }
            Event::Pwd(pwd) => {
                self.events.lock().unwrap().push(Update::Meta(molf_proto::SessionMeta {
                    session: id,
                    title: None,
                    cwd: pwd.map(|p| p.to_string_lossy().into_owned()),
                    bell: false,
                }));
            }
            Event::Bell => {
                self.events.lock().unwrap().push(Update::Meta(molf_proto::SessionMeta {
                    session: id,
                    title: None,
                    cwd: None,
                    bell: true,
                }));
            }
            Event::Exited(code) => {
                *entry.exited.lock().unwrap() = Some(code);
                entry.dirty.store(true, Ordering::Release);
                self.events.lock().unwrap().push(Update::SessionExited { session: id, code });
            }
            Event::Notification { .. } => {}
        }
    }

    pub fn get(&self, id: SessionId) -> Option<Arc<Entry>> {
        self.entries.lock().unwrap().get(&id).cloned()
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        let mut out: Vec<SessionInfo> =
            self.entries.lock().unwrap().values().map(|e| e.info()).collect();
        out.sort_by_key(|s| s.id.0);
        out
    }

    pub fn count(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    pub fn kill(&self, id: SessionId) -> bool {
        let entry = self.entries.lock().unwrap().remove(&id);
        match entry {
            Some(entry) => {
                entry.session.kill();
                self.events.lock().unwrap().push(Update::SessionExited { session: id, code: -1 });
                true
            }
            None => false,
        }
    }

    /// One hook line from an agent, on its way to every watching client.
    pub fn agent_event(&self, session: u64, event: String, payload: Value) {
        self.events.lock().unwrap().push(Update::Agent {
            session: SessionId(session),
            event,
            payload,
        });
    }

    pub fn events_since(&self, cursor: u64) -> (u64, Vec<Update>) {
        self.events.lock().unwrap().since(cursor)
    }

    pub fn event_cursor(&self) -> u64 {
        self.events.lock().unwrap().next
    }

    /// One pass over the sessions that changed. Called on a timer by the
    /// daemon's own thread, never by a connection: the cost of walking the
    /// cells belongs to the session, not to the number of people watching it.
    pub fn pump(&self) {
        let entries: Vec<Arc<Entry>> = self.entries.lock().unwrap().values().cloned().collect();
        for entry in entries {
            if !entry.dirty.swap(false, Ordering::AcqRel) {
                continue;
            }
            let frame = entry.session.frame();
            let screen = to_screen(&frame, entry.session.scrollbar());
            *entry.screen.lock().unwrap() = Arc::new(screen);
            entry.generation.fetch_add(1, Ordering::AcqRel);
        }
    }
}

fn to_rgb(value: u32) -> molf_session::Rgb {
    molf_session::Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

fn rgb(colour: molf_session::Rgb) -> u32 {
    ((colour.r as u32) << 16) | ((colour.g as u32) << 8) | colour.b as u32
}

pub fn scrollbar(bar: molf_session::Scrollbar) -> Scrollbar {
    Scrollbar { total: bar.total, offset: bar.offset, len: bar.len }
}

pub fn to_screen(frame: &molf_session::Frame, bar: molf_session::Scrollbar) -> Screen {
    Screen {
        rows: frame
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|span| {
                        Span(span.text.clone(), span.fg.map(rgb), span.bg.map(rgb))
                    })
                    .collect()
            })
            .collect(),
        cursor: frame.cursor,
        fg: rgb(frame.fg),
        bg: rgb(frame.bg),
        scrollback: scrollbar(bar),
    }
}
