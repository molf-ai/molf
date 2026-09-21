//! What travels in each direction.
//!
//! Every enum here is internally tagged and carries an `Unknown` arm marked
//! `#[serde(other)]`. That arm is the whole forward-compatibility story for
//! message *kinds* (PR6): a client one version ahead can send something this
//! daemon has never heard of, and the daemon answers `unsupported` instead of
//! dropping the connection. Fields are the other half, covered by `default`.
//! A *known* kind with a malformed body is a decode error, not `Unknown`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    document::{DirectoryListing, DocumentSource, DocumentState},
    error::CallError,
    git::{GitContextSource, GitOperation, GitRootInfo, GitStageExpectation, GitStatusInfo},
    input::Input,
    path::WirePath,
    screen::ScreenDelta,
    session::{MapSnapshot, SessionId, SessionInfo, SessionMeta},
    settings::{DaemonSettingsSnapshot, SettingsEdit},
};

// ---------------------------------------------------------------- client → daemon

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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
    Input { input: Input },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClientHello {
    pub protocol: u32,
    /// Free-form, for logs: `molf-gui/0.1.0`, `molf-cli/0.1.0`.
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
    /// Numeric counters for this connection only; no terminal content.
    ConnectionStats,
    // ---- sessions
    /// A one-off snapshot. No events follow because of this call.
    ListSessions,
    /// Snapshot plus everything after it (PR11): the reply carries the map and
    /// the sessions as of one instant, and lifecycle/map updates reach this
    /// connection strictly after that instant. Nothing of that kind is sent to
    /// a connection that never subscribed.
    SubscribeSessions,
    Spawn(Spawn),
    /// A clean pty and a clean engine in the same session (DM13). Not a rerun
    /// of whatever agent was there.
    RestartSession {
        session: SessionId,
        expected_incarnation: u32,
        /// A new working directory, for a session whose folder is gone (ST10).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<WirePath>,
    },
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
    },
    Detach {
        session: SessionId,
    },
    Resize {
        session: SessionId,
        cols: u16,
        rows: u16,
    },
    /// `None` clears the person's name and lets the ladder pick again (P10).
    Rename {
        session: SessionId,
        #[serde(default)]
        name: Option<String>,
    },
    /// `home: None` is "No project" (P30).
    MoveSession {
        session: SessionId,
        #[serde(default)]
        home: Option<WirePath>,
    },
    /// Ends the process and removes the session from the map. Closing a tab
    /// never reaches the daemon; this is the other thing (D23).
    Kill {
        session: SessionId,
        /// Guards against killing a shell that replaced the one the person
        /// was looking at. Absent means "whatever is there".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_incarnation: Option<u32>,
    },
    /// The person looked at this session (P36). Sent by the window, because
    /// only the window knows what is under focus.
    MarkSeen {
        session: SessionId,
    },
    SetColors {
        session: SessionId,
        fg: u32,
        bg: u32,
        /// Sixteen ANSI colours, `0xRRGGBB` (T12). Absent keeps the engine's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        palette: Option<Vec<u32>>,
    },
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
    ClearScrollback {
        session: SessionId,
    },

    // ---- the map
    CreateProject {
        root: WirePath,
    },
    RemoveProject {
        root: WirePath,
    },
    RenameProject {
        root: WirePath,
        #[serde(default)]
        name: Option<String>,
    },
    CheckProjectPath {
        path: String,
    },

    // ---- git
    GitContextWatch {
        id: u32,
        revision: u64,
        source: GitContextSource,
        #[serde(default)]
        pinned_roots: Vec<WirePath>,
    },
    GitContextRefresh {
        id: u32,
    },
    GitContextUnwatch {
        id: u32,
    },
    GitWatch {
        root: WirePath,
    },
    GitUnwatch {
        root: WirePath,
    },
    /// An explicit Refresh; the answer arrives as `Update::GitStatus`.
    GitStatus {
        root: WirePath,
    },
    GitStage {
        operation_id: String,
        root: WirePath,
        identity: String,
        paths: Vec<WirePath>,
        expected: GitStageExpectation,
    },
    GitUnstage {
        operation_id: String,
        root: WirePath,
        identity: String,
        paths: Vec<WirePath>,
        expected: GitStageExpectation,
    },
    /// Commits the index as it is. No paths, no auto-stage (G4).
    GitCommit {
        operation_id: String,
        root: WirePath,
        identity: String,
        message: String,
        /// `None` for an unborn branch.
        #[serde(default)]
        expected_head: Option<String>,
        expected_index: String,
    },
    /// What became of an operation whose reply was lost (PR19). Only within
    /// the run that accepted it.
    GitOperationOutcome {
        operation_id: String,
    },

    // ---- files and documents
    DirectoryList {
        root: WirePath,
        /// Relative to `root`; empty for the root itself.
        path: WirePath,
        request: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        continuation: Option<String>,
    },
    DirectoryWatch {
        root: WirePath,
        path: WirePath,
    },
    DirectoryUnwatch {
        root: WirePath,
        path: WirePath,
    },
    DocumentOpen {
        /// Chosen by the client, unique within the connection.
        document: u64,
        source: DocumentSource,
        /// A language the person picked over the automatic one (V6).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    DocumentClose {
        document: u64,
    },
    DocumentRefresh {
        document: u64,
    },

    // ---- the daemon itself
    DaemonSettings,
    ConfigureDaemon {
        expected_revision: String,
        patch: Vec<SettingsEdit>,
    },
    /// Claims the one GUI seat (A4). Refused while another GUI holds it.
    RegisterGui,
    /// From anyone: asks the registered GUI to open a window. From nobody's
    /// GUI it is refused with `no_gui`, and the caller becomes the GUI.
    OpenWindow {
        request_id: String,
        #[serde(default)]
        cwd: Option<WirePath>,
    },
    /// From the GUI: the window asked for by `request_id` exists.
    WindowOpened {
        request_id: String,
    },
    /// Stops the daemon and every session in it (DM5).
    Shutdown,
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
    /// Absolute row from the top of the history, in `Scrollbar` space.
    Row { row: u64 },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchDirection {
    /// Towards older output. What a first search and `FindPrevious` do.
    Backward,
    Forward,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Spawn {
    /// Resolved by the caller; the daemon never falls back to home (DM11).
    pub cwd: WirePath,
    /// `None` means the configured shell. The client does not get to pass its
    /// own environment: the daemon outlives clients (DM11).
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
    /// The project the session belongs to on the map; `None` is a free one.
    #[serde(default)]
    pub home: Option<WirePath>,
    #[serde(default)]
    pub name: Option<String>,
    /// `[fg, bg]` from the client's theme: the theme belongs to the person
    /// watching, not to the machine running the shell (T12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<Vec<u32>>,
}

fn default_cols() -> u16 {
    80
}
fn default_rows() -> u16 {
    24
}
fn is_false(value: &bool) -> bool {
    !*value
}

// ---------------------------------------------------------------- daemon → client

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMessage {
    Hello(ServerHello),
    Reply(Reply),
    /// Not asked for: screens, the map, git, documents.
    Update(Update),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ServerHello {
    pub protocol: u32,
    pub daemon_version: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Identifies this start of the daemon. A client that reconnects and sees
    /// another value knows every incarnation, subscription and document id it
    /// held is void (PR16). Uptime cannot tell two runs apart; this can.
    #[serde(default)]
    pub run: String,
    /// Diagnostic only.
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
    /// Unsent outbox messages, including one currently being written. Screens
    /// bypass this queue and coalesce in their attachment instead.
    ConnectionStats { pending_messages: u64, high_water_messages: u64 },
    Ok,
    Sessions {
        sessions: Vec<SessionInfo>,
        map: MapSnapshot,
    },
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
    PathCheck(PathCheck),
    /// A mutation was taken on; the outcome arrives as `Update::GitOperation`.
    /// Accepted is not finished (PR19).
    Accepted {
        operation_id: String,
    },
    GitOperation(GitOperation),
    Directory(DirectoryListing),
    DaemonSettings(DaemonSettingsSnapshot),
    Error(CallError),
    #[serde(other)]
    Unknown,
}

/// Where the match sits in the viewport the daemon has just scrolled to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchMatch {
    pub row: u16,
    pub col: u16,
    pub len: u16,
}

/// What a typed path is, for the "New project…" dialog (P1). Codes and data;
/// the sentence is the window's (L3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum PathCheck {
    Empty,
    NoFolder,
    Exists { name: String },
    Inside { name: String, root: WirePath },
    Git { root: WirePath, branch: Option<String> },
    Folder { root: WirePath },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "update", rename_all = "snake_case")]
