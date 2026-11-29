//! What travels in each direction.
//!
//! What the window sends is internally tagged. A field this side does not
//! know is ignored; a field it requires and does not get is a decode error,
//! as is a kind it has never heard of: window and daemon are one build (D99),
//! so a kind either side does not know is a broken peer, not a newer one,
//! and the frame that carries it ends the connection (PR1). No enum here has
//! an `Unknown` arm.
//!
//! The envelopes of what the daemon sends — `ServerMessage`, `CallResult`,
//! `Update` — are adjacently tagged, the kind under its tag and the body
//! under `body`. Internally tagged, every screen would be decoded twice:
//! serde cannot know the tag comes first and buffers the whole message
//! before it reads it, which makes decoding a 120×40 screen three times
//! slower (D113).

use serde::{Deserialize, Serialize};

use crate::{
    condition::Condition,
    error::CallError,
    input::Input,
    net::{DeviceInfo, ExtraKey, PairingClosedReason},
    path::WirePath,
    screen::{CellPixels, ScreenDelta},
    session::{SessionId, SessionInfo, SessionMeta},
    settings::{DaemonSettingsState, NetStatus, SettingEdit},
};

// ---------------------------------------------------------------- how a message travels

/// How a message travels once it is said (D360): the one thing the sender
/// of a connection reads off it (`send::Sender`). Declared here, beside the
/// messages, and by a `match` with no catch-all — a new message does not
/// compile until it has said which it is, and no sender has a list of its
/// own to forget it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// Ahead of everything that waits. For what the other side paces
    /// itself by and whose place among the rest means nothing: late, it
    /// holds up the other direction.
    Now,
    /// In the order said — which the other side may rely on: a key typed
    /// after a call lands after it, an answer comes among the updates
    /// where the daemon put it (D93).
    Ordered,
    /// After everything else, and only as much unanswered as the link
    /// carries in a moment (`pace`): a piece of `stream`, which the other
    /// side answers as call `id`, and which puts `bytes` on the link —
    /// its own, when it carries them, or its answer's, when it asks for
    /// them (D363): the pace counts what an answer waited behind, whichever
    /// way it went. Anything said after it may arrive before it.
    Bulk { stream: Stream, id: u32, bytes: usize },
}

/// What a piece of bulk is a piece of: all that is still unsent of it can
/// be dropped together ([`Wire::voids`]). Two kinds, numbered apart — an
/// upload by the daemon's count of uploads, a picture by the engine's
/// stamp — so the kind is part of the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stream {
    /// A file or a recording on its way to the daemon (`Call::FileChunk`).
    Upload(u64),
    /// A picture on its way from it (`Call::ImageChunk`).
    Image(u64),
}

/// A message a connection sends.
pub trait Wire: Serialize {
    fn lane(&self) -> Lane;
    /// The stream whose pieces not yet sent are not to be: this message
    /// ends it.
    fn voids(&self) -> Option<Stream> {
        None
    }
}

impl Wire for ClientMessage {
    fn lane(&self) -> Lane {
        match self {
            // The daemon sends no next screen until this is there (D144).
            ClientMessage::Ack { .. } => Lane::Now,
            ClientMessage::Hello(_) | ClientMessage::Typing { .. } | ClientMessage::Input { .. } => Lane::Ordered,
            ClientMessage::Request(request) => request.call.lane(request.id),
        }
    }

    fn voids(&self) -> Option<Stream> {
        match self {
            ClientMessage::Request(Request { call: Call::FileCancel { file }, .. }) => Some(Stream::Upload(*file)),
            ClientMessage::Request(Request { call: Call::ImageCancel { image, .. }, .. }) => {
                Some(Stream::Image(*image))
            }
            _ => None,
        }
    }
}

