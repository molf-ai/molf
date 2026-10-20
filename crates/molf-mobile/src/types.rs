//! The records Kotlin sees (MB1), and how each is made from what the
//! protocol carries. Nothing here holds state.

use molf_client::View;
use molf_proto::{AgentState, CursorShape, ExtraKey, SessionInfo, Theme};
use serde::{Deserialize, Serialize};

use crate::showing::Showing;

/// The phone's one theme, Tokyo Night (spec/mobile.md, D335): the window's
/// own default, so a session reads the same on the desk and in the hand —
/// its text and background, and the sixteen ANSI colours the window ships
/// with that theme (`THEME_PALETTES` in `molf/src/gui/look.rs`). Screens
/// arrive with their colours by name, and this is what the phone makes of
/// them (T11); a daemon is told of it so that a program started from the
/// phone hears it has a dark background.
pub(crate) const THEME: Theme = Theme {
    fg: 0xc0caf5,
    bg: 0x1a1b26,
    ansi: [
        0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6, //
        0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
    ],
};

/// One run of cells of a screen row (PR3), its colours in RGB: `None` is
/// the screen's own `fg` or `bg`. `cells`: 0 narrow, 1 wide, 2 one
/// cluster, 3 one wide cluster.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SpanSnapshot {
    pub text: String,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub attrs: u8,
    pub cells: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RowSnapshot {
    pub spans: Vec<SpanSnapshot>,
}

/// `shape`: 0 the interface's own, 1 block, 2 bar, 3 underline.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CursorSnapshot {
    pub col: u16,
    pub row: u16,
    pub shape: u8,
    pub blink: bool,
}

/// Where the terminal view draws from (T7): the absolute row at its top
/// edge, and the part of that row already scrolled past, `0.0..1.0`.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct ScrollPosition {
    pub top: u64,
    pub fraction: f32,
}

/// The phone's copy of a screen, whole: what the terminal view draws.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ScreenSnapshot {
    pub generation: u64,
    pub cols: u16,
    /// The rows the phone holds, from `first_row` on: the daemon's viewport
    /// (`scroll_offset`, `scroll_len` rows) and the overscan around it. A
    /// row the phone does not hold is empty.
    pub rows: Vec<RowSnapshot>,
    pub first_row: u64,
    /// Where the picture is now; the view moves it on from here itself
    /// while a finger is on it.
    pub position: ScrollPosition,
    pub cursor: Option<CursorSnapshot>,
    /// The text and background: the phone's own, or the program's where it
    /// set them (OSC 10/11).
    pub fg: u32,
    pub bg: u32,
    pub scroll_total: u64,
    pub scroll_offset: u64,
    pub scroll_len: u64,
    /// The program has a mouse mode on: swipes are the program's (D107).
    pub mouse: bool,
}

/// A selection by absolute rows: its first and last cell, inclusive, in
/// reading order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct SelectionSnapshot {
    pub start_row: u64,
    pub start_col: u16,
    pub end_row: u64,
    pub end_col: u16,
}

impl From<(molf_proto::Pos, molf_proto::Pos)> for SelectionSnapshot {
    fn from((start, end): (molf_proto::Pos, molf_proto::Pos)) -> Self {
        Self { start_row: start.row, start_col: start.col, end_row: end.row, end_col: end.col }
    }
}

/// A key of the rows (MB6): its name as daemon.json writes it, what a
/// swipe up types, and what a tap is — the interface draws it and holds the
/// modifiers, and hands the rest to `Core::extra_key`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExtraKeyInfo {
    pub key: String,
    pub popup: Option<String>,
    pub role: KeyRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KeyRole {
    /// A key the engine knows by name: `ESC`, `PGUP`, `F1`.
    Engine,
    /// Types its own name: `/`, `-`.
    Text,
    /// Holds for the next key, tapped or typed. The bits of `Core::key`.
    Ctrl,
    Alt,
    Shift,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExtraKeyRow {
    pub keys: Vec<ExtraKeyInfo>,
}

/// Whether to wait or to act (D254, D260): `molf_core::status::Kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HostKind {
    Connected,
    NotConnected,
    ActionNeeded,
}

/// Why, of the reasons the phone's line can have. The core's others are the
/// window's (`ssh`, a server put there, a seat at this machine's daemon)
/// and never come to the phone; they are said as out of reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HostReason {
    Connected,
    /// A try is under way.
    Connecting,
    /// Out of reach between tries, or let go in the background.
    Away,
    /// The daemon answered and would not let this phone in: it is no
    /// longer paired there (D250). Not tried again until Pair again.
    NotPaired,
}

