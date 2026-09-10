//! What travels in each direction.
//!
//! Every enum here is internally tagged and carries an `Unknown` arm marked
//! `#[serde(other)]`. That arm is the whole forward-compatibility story for
//! message *kinds*: a client one version ahead can send something this daemon
//! has never heard of, and the daemon drops it instead of dropping the
//! connection. Fields are the other half, and they are covered by `default`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::screen::ScreenDelta;

/// Identifies a session inside one host. Not globally unique on purpose: the
/// pair (host, session) is what names a session in a window that shows several
/// hosts at once, and the host half belongs to the client's address book, not
/// to the daemon's own idea of itself.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SessionId(pub u64);

// ---------------------------------------------------------------- client → daemon

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello(ClientHello),
    /// A call that wants an answer. `id` comes back on the reply.
    Request(Request),
    /// Keystrokes. Deliberately outside the request envelope: it is the
    /// hottest message from this direction, it never fails in a way the caller
    /// can act on, and giving it an id would put a pending-request entry on
    /// every character typed.
    Input(Input),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClientHello {
    pub protocol: u32,
    /// Free-form, for logs and for a "which client is attached" list.
    #[serde(default)]
    pub client: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Request {
    pub id: u32,
    pub call: Call,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum Call {
    Plugin { request: crate::plugin::PluginRequest },
    /// Every session on this host, whether shown by anyone or not.
    ListSessions,
    Spawn(Spawn),
    /// Subscribe to a session's screen. The reply is the full screen; deltas
    /// follow as unsolicited updates until `Detach`.
    Attach {
        session: SessionId,
        cols: u16,
        rows: u16,
        /// Slowest the client wants screen updates, in milliseconds. A desktop
        /// asks for a frame; a phone asks for a quarter of a second and pays a
        /// quarter of the traffic, because the intermediate screens were never
        /// going to be looked at. Absent means "as fast as the daemon likes".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interval_ms: Option<u32>,
    },
    Detach { session: SessionId },
    Resize { session: SessionId, cols: u16, rows: u16 },
    Rename { session: SessionId, name: String },
    /// Ends the process. Closing a tab is a client-side act and never reaches
    /// the daemon; this is the other thing, and it is why they are two calls.
    Kill { session: SessionId },
    /// The theme changed on the client. Colours are the one thing about a
    /// session's looks the watcher decides: the theme belongs to the person,
    /// not to the machine running the shell.
    SetColors { session: SessionId, fg: u32, bg: u32 },
    /// Stops the daemon and every session in it.
    ///
    /// Needed because a daemon outliving its build is the normal case, not the
    /// exception: it ignores calls it has never heard of, exactly as designed,
    /// and a person testing a new one against an old daemon sees nothing
    /// happen and blames the new code. herdr has the same call for the same
    /// reason.
    Shutdown,
    /// Moves the viewport through history.
    ///
    /// History stays on the daemon and is never shipped wholesale: what comes
    /// back is the screen the viewport now shows, through the same delta as
    /// any other change. A phone that scrolls pays for the rows it looks at
    /// and not for the ten thousand it skipped.
    Scroll { session: SessionId, to: ScrollTo },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum ScrollTo {
    Top,
    Bottom,
    /// Rows, negative for up.
    By { rows: i32 },
    /// Absolute row from the top of the history, in the same space as
    /// `Scrollbar::offset`. What a dragged scrollbar sends.
    Row { row: u64 },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Spawn {
    pub cwd: String,
    /// `None` means the daemon's login shell. The client does not get to pass
    /// its own environment: the daemon outlives clients, and a session started
    /// from a terminal window would otherwise inherit a different world than
    /// one started by the service manager.
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
    #[serde(default)]
    pub name: Option<String>,
    /// Lines of history to keep. The daemon's own default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrollback: Option<u32>,
    /// Default foreground and background as `[fg, bg]`, from the client's
    /// theme. The one thing about a session's looks the client does decide,
    /// because the theme is a property of the person watching, not of the
    /// machine running it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<Vec<u32>>,
}

fn default_cols() -> u16 {
    80
}
fn default_rows() -> u16 {
    24
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Input {
    pub session: SessionId,
    /// Raw bytes for the pty. `serde_bytes` keeps this a byte string in
    /// MessagePack instead of an array of numbers, which is the difference
    /// between one byte per byte and two.
    #[serde(with = "serde_bytes")]
    // schemars reads `with` as a type; it needs telling separately what this
    // looks like to a client that is not Rust.
    #[schemars(with = "Vec<u8>")]
    pub data: Vec<u8>,
}

// ---------------------------------------------------------------- daemon → client

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMessage {
    Hello(ServerHello),
    Reply(Reply),
    /// Not asked for: screen updates, session list changes, agent events.
    Update(Update),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ServerHello {
    pub protocol: u32,
    pub daemon: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Seconds since the daemon started. A client uses it to tell "the daemon
    /// I was talking to" from "a new one that took its socket".
    #[serde(default)]
    pub uptime_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Reply {
    pub id: u32,
    pub result: CallResult,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum CallResult {
    Plugin { snapshot: crate::plugin::PluginSnapshot },
    Ok,
    Sessions { sessions: Vec<SessionInfo> },
    Spawned { session: SessionInfo },
    /// The answer to `Attach`: a whole screen, which is also the recovery path
    /// whenever a client has fallen too far behind to be patched.
    Screen { screen: ScreenDelta },
    Lines { lines: Vec<String> },
    Error { code: ErrorCode, message: String },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NoSuchSession,
    /// The call exists in this protocol version but this build does not offer
    /// it; the capability list said so at the handshake.
    Unsupported,
    Refused,
    Failed,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "update", rename_all = "snake_case")]
pub enum Update {
    Screen { delta: ScreenDelta },
    SessionAdded { session: SessionInfo },
    SessionChanged { session: SessionInfo },
    SessionExited { session: SessionId, code: i32 },
    /// Title, working directory and the rest of what the engine noticed.
    Meta(SessionMeta),
    /// One hook line from an agent running inside a session. The shim and the
    /// socket are the daemon's (D17); what crosses the wire is the event.
    Agent {
        session: SessionId,
        event: String,
        #[schemars(with = "serde_json::Map<String, Value>")]
        payload: Value,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionInfo {
    pub id: SessionId,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub alive: bool,
    /// Name of the process holding the terminal, when the daemon can see it.
    #[serde(default)]
    pub foreground: Option<String>,
    /// That process's working directory, from `/proc` on the daemon's machine.
    /// The fallback for a shell without OSC 7 integration.
    #[serde(default)]
    pub foreground_cwd: Option<String>,
    /// Where the viewport sits in the history, so a client can draw a
    /// scrollbar and know it is not at the bottom without keeping a copy of
    /// the history to measure against.
    #[serde(default)]
    pub scrollback: Scrollbar,
    /// Bytes the program has written into the pty since it started. Diagnostic
    /// only, and the number the measurements compare the protocol against:
    /// this is what a raw-stream protocol would have had to carry.
    #[serde(default)]
    pub bytes: u64,
}

/// Total rows of scrollable area, where the viewport starts, and how tall it
/// is. Zeroes mean "nothing to scroll", which is also the default a peer that
/// never heard of this field decodes to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Scrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

impl Scrollbar {
    pub fn at_bottom(&self) -> bool {
        self.offset + self.len >= self.total
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionMeta {
    pub session: SessionId,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub bell: bool,
}