impl Call {
    /// A call's lane: its own piece of [`Wire::lane`], here so that the
    /// `match` stands beside the calls.
    fn lane(&self, id: u32) -> Lane {
        match self {
            Call::FileChunk { file, data, .. } => Lane::Bulk { stream: Stream::Upload(*file), id, bytes: data.len() },
            // The request is a few bytes; its answer is the piece.
            Call::ImageChunk { image, len, .. } => {
                Lane::Bulk { stream: Stream::Image(*image), id, bytes: *len as usize }
            }
            Call::ConnectionStats
            | Call::ListSessions
            | Call::Subscribe
            | Call::Spawn(_)
            | Call::Attach { .. }
            | Call::Detach { .. }
            | Call::Resize { .. }
            | Call::Rename { .. }
            | Call::Kill { .. }
            | Call::MarkSeen { .. }
            | Call::Active
            | Call::SetTheme(_)
            | Call::Scroll { .. }
            | Call::Search { .. }
            | Call::SearchClose { .. }
            | Call::ReadSelection { .. }
            | Call::RegisterGui
            | Call::OpenWindow { .. }
            | Call::WindowOpened { .. }
            | Call::RunningPrograms
            | Call::Desktop
            | Call::SubscribeDaemonSettings
            | Call::EditDaemonSettings { .. }
            | Call::NetStatus
            | Call::OpenPairing
            | Call::Pair { .. }
            | Call::ListDevices
            | Call::RevokeDevice { .. }
            | Call::AudioBegin { .. }
            | Call::Transcribe { .. }
            | Call::FileBegin { .. }
            | Call::FileEnd { .. }
            | Call::FileCancel { .. }
            | Call::ImageBegin { .. }
            | Call::ImageCancel { .. } => Lane::Ordered,
        }
    }
}

impl Wire for ServerMessage {
    fn lane(&self) -> Lane {
        match self {
            // A screen too: it comes after the answer that began it and
            // before the one that speaks of it (PR3), and only one is ever
            // on its way to a showing (D144). The daemon paces nothing
            // itself: the pieces of a picture are answers, and the client
            // asks for no more of them than the link carries (D363).
            ServerMessage::Hello(_) | ServerMessage::Reply(_) | ServerMessage::Update(_) => Lane::Ordered,
        }
    }
}

// ---------------------------------------------------------------- client → daemon

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello(ClientHello),
    /// A call that wants an answer. `id` comes back on the reply.
    Request(Request),
    /// Input for a session. Outside the request envelope on purpose (PR8): it
    /// is the most frequent message from this side and a reply per character
    /// would be a pending entry per character. Failure still has a voice —
    /// `Update::InputRejected` (PR12). The tuple sits in a field because an
    /// internally tagged enum cannot hold a sequence directly.
    Input {
        input: Input,
    },
    /// This screen of the session has arrived (MB8, D144). The daemon sends
    /// an attachment's next screen only after the last one is acknowledged,
    /// and then the newest: the pace is whatever the link carries, and
    /// nothing piles up in a socket buffer to arrive seconds late — VNC's
    /// request per update, mosh's acknowledged state. Sent on receipt, by
    /// the client library, before anybody draws.
    Ack {
        session: SessionId,
        generation: u64,
    },
    /// Who types on this connection (D361): a number the client made up
    /// once and says again on every connection it makes to this host. Its
    /// `Input`s are numbered in one row across those connections, and the
    /// daemon remembers, session by session, the last it took from this
    /// typist — so input sent again after a connection broke lands once,
    /// and the daemon says how far it got (`Update::InputTaken`). A client that says nothing here
    /// types as before: unnumbered to the daemon, nothing sent again.
    Typing {
        typist: u64,
    },
}

/// The version is not here: it rides in the WebSocket subprotocol, where a
/// peer that cannot speak it is refused before either side sends a message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientHello {
    /// Free-form, for logs: `molf-gui/0.1.0`, `molf-cli/0.1.0`.
    pub client: String,
    pub role: Role,
}

impl ClientHello {
    pub fn new(client: &str, role: Role) -> Self {
        Self { client: client.to_string(), role }
    }