/// The one thing to do, of what the phone can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HostAction {
    TryAgain,
    PairAgain,
}

/// How a host stands, as the core decides it (`molf_core::status`):
/// the interface only words and draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct HostStatus {
    pub kind: HostKind,
    pub reason: HostReason,
    pub action: Option<HostAction>,
}

impl HostStatus {
    /// A host with no link yet: out of reach, and a tap tries now.
    pub const NO_LINK: Self =
        Self { kind: HostKind::NotConnected, reason: HostReason::Away, action: Some(HostAction::TryAgain) };
}

impl From<molf_core::status::Standing> for HostStatus {
    fn from(standing: molf_core::status::Standing) -> Self {
        use molf_core::status::{Action, Kind, Reason};
        let kind = match standing.kind {
            Kind::Connected => HostKind::Connected,
            Kind::NotConnected => HostKind::NotConnected,
            Kind::ActionNeeded => HostKind::ActionNeeded,
        };
        let reason = match standing.reason {
            Reason::Connected => HostReason::Connected,
            // The phone says every try as it makes it, the retries of a
            // host out of reach too (its words since MB7).
            Reason::Connecting | Reason::Retrying => HostReason::Connecting,
            Reason::NotLetIn => HostReason::NotPaired,
            _ => HostReason::Away,
        };
        // Starting a daemon and replacing one are the window's: done over
        // `ssh`, which the phone has not.
        let action = standing.action.and_then(|action| match action {
            Action::Retry => Some(HostAction::TryAgain),
            Action::Pair => Some(HostAction::PairAgain),
            Action::Start | Action::Restart => None,
        });
        Self { kind, reason, action }
    }
}

/// One row of the Hosts screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostInfo {
    /// The fingerprint, 64 hex digits: the id everywhere.
    pub id: String,
    pub name: String,
    pub addrs: Vec<String>,
    pub status: HostStatus,
    pub sessions: u32,
    /// Sessions whose agent waits for an answer and has not been seen.
    pub waiting: u32,
    /// Its daemon has voice input on (V8).
    pub voice: bool,
    /// Chosen under Runs on in the phone's settings (D214).
    pub voice_host: bool,
    /// A dictation could be heard there now: voice on, and on the line
    /// (`molf_core::provider::Candidate::serves`).
    pub hears: bool,
}