pub enum Update {
    Screen {
        delta: ScreenDelta,
    },
    /// Title, bell, mouse mode: what the engine noticed (T19).
    Meta(SessionMeta),
    SessionAdded {
        session: SessionInfo,
    },
    SessionChanged {
        session: SessionInfo,
    },
    /// The process ended; the session stays, with its output (DM13).
    SessionExited {
        session: SessionId,
        incarnation: u32,
        code: i32,
    },
    /// The session is gone from the map. Not the same thing as an exit.
    SessionRemoved {
        session: SessionId,
    },
    /// Projects, whole: the map is small and a delta is not worth it (P29).
    Map {
        map: MapSnapshot,
    },
    /// Only to the sender (PR12). The event was not queued for the pty at all.
    InputRejected {
        input_id: u64,
        session: SessionId,
        incarnation: u32,
        error: CallError,
    },
    GitContext {
        id: u32,
        revision: u64,
        roots: Vec<GitRootInfo>,
        /// Canonicalized pins in request order, including duplicates. Missing
        /// paths remain as requested; GUI can preserve selection across aliases.
        #[serde(default)]
        resolved_pins: Vec<WirePath>,
    },
    GitStatus(GitStatusInfo),
    GitOperation(GitOperation),
    Document(DocumentState),
    /// A watched directory may have changed; list it again.
    DirectoryChanged {
        root: WirePath,
        path: WirePath,
    },
    DaemonSettings(DaemonSettingsSnapshot),
    /// To the registered GUI: somebody ran `molf DIR` (A1/A4).
    OpenWindow {
        request_id: String,
        #[serde(default)]
        cwd: Option<WirePath>,
    },
    /// The daemon is stopping because it was told to. A client that sees this
    /// does not start a new one (PR16).
    ShuttingDown,
    #[serde(other)]
    Unknown,
}