    /// This machine's window that draws nothing: tests, the live layer,
    /// the command line's `pair`.
    pub fn window(client: &str) -> Self {
        Self::new(client, Role::Window { desktop: None })
    }
}

/// What a client is to the daemon, said once in its hello (D234). A role,
/// not a trust boundary: every client of the unix socket is trusted alike,
/// and the transport has the last word — whatever comes over TCP is a
/// paired phone or a guest that may only pair, whatever its hello says
/// (MB5, D206).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A window of this machine: it may take the seat (A4) and looks
    /// without touching while another window holds it (DM8). `desktop` is
    /// where it draws (D208): the values of [`DESKTOP_VARS`] it has, the
    /// ones it lacks left out; the daemon keeps the last a window sent and
    /// starts new sessions with them, as tmux's `update-environment` does.
    /// `None` from a client of this kind that draws nothing: the command
    /// line's `pair`, tests.
    Window { desktop: Option<Vec<(String, String)>> },
    /// A window on another machine, its connection carried by
    /// `molf-server proxy` over ssh (D206). It does not ask for the seat
    /// and is not an observer for want of it: it types and sizes like a
    /// phone (MB3).
    WindowAfar,
    /// Looks without keeping the daemon alive: the tray and the command
    /// line. A daemon with no pty and only watchers leaves as if nobody were
    /// there (DM3, TR3) — otherwise the icon that says "the daemon runs"
    /// would be the reason it runs.
    Watcher,
    /// The phone (MB5). Over the unix socket — nothing sends it there but a
    /// test — it is served as a window afar: never the seat's.
    Phone,
}