/// The line under Runs on (D214, D255): what the choice means now, as the
/// core decides it (`molf_core::provider::Choice`); the interface only
/// words it. A host by the name it shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RunsOn {
    /// Nothing chosen: the session's host, or the first that hears.
    Automatic,
    /// Chosen, and it hears.
    There { name: String },
    /// Chosen, and molf cannot reach it now.
    Away { name: String },
    /// Chosen, on the line, with dictation off there.
    Off { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AgentDot {
    Present,
    Working,
    Waiting,
    Done,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentRow {
    pub name: String,
    pub state: AgentDot,
    pub seen: bool,
    /// What it waits for, as its adapter put it (`AgentInfo::what`): data
    /// to show, not a label. Defaulted so that a record made by name in
    /// Kotlin before it existed still compiles.
    #[uniffi(default)]
    pub what: Option<String>,
    #[uniffi(default = 0)]
    pub background: u16,
}

/// One row of the Sessions screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionRow {
    pub id: u64,
    pub incarnation: u32,
    pub name: String,
    pub cwd: String,
    pub pinned: bool,
    pub running: bool,
    pub agent: Option<AgentRow>,
    // The fields below came after the Android app was written: last, each
    // with a default, so that its records made in tests still compile.
    /// The terminal's title as the program set it (OSC 0/2); empty when it
    /// set none.
    #[uniffi(default)]
    pub title: String,
    /// The name of the repository its folder is in (S12): its main
    /// checkout's folder name, the same for every worktree of it.
    #[uniffi(default)]
    pub project: Option<String>,
    /// The branch of the checkout it is in; none when detached.
    #[uniffi(default)]
    pub branch: Option<String>,
    /// The linked worktree it is in, by the name the window shows under
    /// the project (`molf_core::projects::worktree_name`); `None` in the
    /// main checkout or outside a repository.
    #[uniffi(default)]
    pub worktree: Option<String>,
    #[uniffi(default)]
    pub queued: Vec<QueuedMessage>,
    #[uniffi(default)]
    pub last_reply: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuedMessage {
    pub id: u64,
    pub preview: String,
    pub delivery_failed: bool,
}

/// A folder of the list as the phone shows it (S12): a repository and its
/// rows, or the rows in none.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionGroup {
    /// The repository's folder name; `None` for the rows in no repository.
    pub project: Option<String>,
    /// The repository's folder, from `~` as the rows' folders read.
    pub folder: Option<String>,
    /// The same folder whole, as `spawn_in` takes it.
    pub root: Option<String>,
    pub rows: Vec<SessionRow>,
}

/// A session as the phone names it (D210): its host's fingerprint and
/// that host's id — the key of the phone's order and lists. Its own
/// type, not `molf_layout::SessionId`, whose host is a number the
/// window gives out; and not the wire's, which names no host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "(String, u64)", into = "(String, u64)")]
pub struct SessionId {
    pub host: String,
    pub id: u64,
}

impl SessionId {
    pub fn new(host: impl Into<String>, id: u64) -> Self {
        SessionId { host: host.into(), id }
    }
}

// Kept in the blob as the pair it was before it had a name: an order that
// does not read would take the identity down with it (`Stored::load`).
impl From<(String, u64)> for SessionId {
    fn from((host, id): (String, u64)) -> Self {
        SessionId { host, id }
    }
}

impl From<SessionId> for (String, u64) {
    fn from(key: SessionId) -> Self {
        (key.host, key.id)
    }
}

impl molf_core::sessions::Key for SessionId {
    type HostId = String;
    fn new(host: String, id: molf_proto::SessionId) -> Self {
        SessionId { host, id: id.0 }
    }
    fn host(&self) -> String {
        self.host.clone()
    }
    fn id(&self) -> molf_proto::SessionId {
        molf_proto::SessionId(self.id)
    }
}

/// What home shows (D149, spec/remote.md RM16): one host's sessions,
/// or every host's, a section each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum Current {
    /// Every host: only while there are two or more.
    All,
    /// One host, by its fingerprint.
    Host { id: String },
}

impl Current {
    /// The host home shows (D149): the one asked for, else the one
    /// kept, else the first — each only while it still stands: a host
    /// still paired, "all" while there are two or more to put together.
    /// `None` only while nothing is paired.
    pub fn resolve(wanted: Option<Current>, kept: Option<Current>, hosts: &[String]) -> Option<Current> {
        let stands = |c: &Current| c.stands(hosts);
        wanted
            .filter(stands)
            .or_else(|| kept.filter(stands))
            .or_else(|| hosts.first().map(|id| Current::Host { id: id.clone() }))
    }

    /// Whether it can be shown among `hosts`: a host still paired,
    /// "all" while there are two or more to put together. The sheet offers
    /// "All hosts" by the same rule.
    pub fn stands(&self, hosts: &[String]) -> bool {
        match self {
            Current::All => hosts.len() > 1,
            Current::Host { id } => hosts.contains(id),
        }
    }
}

/// What Stop does to a session (S2): `molf_core`'s answer, as Kotlin sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Stop {
    /// An agent ends with it: the person is asked first, and a yes ends
    /// this incarnation — not a shell that replaced it meanwhile.
    Ask { incarnation: u32 },
    /// It ends at once.
    Kill { incarnation: u32 },
}

impl From<molf_core::sessions::Stop> for Stop {
    fn from(stop: molf_core::sessions::Stop) -> Self {
        match stop {
            molf_core::sessions::Stop::Ask { incarnation } => Stop::Ask { incarnation },
            molf_core::sessions::Stop::Kill { incarnation } => Stop::Kill { incarnation },
        }
    }
}

/// A row as the list shows it while one is carried: its section as it was
/// when the carried row was picked up (S3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ShownRow {
    pub id: u64,
    pub pinned: bool,
}

/// What a carried row is over, as the gesture reads it: the geometry is
/// the interface's, the place `carry`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Over {
    /// Another row: before it, or after it with `after`.
    Row { id: u64, after: bool },
    /// The Pinned heading or its empty slot.
    Top,
    /// The line between the sections, the carried row below it or above.
    Line { below: bool },
}

/// Where a carried row stands: its index among the rows with it taken
/// out, and its section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Slot {
    pub index: u32,
    pub pinned: bool,
}

