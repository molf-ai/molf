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
//! under `body`. Internally tagged, every screen was decoded twice: serde
//! cannot know the tag comes first and buffers the whole message before it
//! reads it, which made decoding a 120×40 screen three times slower (D113).

use serde::{Deserialize, Serialize};

use crate::{
    accounts::{Accounts, Provider},
    chat::{ChatItem, ChatLive},
    conversation::{ConversationFailure, DeletedConversation, WhichConversation},
    error::CallError,
    file::{FileFailure, FileText},
    git::{GitDiff, GitState},
    input::Input,
    integrations::{IntegrationInfo, PasteKind, PasteSource, Secret},
    net::{DeviceInfo, ExtraKey, PairingClosedReason},
    path::WirePath,
    screen::ScreenDelta,
    session::{Repo, SessionId, SessionInfo, SessionMeta},
    settings::{DaemonSettingsState, InstalledAgent, NetStatus, SettingEdit},
    upload::{Attachment, Upload},
    worktree::{
        MadeWorktree, NewWorktree, RemoveWorktree, RemovedWorktree, RepoFacts, RepoWorktrees, WorktreeBases,
        WorktreeFailure, WorktreeState,
    },
};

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
    /// This screen of the session has arrived, and every one before it (MB8,
    /// D144). The daemon keeps at most four of an attachment's screens
    /// unacknowledged (D288) and sends the next only after an ack, and then
    /// the newest: the pace is whatever the link carries, and nothing piles
    /// up in a socket buffer to arrive seconds late — VNC's request per
    /// update, mosh's acknowledged state. Sent on receipt, by the client
    /// library, before anybody draws.
    Ack {
        session: SessionId,
        generation: u64,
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
    },
    Detach {
        session: SessionId,
    },
    /// A new size for the showing, and the rows it now wants around its
    /// viewport (`Attach::overscan`): a taller window runs further ahead.
    Resize {
        session: SessionId,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "is_zero")]
        overscan: u16,
    },
    /// `None` clears the person's name and lets the ladder pick again (P10).
    Rename {
        session: SessionId,
        #[serde(default)]
        name: Option<String>,
    },
    /// Into the pinned section or out of it (D115). Where the row stands in
    /// a list is its client's (D210); pinning is the session's own — it
    /// decides what closing its tab does (S3a).
    SetPinned {
        session: SessionId,
        pinned: bool,
    },
    /// Ends the process and removes the session from the map.
    Kill {
        session: SessionId,
        /// Guards against killing a shell that replaced the one the person
        /// was looking at. Required: a Stop always comes from a row that
        /// shows a particular process.
        incarnation: u32,
        /// Closing the tab of an unpinned session (D115): only a shell
        /// waiting at its prompt ends without a question. Anything else in
        /// the foreground is refused with `program_running` and named in
        /// `details.program`. Asked here and not beforehand, so that what
        /// was checked is what gets killed.
        #[serde(default, skip_serializing_if = "is_false")]
        if_idle: bool,
    },
    /// The person looked at this session (P36). Sent by the window, because
    /// only the window knows what is under focus.
    MarkSeen {
        session: SessionId,
    },
    /// Stops what listens on `port` among the session's processes (D432):
    /// the × on the port's chip. Who listens is found afresh, as the ports
    /// of `SessionInfo` are (D330, D420); its process group is signalled
    /// when the whole group is the session's and holds nothing that must
    /// live, the listener alone otherwise — SIGTERM, then SIGKILL to what
    /// still listens three seconds on. Answered once the port is let go
    /// of; refused with `ErrorDetails::port` when nothing of the session
    /// listens there or what does is the session's own program, its agent
    /// or what they run under.
    StopPort {
        session: SessionId,
        port: u16,
    },
    /// A message typed somewhere else than the terminal — a field under it,
    /// the chat, a phone — into the program as one whole (D291): the daemon
    /// pastes `text` (bracketed when the program asked) and then presses
    /// Enter itself, once the paste has reached the pty and settled. Two
    /// keystroke messages from a window a network away could arrive split
    /// by the latency and land the Enter inside the paste; one call cannot.
    /// The answer comes after the Enter is queued. Refused with
    /// `agent_asking` while the session's agent waits for an answer: the
    /// Enter would answer it.
    ///
    /// `attachments` are files uploaded for the message (D365), each pasted
    /// on its own where it stands in `text`: Claude Code makes a picture of
    /// a pasted path only when the paste is the path alone.
    Submit {
        session: SessionId,
        incarnation: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
    },
    /// Keeps the message until this session's agent is idle (D421).
    /// Replies with `Enqueued`; permission waits never deliver messages.
    Enqueue {
        session: SessionId,
        incarnation: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
    },
    /// Removes a pending message. A delivery already in progress is busy.
    Dequeue {
        session: SessionId,
        id: u64,
    },
    /// A piece of a file for the session's program (D364): the answer to
    /// the last one is `Uploaded`, to each before it `Ok`. Refused with
    /// `too_large` past `UPLOAD_MAX`, with `stale` for a piece that is not
    /// where the last one ended. Files the connection left unfinished are
    /// removed with it; finished ones, with the session.
    Upload(Upload),
    // ---- the chat (D292)
    /// Shows the session's agent as a chat: the reply is `Ok`, and
    /// `Update::Chat` follows with the conversation so far, then with each
    /// change, until `ChatDetach`. Refused with `missing` when the session's
    /// agent has said nothing of a transcript.
    ChatAttach {
        session: SessionId,
    },
    ChatDetach {
        session: SessionId,
    },
    /// The person's answer to the question `ask` (`ChatAsk::id`), as the
    /// keys that answer it in the terminal (D293). Refused with `stale` when
    /// that question is not the one asked now.
    ChatAnswer {
        session: SessionId,
        ask: String,
        allow: bool,
    },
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
    },
    /// From the GUI: the window asked for by `request_id` exists.
    WindowOpened {
        request_id: String,
    },
    // ---- the tray (spec/tray.md TR9–TR11); this machine's clients only
    /// From the GUI seat's holder: what the tray cannot ask this daemon for
    /// — the projects of its sessions, the other hosts' agents (D411).
    /// Replaces the last one; the daemon forgets it when the holder leaves.
    FeedTray(crate::tray::TrayFeed),
    /// From the tray: the window's feed as it is now, then each new one, as
    /// `Update::TrayFeed`.
    WatchTrayFeed,
    /// From the tray: the window shows this (D412). Passed to the seat's
    /// holder; with none, refused with `no_gui` and kept for the next
    /// window process to take the seat within a minute — the tray starts
    /// one.
    ShowInWindow {
        what: crate::tray::InWindow,
    },
    /// Stops the daemon and every session in it (DM5).
    Shutdown,
    // ---- the settings window (spec/settings.md C13); local clients only
    /// `daemon.json` as applied now; every change after it comes to this
    /// connection as `Update::DaemonSettings`.
    SubscribeDaemonSettings,
    /// Changes of `daemon.json`, written by the daemon — its one writer —
    /// through the syntax tree, the person's comments kept. All or none.
    EditDaemonSettings {
        edits: Vec<SettingEdit>,
    },
    /// The agent CLIs molf has adapters for, as found on the daemon's
    /// `PATH`; `rescan` looks again first.
    Agents {
        #[serde(default, skip_serializing_if = "is_false")]
        rescan: bool,
    },
    /// What the network side listens on now, and who is connected.
    NetStatus,
    /// The agents' past conversations that ran in these folders or inside
    /// them, newest first, at most `limit` per folder: what the list offers
    /// to resume under a project (spec/sessions.md S13). Claude Code's
    /// transcripts, from every configuration directory of the daemon's
    /// home. The answer is `Conversations`.
    Conversations {
        folders: Vec<WirePath>,
        limit: u16,
    },
    /// A conversation out of the list for good (D444): its own files —
    /// Claude Code's transcript and the folder of the same id beside it —
    /// moved into the daemon's trash rather than unlinked, only from under
    /// the agent's configuration directories, and never while a session's
    /// agent is in it. `ConversationDeleted`, or `ConversationRefused`.
    DeleteConversation {
        conversation: WhichConversation,
    },
    /// The Undo: back where it was, by the name `ConversationDeleted` gave
    /// it. `Ok`, or `ConversationRefused`.
    RestoreConversation {
        trashed: String,
    },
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
    /// Audio into text by the daemon's speech service (V6): a WAV — 16 kHz,
    /// mono, 16-bit, what the window records — or another container the
    /// provider reads (`ctl transcribe`, D388), and the answer is `Text`.
    /// The daemon holds the provider and its key, so any client can ask;
    /// the text comes back to the caller and goes nowhere else — a
    /// terminal, a message being written: the caller's business. Bytes,
    /// not a file: the recording is the caller's, and the daemon may be on
    /// another machine.
    Transcribe {
        #[serde(with = "serde_bytes")]
        audio: Vec<u8>,
    },
    /// The speech service made ready for a `Transcribe` soon (D387): the
    /// local recogniser loads its model now, while the person speaks,
    /// rather than after. Answered once it is ready, with
    /// `TranscribeReady`, or with the `VoiceFailure` a `Transcribe` would
    /// meet. Free when it is ready already.
    PrepareTranscribe,
    // ---- git (D300): the repository the session's folder is in, on its
    // host, asked in the session's environment
    /// What it looks like now: `GitStatus`.
    GitStatus {
        session: SessionId,
    },
    /// The sessions whose repositories this connection hears about, each
    /// call replacing the one before; both empty is none. `focused` — what
    /// a Changes panel shows — is looked at every few seconds, the rest of
    /// `sessions` — the list's badges — less often. Every change comes as
    /// `Update::GitStatus`, and every session's first state right after
    /// this call.
    GitWatch {
        sessions: Vec<SessionId>,
        #[serde(default)]
        focused: Vec<SessionId>,
    },
    /// One file's changes against HEAD, staged and not: `GitDiff`. `from`
    /// is where a renamed file came from.
    GitDiff {
        session: SessionId,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// A commit with `message`: of everything, as after `git add -A`, when
    /// `all`; of what is staged otherwise. `GitCommitted`.
    GitCommit {
        session: SessionId,
        message: String,
        all: bool,
    },
    /// The branch to its upstream, or — with none, or one of another name —
    /// to a branch of its own name on the remote, which it then tracks:
    /// `GitPushed`.
    GitPush {
        session: SessionId,
    },
    /// A title and a body for a pull request, from the branch's commits:
    /// `GitPrDraft`.
    GitPrDraft {
        session: SessionId,
    },
    /// `gh pr create` on the host: `PullRequest`.
    GitPr {
        session: SessionId,
        title: String,
        body: String,
        draft: bool,
    },
    /// A commit message drafted by `claude -p` on the host from the
    /// change's stat and its first lines (D303): `Text`. A request on the
    /// person's Claude plan, so only ever asked for by a person.
    GitSuggest {
        session: SessionId,
    },
    // ---- files (D449)
    /// The text of the file at `path` on the session's host, read as the
    /// daemon's user: `path` as a terminal shows it — relative to the
    /// session's folder, absolute, or `~/…`. Answered by `File`, or by
    /// `FileRefused` for anything but a UTF-8 file of at most
    /// `READ_FILE_MAX` bytes. Windows only: a phone has no panel for it.
    ReadFile {
        session: SessionId,
        path: String,
    },
    // ---- agents' accounts: Claude Code (D295), Codex (D370); windows and
    // paired phones (D340)
    /// Asks every account's usage now rather than at the next look: a
    /// window opening the accounts' menu, a phone its sheet. Answered at
    /// once; what comes of it arrives as `StateChanged::accounts` and
    /// `codex_accounts`. Both providers: one ask, one menu.
    RefreshUsage,
    /// The account new runs of `provider` on this host start on, by its
    /// `dir`. Claude Code's unmapped running sessions follow: idle ones at once,
    /// working ones when their turn ends (`Accounts::moves`). Codex's keep
    /// the account they started on (D371).
    SetAccount {
        dir: WirePath,
        provider: Provider,
    },
    /// Override a folder and its descendants on this host (D452).
    /// Clearing it restores the nearest ancestor's choice or the host default.
    SetProjectAccount {
        #[serde(default)]
        provider: Provider,
        folder: WirePath,
        #[serde(default)]
        account: Option<WirePath>,
    },
    /// A new account of `provider` named `name` (`new_account_name_ok`):
    /// the daemon makes its folder, `~/.claude-<name>` or
    /// `~/.codex-<name>`, opens a terminal in home `cols`×`rows` on that
    /// account and types the CLI's login there (D372, D375). The terminal
    /// is called `title` — the window's words, in its language — or like
    /// any other without one. Answered by `Spawned`; the account is listed
    /// once its login is written. Windows only.
    AddAccount {
        provider: Provider,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        cols: u16,
        rows: u16,
    },
    /// Claude Code on an OpenRouter model (D459): a terminal in `cwd`,
    /// `cols`×`rows`, called `name` or like any other, whose environment
    /// the daemon makes from the key it keeps — OpenRouter's address, the
    /// key, `model` for every tier and `small_model` for the small one —
    /// with `claude <flags> --model <model>` typed at its shell. Its own
    /// configuration folder, which no account of the person's is. Answered
    /// by `Spawned`; refused `not_connected` without the key. Windows only:
    /// the key's use is the desk's, as connecting it is.
    SpawnOpenRouter {
        cwd: WirePath,
        model: String,
        small_model: String,
        /// The person's words for Claude Code (`--dangerously-skip-permissions`),
        /// each a plain word.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        flags: Vec<String>,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    // ---- git worktrees (D315, D317); windows only
    /// What a new worktree of the repository `folder` is in can start
    /// from, and what comes with it: the answer is `WorktreeBases`.
    WorktreeBases {
        folder: WirePath,
    },
    /// A worktree made on the host — git, `.env*`, the setup's script —
    /// answered by `WorktreeCreated`. The window opens its terminal.
    CreateWorktree(NewWorktree),
    /// What removing the worktree at `path` would lose and stop: the
    /// answer is `WorktreeState`.
    WorktreeState {
        path: WirePath,
    },
    /// Its sessions stopped, the worktree removed, its branch deleted when
    /// merged: the answer is `WorktreeRemoved`.
    RemoveWorktree(RemoveWorktree),
    /// Every worktree of the repository each folder is in, as git lists
    /// them (D332): the answer is `Worktrees`. A window asks when its
    /// projects or its sessions' repositories change, and when it comes
    /// back to the person — the daemon watches nothing for it.
    Worktrees {
        folders: Vec<WirePath>,
    },
    /// What the host knows of the worktrees of the repository `folder` is
    /// in (D351) — of those at `paths`, or of every one when it is empty:
    /// the answer is `WorktreeFacts`. Git runs in each of them, so a
    /// window asks when the person looks, not with every `Worktrees`.
    WorktreeFacts {
        folder: WirePath,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<WirePath>,
    },
    // ---- integrations (D400): what the host is connected to; the token is
    // the host's, and nothing sends it back
    /// Every integration the daemon knows, connected or not: the answer is
    /// `Integrations`. What `DaemonState::integrations` says too.
    ListIntegrations,
    /// Connects `id` with `token`: the daemon asks the service whom the
    /// token is for, keeps it, and answers `Integrations`. A token the
    /// service refuses is not kept. Not from a phone (MB5).
    ConnectIntegration {
        id: String,
        token: Secret,
        /// Where the service is; `None` is its usual address.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_url: Option<String>,
    },
    /// Forgets `id`'s token: `Integrations`. Not from a phone (MB5).
    DisconnectIntegration {
        id: String,
    },
    /// `source` published on the paste service this host is connected to:
    /// `Published`. `kind` unsaid is what `name`'s extension says, else
    /// code.
    PublishPaste {
        source: PasteSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<PasteKind>,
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
    Enqueued {
        id: u64,
    },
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
    /// The last piece of an `Upload` is in: where the file is on the
    /// session's host.
    Uploaded {
        path: WirePath,
    },
    /// The answer to `PrepareTranscribe` (D387): the model that will
    /// listen; where it runs and with what numbers — `cuda` and `float16`
    /// — for one on the daemon's machine, `None` for a service elsewhere.
    TranscribeReady {
        model: String,
        #[serde(default)]
        device: Option<String>,
        #[serde(default)]
        compute_type: Option<String>,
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
    Agents {
        agents: Vec<InstalledAgent>,
    },
    NetStatus(NetStatus),
    /// The answer to `GitStatus` (D300).
    GitStatus(GitState),
    GitDiff(GitDiff),
    /// The commit made, abbreviated.
    GitCommitted {
        commit: String,
    },
    /// Where the branch went: `origin/feature`.
    GitPushed {
        upstream: String,
    },
    GitPrDraft {
        title: String,
        body: String,
    },
    /// The pull request's page. `existed`: one was open for the branch
    /// already, and nothing new was made.
    PullRequest {
        url: String,
        existed: bool,
    },
    /// Newest first.
    Conversations {
        conversations: Vec<Conversation>,
    },
    /// Where the conversation went (D444).
    ConversationDeleted(DeletedConversation),
    /// A conversation call that did nothing, and why.
    ConversationRefused(ConversationFailure),
    // ---- git worktrees (D315, D317)
    WorktreeBases(WorktreeBases),
    WorktreeCreated(MadeWorktree),
    WorktreeState(WorktreeState),
    WorktreeRemoved(RemovedWorktree),
    /// One entry per folder asked that is in a repository.
    Worktrees {
        repos: Vec<RepoWorktrees>,
    },
    WorktreeFacts(RepoFacts),
    /// A worktree call that did nothing, and why.
    WorktreeRefused(WorktreeFailure),
    /// The answer to `ListIntegrations`, `ConnectIntegration` and
    /// `DisconnectIntegration` (D400).
    Integrations {
        list: Vec<IntegrationInfo>,
    },
    /// What `PublishPaste` made: the page's address.
    Published {
        url: String,
    },
    /// The text `ReadFile` read (D449).
    File(FileText),
    /// A `ReadFile` that read nothing, and why.
    FileRefused(FileFailure),
    Error(CallError),
}

/// An agent's conversation that can be resumed (S13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    /// `claude`.
    pub agent: String,
    /// What the agent resumes it by: `claude --resume <id>`.
    pub id: String,
    /// Where it ran; it is resumed there.
    pub cwd: WirePath,
    /// The name the agent or the person gave it, else its first prompt —
    /// shortened. Data, not a label.
    pub title: String,
    /// Its last write, in seconds since the Unix epoch.
    pub modified: u64,
    /// The agent's configuration directory, when it is not the default
    /// one: the resume runs with `CLAUDE_CONFIG_DIR` set to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<WirePath>,
    /// The repository its folder is in now, found as a session's `repo`
    /// is (D441): what keeps a conversation of a repository nested in a
    /// project's folder from being filed under that project. Its root as
    /// well as its checkout, so that a worktree of the project's own
    /// repository inside its folder stays the project's. No branch: the
    /// checkout's branch today is not the one the conversation ran on.
    /// `None` outside any repository, and from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<Repo>,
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
    /// The chat of a session this client attached to (D292): the items
    /// from number `first` on, and the live part whole. `reset` starts over —
    /// the first answer to `ChatAttach`, another conversation in the
    /// session, a client fallen behind what is kept.
    Chat {
        session: SessionId,
        #[serde(default, skip_serializing_if = "is_false")]
        reset: bool,
        first: u64,
        items: Vec<ChatItem>,
        live: ChatLive,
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
    /// To the registered GUI: somebody ran `molf DIR` (A1/A4).
    OpenWindow {
        request_id: String,
        #[serde(default)]
        cwd: Option<WirePath>,
    },
    /// To the registered GUI: a click in the tray asks it to show this
    /// (D412).
    ShowInWindow {
        what: crate::tray::InWindow,
    },
    /// To whoever asked with `WatchTrayFeed`: the window's feed, whole
    /// (D411); empty once no window process holds the seat.
    TrayFeed(crate::tray::TrayFeed),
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
    /// The daemon is stopping because it was told to. A client that sees this
    /// does not start a new one (PR16).
    ShuttingDown,
    /// To every subscriber: a part of `DaemonState` other than the list is
    /// different now (D259).
    StateChanged(StateChange),
    /// To every subscriber: a phone was just paired, for the window's
    /// notification (MB4). A phone gets it too and has no use for it.
    DevicePaired {
        device: DeviceInfo,
    },
    /// To whoever opened the pairing window: which one is closed, and why.
    /// A second `OpenPairing` closes the first with `Expired` moments before
    /// it answers with the new code; without the `id` the opener cannot tell
    /// the two apart, and the window took its fresh code for the expired one.
    PairingClosed {
        id: u64,
        reason: PairingClosedReason,
    },
    /// To a connection that asked with `SubscribeDaemonSettings`, whenever
    /// the values of `daemon.json` change: an editor's save or an edit.
    DaemonSettings(DaemonSettingsState),
    /// To a connection that watches the session (`GitWatch`): its
    /// repository looks different now (D300).
    GitStatus {
        session: SessionId,
        state: GitState,
    },
}

/// A restored turn whose continuation was confirmed (D454). The event is
/// unique across daemon runs, so reconnecting cannot repeat a window's toast.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestartedSession {
    pub event: u64,
    pub session: SessionId,
    pub folder: WirePath,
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
    /// What is wrong with the daemon that no call caused and the person
    /// should know about; empty when nothing is.
    pub problems: Vec<DaemonProblem>,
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
    /// The host's Claude Code accounts (D295): to every subscriber, paired
    /// phones included since D340.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Accounts>,
    /// The host's Codex accounts (D370), to the same subscribers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_accounts: Option<Accounts>,
    /// The host's integrations (D400): to every subscriber, phones
    /// included — what a client offers to publish to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrations: Option<Vec<IntegrationInfo>>,
    /// Successful continuations from this daemon's restore, including before subscription.
    /// Boxed to keep replies carrying other variants small.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted: Option<Box<Vec<RestartedSession>>>,
}

impl DaemonState {
    /// One provider's accounts: `accounts` or `codex_accounts`.
    pub fn accounts_of(&self, provider: Provider) -> Option<&Accounts> {
        match provider {
            Provider::Claude => self.accounts.as_ref(),
            Provider::Codex => self.codex_accounts.as_ref(),
        }
    }
}

/// The parts of `DaemonState` that are different now, each whole; `None` is
/// a part that is not. One message, not one per part: daemon.json reread
/// may change several at once, and each client takes in what it shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StateChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problems: Option<Vec<DaemonProblem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// To a paired phone only, as in `DaemonState`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_keys: Option<Vec<Vec<ExtraKey>>>,
    /// To every subscriber, as in `DaemonState`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Accounts>,
    /// To every subscriber, as in `DaemonState`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_accounts: Option<Accounts>,
    /// To every subscriber, as in `DaemonState`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrations: Option<Vec<IntegrationInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted: Option<Vec<RestartedSession>>,
}

impl StateChange {
    pub fn is_empty(&self) -> bool {
        *self == StateChange::default()
    }

    /// A change of one provider's accounts.
    pub fn of_accounts(provider: Provider, accounts: Accounts) -> Self {
        match provider {
            Provider::Claude => StateChange { accounts: Some(accounts), ..Default::default() },
            Provider::Codex => StateChange { codex_accounts: Some(accounts), ..Default::default() },
        }
    }

    /// One provider's accounts, when this change has them.
    pub fn accounts_of(&self, provider: Provider) -> Option<&Accounts> {
        match provider {
            Provider::Claude => self.accounts.as_ref(),
            Provider::Codex => self.codex_accounts.as_ref(),
        }
    }
}

/// A code and its data; the words are the window's (L5). `detail` is what
/// the operating system or the parser said, verbatim and untranslated: for
/// an explicitly opened "details", never the label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DaemonProblem {
    /// An entry of `net.listen` in daemon.json is not listened on: a
    /// wildcard, a spelling that is neither `<interface>:<port>` nor
    /// `<ip>:<port>`, or a port that is taken (MB5). The other entries
    /// are served.
    NetListen { listen: String, detail: String },
    /// The daemon's own key or certificate under `net/` cannot be read.
    /// It is not replaced — a new key would unpair every phone at once —
    /// and nothing is listened on until it is readable again.
    NetIdentity { path: WirePath, detail: String },
}