/// Where a window's desktop is (D208): what only the window knows for sure
/// — it draws on that display — and neither the login shell nor a terminal
/// the daemon was started from does. The sockets of the graphical login
/// (D215): `WAYLAND_DISPLAY` is a name inside `XDG_RUNTIME_DIR`, so one
/// without the other leaves Electron unable to start; the agent the desk
/// unlocked; the cursor the compositor hands its own children; and the
/// control socket of whichever compositor it is. No X11-only names
/// (`WINDOWID`, `I3SOCK`): the window draws on Wayland only.
pub const DESKTOP_VARS: &[&str] = &[
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "XCURSOR_THEME",
    "XCURSOR_SIZE",
    "NIRI_SOCKET",
    "SWAYSOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u32,
    pub call: Call,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum Call {
    /// Numeric counters for this connection only; no terminal content.
    ConnectionStats,
    // ---- sessions
    /// A one-off snapshot of the list. No events follow because of this call.
    ListSessions,
    /// The daemon's state and everything after it (PR11, D259): the reply is
    /// `DaemonState` as of one instant, and the sessions' changes and
    /// `StateChanged` reach this connection strictly after that instant.
    /// Nothing of that kind is sent to a connection that never subscribed.
    Subscribe,
    Spawn(Spawn),
    /// Subscribe to a session's screen. The reply is the full screen; deltas
    /// follow until `Detach`.
    Attach {
        session: SessionId,
        cols: u16,
        rows: u16,
        /// Slowest the client wants screen updates, in milliseconds (PR10).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interval_ms: Option<u32>,
        /// An observer looks and never touches: no resize, no scroll (DM10).
        /// What the CLI and the tests use.
        #[serde(default, skip_serializing_if = "is_false")]
        observer: bool,
        /// Rows of history the client wants beyond each edge of the viewport
        /// (`ScreenDelta::around`, T7): what it draws while its picture runs
        /// ahead of the daemon's viewport — by less than a row under a
        /// trackpad, by a fling's worth on a phone a network away.
        #[serde(default, skip_serializing_if = "is_zero")]
        overscan: u16,
        /// One cell of this showing in device pixels (D363): what a
        /// program is told when it asks, and what a picture is sized by.
        /// It goes where the size goes — to the pty of whoever typed
        /// last. `None` from a client that draws nothing: when it types,
        /// the session takes its grid and keeps the cell it has.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<CellPixels>,
    },
    Detach {
        session: SessionId,
    },
    /// A new size for the showing, the rows it now wants around its
    /// viewport (`Attach::overscan`): a taller window runs further ahead —
    /// and its cell (`Attach::cell`), which changes without the grid when
    /// the window moves to a display of another density.
    Resize {
        session: SessionId,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "is_zero")]
        overscan: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<CellPixels>,
    },
    /// `None` clears the person's name and lets the ladder pick again (P10).
    Rename {
        session: SessionId,
        #[serde(default)]
        name: Option<String>,
    },
    /// Ends the process and removes the session from the map.
    Kill {
        session: SessionId,
        /// Guards against killing a shell that replaced the one the person
        /// was looking at. Required: a Stop always comes from a row that
        /// shows a particular process.
        incarnation: u32,
        /// Only a shell waiting at its prompt ends. Anything else in the
        /// foreground is refused with `program_running`: closing a tab then
        /// hides it (D289), Stop asks the person (D302). Asked here and not
        /// beforehand, so that what was checked is what gets killed.
        #[serde(default, skip_serializing_if = "is_false")]
        if_idle: bool,
    },
    /// The person looked at this session (P36). Sent by the window, because
    /// only the window knows what is under focus.
    MarkSeen {
        session: SessionId,
    },
    /// The person is at this client now (D300): they typed, clicked, raised
    /// the window, opened the app. The daemon tells every client whether
    /// it is the one to notify (`Update::Presence`). Sent to every host the
    /// client reaches, at most every half minute.
    Active,
    /// This client's theme (T11): what a program in a session it types
    /// into is told when it asks for its colours. Nothing is drawn with it —
    /// every client draws with its own. Sent again when the theme changes;
    /// a connection that never sends one leaves the answers to others.
    SetTheme(crate::Theme),
    Scroll {
        session: SessionId,
        to: ScrollTo,
    },
    Search {
        session: SessionId,
        incarnation: u32,
        query: String,
        /// Echoed in the answer; the window drops answers to queries it has
        /// already replaced (T8).
        query_revision: u64,
        direction: SearchDirection,
    },
    /// Ends a search: the viewport goes back to the bottom.
    SearchClose {
        session: SessionId,
    },
    /// Text of a selection that may reach beyond the viewport (T6). Rows are
    /// absolute, in `Scrollbar` space; `history_revision` is what the window
    /// saw when the person selected.
    ReadSelection {
        session: SessionId,
        incarnation: u32,
        history_revision: u64,
        start: (u64, u16),
        end: (u64, u16),
    },
    // ---- the daemon itself
    /// Claims the one GUI seat (A4). Refused while another GUI holds it.
    RegisterGui,
    /// From anyone: asks the registered GUI to open a window. From nobody's
    /// GUI it is refused with `no_gui`, and the caller becomes the GUI.
    OpenWindow {
        request_id: String,
        #[serde(default)]
        cwd: Option<WirePath>,
        /// `molf --stop-all`, from the tray: ask in a window whether to stop
        /// all sessions, rather than open one (DM13–DM20).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stop_all: bool,
    },
    /// From the GUI: the window asked for by `request_id` exists.
    WindowOpened {
        request_id: String,
    },
    /// What Shut down daemon would end unasked (D302): how many sessions
    /// have more than a shell at its prompt in front, and one program's
    /// name. Only a question — the stop itself is asked of the daemon's
    /// master, never over this protocol (DM4, D319).
    RunningPrograms,
    /// From the tray: where a window it starts should draw (D321) — the
    /// desktop new sessions start on, as the daemon knows it.
    Desktop,
    // ---- the settings window (spec/settings.md C13); local clients only
    /// `daemon.json` as applied now; every change after it comes to this
    /// connection as `Update::DaemonSettings`.
    SubscribeDaemonSettings,
    /// Changes of `daemon.json`, written by the daemon — its one writer —
    /// through the syntax tree, the person's comments kept. All or none.
    EditDaemonSettings {
        edits: Vec<SettingEdit>,
    },
    /// What the network side listens on now, and who is connected.
    NetStatus,
    // ---- the phone (spec/mobile.md, MB4)
    /// Opens the pairing window for five minutes: the answer is the link
    /// the QR shows. A second one replaces the first, whose secret is then
    /// dead. Local clients only; refused with `net_disabled` while the
    /// network is off in daemon.json.
    OpenPairing,
    /// The one call an unknown certificate may make, and only while the
    /// window is open: the secret from the QR and the phone's own name.
    /// Right, the certificate is written down as a device; wrong, the
    /// window closes and so does the connection.
    Pair {
        secret: String,
        name: String,
    },
    ListDevices,
    /// Forgets the device and ends its live connections at once.
    RevokeDevice {
        fingerprint: String,
    },
    // ---- speech
    /// A recording on its way to `Transcribe`: a WAV — 16 kHz, mono,
    /// 16-bit — `size` bytes long, kept by the daemon in memory. The answer
    /// is `AudioBegun`; its bytes follow as `FileChunk`s under that number,
    /// and `FileCancel` drops it. In pieces, not in the call that asks for
    /// the text (D359): a minute of speech is megabytes, and one message
    /// that long lets nothing else through until all of it has gone.
    AudioBegin {
        size: u64,
    },
    /// Audio into text by the daemon's speech service (V6): the recording
    /// `audio`, all of whose bytes have come, and the answer is `Text`. The
    /// daemon holds the provider and its key, so any client can ask; where
    /// the text goes is the caller's business. The recording is gone with
    /// the call, whatever the answer.
    Transcribe {
        audio: u64,
    },
    // ---- files sent into a session (D315)
    /// A file for an agent on this machine: the daemon keeps it in its
    /// files folder, and the answer is `FileBegun` — the upload's number and
    /// the path the file will have. The caller pastes the path itself, once
    /// `FileEnd` is answered: the daemon ties the file to no session, and an
    /// agent in another one may read it too. `name` is the file's own; the
    /// daemon makes it safe and unique. Every host takes files: whoever may
    /// send one may type into a terminal there already (D339).
    FileBegin {
        name: String,
        size: u64,
    },
    /// The next piece, at `offset`, which must be where the last one ended
    /// — of a file, or of a recording (`AudioBegin`). Each is answered, and
    /// the answers are what a sender paces itself by: it keeps unanswered
    /// only what the link carries in a moment, so a keystroke on the same
    /// connection does not wait behind megabytes (D359).
    FileChunk {
        file: u64,
        offset: u64,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// All of it is there: the file takes its name. Refused when fewer bytes
    /// came than `FileBegin` said.
    FileEnd {
        file: u64,
    },
    /// The person stopped it: what came is deleted. So is whatever an
    /// upload left when its connection ended.
    FileCancel {
        file: u64,
    },
    // ---- pictures in a terminal (D363)
    /// The pixels of a picture a screen named (`Placement::image`), which
    /// this client does not hold: the answer is `ImageBegun` — what it is
    /// and how many bytes — or `ImageGone`. The bytes follow as answers to
    /// `ImageChunk`. The daemon keeps no account of what a client holds:
    /// one that reconnected, or dropped a picture to make room, asks
    /// again, and is answered the same.
    ImageBegin {
        session: SessionId,
        image: u64,
    },
    /// `len` bytes of the picture from `offset` — as many as `ImageBegun`
    /// said there are beyond it, never more. The answer is `ImageChunk`
    /// with exactly those, or `ImageGone` when the picture went meanwhile:
    /// then the client waits for the next set of placements, which no
    /// longer names it.
    ImageChunk {
        session: SessionId,
        image: u64,
        offset: u64,
        len: u32,
    },
    /// This client no longer wants the picture it began: no screen it
    /// shows names it any more. Its requests for pieces that have not gone
    /// are dropped where they wait, and the daemon lets go of what it was
    /// doing for this client alone — a picture queued to be made into PNG
    /// that nobody else waits for is not made. A fast scroll past hundreds
    /// of thumbnails would otherwise be encoded in the order scrolled,
    /// ahead of the ones stopped at. Calls of it still unanswered are
    /// answered with a failure.
    ImageCancel {
        session: SessionId,
        image: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum ScrollTo {
    Top,
    Bottom,
    /// Rows, negative for up.
    By {
        rows: i32,
    },
    /// Absolute row from the top of the history, in `Scrollbar` space.
    Row {
        row: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchDirection {
    /// Towards older output. What a first search and `FindPrevious` do.
    Backward,
    Forward,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spawn {
    /// Resolved by the caller; the daemon never falls back to home (DM11).
    pub cwd: WirePath,
    /// `None` means the configured shell. The client does not get to pass its
    /// own environment: the daemon outlives clients (DM11).
    #[serde(default)]
    pub program: Option<String>,
    pub args: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub name: Option<String>,
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

// ---------------------------------------------------------------- daemon → client

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", content = "body", rename_all = "snake_case")]
pub enum ServerMessage {
    Hello(ServerHello),
    Reply(Reply),
    /// Not asked for: screens, sessions, agents.
    Update(Update),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerHello {
    pub daemon_version: String,
    /// Identifies this start of the daemon. A client that reconnects and sees
    /// another value knows every incarnation and subscription it held is void (PR16). Uptime cannot tell two runs apart; this can.
    pub run: String,
    /// Diagnostic only.
    pub uptime_secs: u64,
    /// What a client must know of the daemon's machine rather than
    /// guess from its own: the two are the same machine only for a window
    /// that started its daemon (spec/remote.md RM7).
    pub machine: Machine,
}

/// Facts about the machine the daemon runs on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    /// `gethostname(2)`: a `file://` link names this hostname when it is a file
    /// of that machine (T8).
    pub hostname: String,
    /// What the host is called (D218): `name` in its daemon.json, else
    /// `hostname`. `StateChange::name` when it changes.
    pub name: String,
    pub os: Os,
    /// The daemon's home, canonical as session folders are: what a client
    /// shows them from `~`. A phone has no other way to know it; `None`
    /// when the daemon has none.
    pub home: Option<WirePath>,
    /// Where its `daemon.json` lies, as a path on that machine.
    pub daemon_file: WirePath,
    /// The shells its `/etc/shells` lists, one entry per program.
    pub shells: Vec<String>,
    /// The shell a session starts when `terminal.shell` is unset (DM9).
    pub login_shell: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    #[default]
    Linux,
    Macos,
    Windows,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reply {
    pub id: u32,
    pub result: CallResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", content = "body", rename_all = "snake_case")]
pub enum CallResult {
    /// Unsent outbox messages, including one currently being written. Screens
    /// bypass this queue and coalesce in their attachment instead.
    ConnectionStats {
        pending_messages: u64,
        high_water_messages: u64,
    },
    Ok,
    /// In the order of the list (S3).
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    /// The answer to `Subscribe`.
    State(DaemonState),
    /// The process started. It may have ended already: a program that exits
    /// before the daemon lists it is never announced, and one that exits
    /// after is removed by an update sent before this answer. The list is
    /// what says whether the session is still there.
    Spawned {
        session: SessionInfo,
    },
    /// The answer to `Attach`: a whole screen, which is also the recovery path
    /// whenever a client has fallen too far behind to be patched.
    Screen {
        screen: ScreenDelta,
    },
    Match {
        query_revision: u64,
        #[serde(default)]
        found: Option<SearchMatch>,
    },
    Text {
        text: String,
    },
    /// The answer to `OpenPairing`: the link as the QR carries it, and its
    /// parts for a dialog that shows them apart (MB4).
    PairingOpened {
        /// Which pairing this is: `PairingClosed` names it, so the opener
        /// tells the closing of a code it has already replaced from its own.
        id: u64,
        link: String,
        addrs: Vec<String>,
        fingerprint: String,
        name: String,
        expires_in_secs: u64,
    },
    Devices {
        devices: Vec<DeviceInfo>,
    },
    DaemonSettings(DaemonSettingsState),
    NetStatus(NetStatus),
    /// The answer to `RunningPrograms`: `program` is one of the `count`,
    /// by its process name, and `None` with none.
    RunningPrograms {
        count: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program: Option<String>,
    },
    /// The answer to `FileBegin`: the upload's number for the calls after
    /// it, and where the file will lie once `FileEnd` is answered.
    FileBegun {
        file: u64,
        path: WirePath,
    },
    /// The answer to `AudioBegin`: the recording's number for its pieces
    /// and for `Transcribe`.
    AudioBegun {
        audio: u64,
    },
    /// The answer to `ImageBegin`: the picture's size in its own pixels,
    /// how its `size` bytes are to be read, and how many they are.
    ImageBegun {
        width: u32,
        height: u32,
        format: ImageFormat,
        size: u64,
    },
    /// The answer to `ImageChunk`.
    ImageChunk {
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// The session's screen has no such picture — any more, or yet again:
    /// deleted, pushed out by newer ones, sent anew under another key, or
    /// on the other of the session's two screens. Not an error: it is what
    /// asking a moment late looks like.
    ImageGone,
    /// The answer to `Desktop`: the values of [`DESKTOP_VARS`] it names,
    /// and `None` when the daemon knows of no desktop.
    Desktop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desktop: Option<Vec<(String, String)>>,
    },
    Error(CallError),
}

/// How the bytes of a picture are to be read (`CallResult::ImageBegun`).
/// The raw ones are the engine's own, a row after a row from the top, the
/// alpha straight: what a client on the daemon's machine gets, with no work
/// done on either side. A client further away gets `Png`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    /// Three bytes a pixel.
    Rgb,
    /// Four.
    Rgba,
    /// One.
    Gray,
    /// Two: grey, alpha.
    GrayAlpha,
    /// A PNG file of eight bits a channel, in whichever of the four
    /// layouts above the picture is kept in.
    Png,
}

impl ImageFormat {
    /// Bytes a pixel takes; `None` for PNG, whose length says nothing of
    /// its pixels.
    pub fn bytes_per_pixel(self) -> Option<usize> {
        match self {
            ImageFormat::Rgb => Some(3),
            ImageFormat::Rgba => Some(4),
            ImageFormat::Gray => Some(1),
            ImageFormat::GrayAlpha => Some(2),
            ImageFormat::Png => None,
        }
    }
}

/// Where the match sits in the viewport the daemon has just scrolled to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub row: u16,
    pub col: u16,
    pub len: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "update", content = "body", rename_all = "snake_case")]
pub enum Update {
    Screen {
        delta: ScreenDelta,
    },
    /// Title and bell: what the engine noticed (T19). The mouse mode rides
    /// in the screen delta instead (D107), so a client that attaches later
    /// knows it at once.
    Meta(SessionMeta),
    SessionAdded {
        session: SessionInfo,
    },
    SessionChanged {
        session: SessionInfo,
    },
    /// The session is gone: stopped from the list, or its leading process
    /// ended on its own (DM10).
    SessionRemoved {
        session: SessionId,
    },
    /// Only to the sender (PR12). The event was not queued for the pty at all.
    InputRejected {
        input_id: u64,
        session: SessionId,
        incarnation: u32,
        error: CallError,
    },
    /// To each client: whether it is the one to show a system notification
    /// (D300) — the client where the person was last active, or every
    /// client once they have been away everywhere for a while. Sent when
    /// that changes and right after `SubscribeState`.
    Presence {
        notify: bool,
    },
    /// To the registered GUI: somebody ran `molf DIR` (A1/A4), or the
    /// tray's Shut down daemon found programs running (`stop_all`).
    OpenWindow {
        request_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stop_all: bool,
        #[serde(default)]
        cwd: Option<WirePath>,
    },
    /// To the registered GUI only: a program in `session` put text on a
    /// clipboard (OSC 52, T5). The clipboard is this machine's, and the GUI
    /// is the one client on it that holds one; a phone or the CLI is not
    /// told what was copied. Empty text clears it.
    Clipboard {
        session: SessionId,
        /// The primary selection rather than the clipboard: `p` and `s` of
        /// OSC 52.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        primary: bool,
        text: String,
    },
    /// Every `Input` of this connection's typist for `session` up to this
    /// number has been taken — given to the session or refused: the client
    /// need not keep them to send again (D361). Sent after input, at most
    /// once per session for all that came together.
    InputTaken {
        session: SessionId,
        upto: u64,
    },
    /// The daemon is stopping because it was told to. A client that sees this
    /// does not start a new one (PR16).
    ShuttingDown,
    /// The daemon is leaving for another — a window brought its own build —
    /// and its sessions stay with their holders for the next one
    /// (DM13–DM20). A client holds what is typed for a moment
    /// and sends it once it is back.
    Restarting,
    /// To every subscriber: a part of `DaemonState` other than the list is
    /// different now (D259).
    StateChanged(StateChange),
    /// To every subscriber: a phone was just paired (MB4). The window's
    /// pairing dialog already learns it from `PairingClosed`, so no client
    /// acts on it today — a devices list that should follow pairing would.
    DevicePaired {
        device: DeviceInfo,
    },
    /// To whoever opened the pairing window: which one is closed, and why.
    /// A second `OpenPairing` closes the first with `Expired` moments before
    /// it answers with the new code; without the `id` the opener could not
    /// tell the two apart, and would take its fresh code for the expired one.
    PairingClosed {
        id: u64,
        reason: PairingClosedReason,
    },
    /// To a connection that asked with `SubscribeDaemonSettings`, whenever
    /// the values of `daemon.json` change: an editor's save or an edit.
    DaemonSettings(DaemonSettingsState),
}

/// What a subscriber holds of its daemon (D259): the answer to `Subscribe`,
/// built under the lock every change is sent under, so nothing a client
/// hears after it is older than it. The sessions change by `SessionAdded`,
/// `SessionChanged` and `SessionRemoved`; every other part is replaced whole
/// by `StateChanged`. No revision: a connection's stream is already in
/// order, and a client that reconnects always starts from a new snapshot.
///
/// `daemon.json`'s values are not here: only the settings window asks for
/// them (`SubscribeDaemonSettings`, local clients only), and every window
/// and phone would otherwise carry the whole file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DaemonState {
    /// In the order of the list (S3).
    pub sessions: Vec<SessionInfo>,
    /// What is so with the daemon that no call caused and the person
    /// should know about (D330), the whole set; empty when nothing is.
    pub conditions: Vec<Condition>,
    /// `voice.enabled` in daemon.json (V8): with it off the window's key
    /// and the phone's microphone are not there.
    pub voice: bool,
    /// What this host is called (D218): `name` in daemon.json, else the
    /// hostname. The hello says it too, for a client that never subscribes.
    pub name: String,
    /// The phone's extra key rows (MB6): to a paired phone only, `None` to
    /// anybody else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_keys: Option<Vec<Vec<ExtraKey>>>,
}

/// The parts of `DaemonState` that are different now, each whole; `None` is
/// a part that is not. One message, not one per part: daemon.json reread
/// may change several at once, and each client takes in what it shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StateChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<Vec<Condition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// To a paired phone only, as in `DaemonState`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_keys: Option<Vec<Vec<ExtraKey>>>,
}

impl StateChange {
    pub fn is_empty(&self) -> bool {
        *self == StateChange::default()
    }
}