/// Something that did not happen, for the person to hear (D91): what was
/// refused, not the wire's code — the same refusal reads differently for a
/// rename and for a keystroke. The interface finds the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Notice {
    /// The terminal did not take what was typed or pasted.
    InputRejected,
    /// The session is gone: whatever was asked of it.
    NoSuchSession,
    /// The rows moved before the selection was read: nothing was copied
    /// rather than other text (T5).
    SelectionMoved,
    /// The selection could not be read.
    CopyFailed,
    /// The daemon did not rename the session.
    RenameRefused,
    /// The daemon did not take the pin.
    PinRefused,
    /// A new session did not start.
    SpawnFailed,
    /// A dictation: nothing was recognised.
    VoiceNothingHeard,
    /// A dictation: its terminal is gone; the text is the interface's to
    /// keep.
    VoiceTerminalGone,
    /// A dictation: the host has no key for the speech service.
    VoiceNoApiKey,
    /// A dictation: voice input is off on the host.
    VoiceDisabled,
    /// A dictation: longer than one request carries.
    VoiceTooLong,
    /// A dictation: the speech service refused it.
    VoiceRefused,
    /// A dictation: it could not be sent, or no answer came.
    VoiceFailed,
    /// The daemon did not switch the Claude Code account (D341): the
    /// account is gone from the host, or the choice could not be written.
    AccountRefused,
}

impl Notice {
    /// A refusal of `error` to something the person did: a session that
    /// is gone says so whatever was asked of it; anything else is `what`.
    pub fn refused(error: &molf_proto::CallError, what: Notice) -> Notice {
        if error.code == molf_proto::ErrorCode::NoSuchSession { Notice::NoSuchSession } else { what }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
#[uniffi(flat_error)]
pub enum CoreError {
    NotAPairingLink,
    /// No address of the link answered.
    Unreachable,
    /// The daemon refused: the code was used, expired, or wrong.
    PairingRefused,
    Failed,
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::NotAPairingLink => f.write_str("not a pairing link"),
            CoreError::Unreachable => f.write_str("no address answered"),
            CoreError::PairingRefused => f.write_str("the daemon refused the pairing"),
            CoreError::Failed => f.write_str("failed"),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<View> for ScrollPosition {
    fn from(view: View) -> Self {
        Self { top: view.top, fraction: view.fraction }
    }
}

impl From<AgentState> for AgentDot {
    fn from(state: AgentState) -> Self {
        match state {
            AgentState::Present => AgentDot::Present,
            AgentState::Working => AgentDot::Working,
            AgentState::Waiting => AgentDot::Waiting,
            AgentState::Done => AgentDot::Done,
            AgentState::Unknown => AgentDot::Unknown,
        }
    }
}

impl SessionRow {
    /// `home` is the daemon's: the folder reads from `~` as on the desktop.
    pub fn new(s: &SessionInfo, home: Option<&std::path::Path>) -> Self {
        SessionRow {
            queued: s
                .queued
                .iter()
                .map(|m| QueuedMessage { id: m.id, preview: m.preview.clone(), delivery_failed: m.delivery_failed })
                .collect(),
            last_reply: s.last_reply.clone(),
            id: s.id.0,
            incarnation: s.incarnation,
            name: s.name.clone(),
            cwd: s.cwd.display_from(home),
            pinned: s.pinned,
            running: s.lifecycle.is_running(),
            agent: s.agent.as_ref().map(|a| AgentRow {
                name: a.name.clone(),
                state: a.state.into(),
                seen: a.seen,
                what: a.what.clone(),
                background: a.background,
            }),
            title: s.title.clone(),
            project: s
                .repo
                .as_ref()
                .and_then(|repo| repo.root.as_path().file_name())
                .map(|name| name.to_string_lossy().into_owned()),
            branch: s.repo.as_ref().and_then(|repo| repo.branch.clone()),
            worktree: s
                .repo
                .as_ref()
                .filter(|repo| repo.worktree != repo.root)
                .map(|repo| molf_core::projects::worktree_name(repo.worktree.as_path(), repo.root.as_path())),
        }
    }
}

impl KeyRole {
    /// What a name of daemon.json means on a tap.
    pub fn of(name: &str) -> Self {
        match name.to_ascii_uppercase().as_str() {
            "CTRL" => KeyRole::Ctrl,
            "ALT" => KeyRole::Alt,
            "SHIFT" => KeyRole::Shift,
            _ if engine_key(name).is_some() => KeyRole::Engine,
            _ => KeyRole::Text,
        }
    }
}

impl From<&ExtraKey> for ExtraKeyInfo {
    fn from(key: &ExtraKey) -> Self {
        ExtraKeyInfo { key: key.key.clone(), popup: key.popup.clone(), role: KeyRole::of(&key.key) }
    }
}

impl ExtraKeyRow {
    /// The rows as a daemon sends them.
    pub fn rows(rows: &[Vec<ExtraKey>]) -> Vec<ExtraKeyRow> {
        rows.iter().map(|row| ExtraKeyRow { keys: row.iter().map(ExtraKeyInfo::from).collect() }).collect()
    }

    /// The rows of daemon.jsonc's defaults (MB6): a host that has not
    /// sent its own shows these, as a daemon left at its defaults would.
    pub fn defaults() -> Vec<ExtraKeyRow> {
        molf_settings::daemon::Mobile::defaults()
            .extra_keys
            .iter()
            .map(|row| {
                row.iter()
                    .map(|key| ExtraKeyInfo {
                        key: key.key().to_string(),
                        popup: key.popup().map(str::to_string),
                        role: KeyRole::of(key.key()),
                    })
                    .collect()
            })
            .map(|keys| ExtraKeyRow { keys })
            .collect()
    }
}

/// The engine's name of a key of the rows, or `None` for one that types its
/// own text (MB6): the names are Termux's, as daemon.json writes them.
pub fn engine_key(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    let engine = match upper.as_str() {
        "ESC" => "escape",
        "TAB" => "tab",
        "HOME" => "home",
        "END" => "end",
        "PGUP" => "pageup",
        "PGDN" => "pagedown",
        "UP" => "up",
        "DOWN" => "down",
        "LEFT" => "left",
        "RIGHT" => "right",
        "ENTER" => "enter",
        "BKSP" | "BACKSPACE" => "backspace",
        "DEL" => "delete",
        "INS" => "insert",
        _ => {
            let number: u8 = upper.strip_prefix('F')?.parse().ok()?;
            return (1..=25).contains(&number).then(|| format!("f{number}"));
        }
    };
    Some(engine.to_string())
}

impl ScreenSnapshot {
    /// The copy of the screen, whole: the rows the phone holds around the
    /// viewport and where the picture is drawn from now.
    pub fn of(showing: &mut Showing) -> Self {
        let view = showing.view();
        let replica = &showing.replica;
        let screen = &replica.screen;
        let overscan = u64::from(replica.overscan);
        let first_row = screen.scrollback.offset.saturating_sub(overscan);
        let end = screen.scrollback.offset + screen.rows.len() as u64;
        let last = (end + overscan).min(screen.scrollback.total.max(end));
        let theme = THEME.under(screen.fg, screen.bg);
        ScreenSnapshot {
            generation: replica.generation,
            cols: screen.cols,
            rows: (first_row..last)
                .map(|row| RowSnapshot {
                    spans: replica
                        .line_at(row)
                        .map(|line| {
                            line.iter()
                                .map(|span| SpanSnapshot {
                                    text: span.text.clone(),
                                    fg: span.fg.map(|fg| theme.rgb(fg)),
                                    bg: span.bg.map(|bg| theme.rgb(bg)),
                                    attrs: span.attrs,
                                    cells: match span.cells {
                                        molf_proto::Cells::Narrow => 0,
                                        molf_proto::Cells::Wide => 1,
                                        molf_proto::Cells::Cluster { wide: false } => 2,
                                        molf_proto::Cells::Cluster { wide: true } => 3,
                                    },
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect(),
            first_row,
            position: view.into(),
            cursor: match screen.cursor {
                molf_proto::Cursor::Hidden => None,
                molf_proto::Cursor::Shown { at, shape, blink } => Some(CursorSnapshot {
                    col: at.col,
                    row: at.row,
                    shape: match shape {
                        None => 0,
                        Some(CursorShape::Block) => 1,
                        Some(CursorShape::Bar) => 2,
                        Some(CursorShape::Underline) => 3,
                    },
                    blink,
                }),
            },
            fg: theme.fg,
            bg: theme.bg,
            scroll_total: screen.scrollback.total,
            scroll_offset: screen.scrollback.offset,
            scroll_len: screen.scrollback.len,
            mouse: screen.mouse,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mobile_row_keeps_the_ready_state_and_background_count() {
        let mut info: molf_proto::SessionInfo = serde_json::from_value(serde_json::json!({
            "id": 1, "incarnation": 1, "name": "build", "cwd": "/app", "title": "",
            "cols": 80, "rows": 24, "lifecycle": {"state": "running"}
        }))
        .unwrap();
        info.agent = Some(molf_proto::AgentInfo {
            name: "claude".into(),
            state: AgentState::Done,
            background: 2,
            what: None,
            seen: true,
        });
        let row = SessionRow::new(&info, None);
        let agent = row.agent.unwrap();
        assert_eq!(agent.state, AgentDot::Done);
        assert_eq!(agent.background, 2);
    }

    /// A session's name is kept as the pair it was kept as before it had
    /// one: the order of an earlier blob reads back.
    #[test]
    fn a_session_id_is_kept_as_a_pair() {
        let key = SessionId::new("ab", 3);
        assert_eq!(serde_json::to_value(&key).unwrap(), serde_json::json!(["ab", 3]));
        assert_eq!(serde_json::from_value::<SessionId>(serde_json::json!(["ab", 3])).unwrap(), key);
    }

    #[test]
    fn a_name_of_the_rows_is_a_key_a_text_or_a_modifier() {
        assert_eq!(engine_key("ESC").as_deref(), Some("escape"));
        assert_eq!(engine_key("pgdn").as_deref(), Some("pagedown"));
        assert_eq!(engine_key("F12").as_deref(), Some("f12"));
        assert_eq!(engine_key("F26"), None);
        assert_eq!(engine_key("F"), None);
        assert_eq!(engine_key("/"), None);
        assert_eq!(KeyRole::of("ctrl"), KeyRole::Ctrl);
        assert_eq!(KeyRole::of("UP"), KeyRole::Engine);
        assert_eq!(KeyRole::of("-"), KeyRole::Text);
    }

    /// MB6: before a daemon's rows, daemon.jsonc's, with their roles.
    #[test]
    fn the_default_rows_are_the_daemons_defaults() {
        let rows = ExtraKeyRow::defaults();
        assert_eq!(rows.len(), 2);
        let first = &rows[0].keys;
        assert_eq!((first[0].key.as_str(), first[0].role), ("ESC", KeyRole::Engine));
        assert_eq!((first[2].key.as_str(), first[2].popup.as_deref(), first[2].role), ("-", Some("|"), KeyRole::Text));
        assert_eq!(rows[1].keys[1].role, KeyRole::Ctrl);
    }

    /// D149: the host home shows — asked, else kept, else the first;
    /// "all" only while there are two or more.
    #[test]
    fn the_current_host_falls_back_to_one_that_stands() {
        let host = |id: &str| Current::Host { id: id.into() };
        let two = ["a".to_string(), "b".to_string()];
        assert_eq!(Current::resolve(Some(host("b")), Some(host("a")), &two), Some(host("b")), "asked");
        assert_eq!(Current::resolve(Some(host("x")), Some(host("b")), &two), Some(host("b")), "asked is gone: kept");
        assert_eq!(Current::resolve(None, Some(host("x")), &two), Some(host("a")), "kept is gone: the first");
        assert_eq!(Current::resolve(Some(Current::All), None, &two), Some(Current::All));
        let one = ["a".to_string()];
        assert_eq!(Current::resolve(Some(Current::All), Some(Current::All), &one), Some(host("a")), "all of one");
        assert_eq!(Current::resolve(Some(host("a")), None, &[]), None, "nothing paired");
    }

    /// The phone takes the core's kind and action as they are; of the
    /// reasons it words only its own, and of the actions only what it can
    /// do.
    #[test]
    fn the_phone_draws_the_cores_status() {
        use molf_core::status::{Action, Kind, Level, Reason, Standing};
        let standing =
            |kind, reason, action| Standing { kind, reason, level: Level::Info, action, bar: false, foot: false };
        let status = HostStatus::from(standing(Kind::NotConnected, Reason::Retrying, Some(Action::Retry)));
        assert_eq!(
            status,
            HostStatus {
                kind: HostKind::NotConnected,
                reason: HostReason::Connecting,
                action: Some(HostAction::TryAgain)
            }
        );
        let status = HostStatus::from(standing(Kind::ActionNeeded, Reason::NotLetIn, Some(Action::Pair)));
        assert_eq!((status.reason, status.action), (HostReason::NotPaired, Some(HostAction::PairAgain)));
        let status = HostStatus::from(standing(Kind::ActionNeeded, Reason::OtherBuild, Some(Action::Restart)));
        assert_eq!((status.kind, status.action), (HostKind::ActionNeeded, None), "a restart is the window's");
    }
}
