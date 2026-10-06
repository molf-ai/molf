//! The records Kotlin sees (MB1), and how each is made from what the
//! protocol carries. Nothing here holds state.

use molf_proto::{AgentState, Ask, CursorShape, ExtraKey, SessionInfo, View};

use crate::host::Showing;

/// One run of cells of a screen row (PR3). `cells`: 0 narrow, 1 wide, 2
/// one cluster, 3 one wide cluster.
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

/// A terminal's colours as the window's theme gives them (T12): `0xRRGGBB`,
/// and sixteen ANSI colours or none for the engine's own.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Colors {
    pub fg: u32,
    pub bg: u32,
    pub palette: Vec<u32>,
    #[uniffi(default = None)]
    pub cursor: Option<u32>,
    #[uniffi(default = None)]
    pub cursor_text: Option<u32>,
    #[uniffi(default = None)]
    pub selection_bg: Option<u32>,
    #[uniffi(default = None)]
    pub selection_fg: Option<u32>,
}

impl Colors {
    pub(crate) fn palette(&self) -> Option<[u32; 16]> {
        self.palette.as_slice().try_into().ok()
    }

    pub(crate) fn accents(&self) -> molf_proto::Accents {
        molf_proto::Accents {
            cursor: self.cursor,
            cursor_text: self.cursor_text,
            selection_bg: self.selection_bg,
            selection_fg: self.selection_fg,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CustomTheme {
    pub fg: u32,
    pub bg: u32,
    pub palette: Vec<Option<u32>>,
    pub cursor: Option<u32>,
    pub cursor_text: Option<u32>,
    pub selection_bg: Option<u32>,
    pub selection_fg: Option<u32>,
}

impl From<molf_settings::values::GhosttyTheme> for CustomTheme {
    fn from(theme: molf_settings::values::GhosttyTheme) -> Self {
        Self {
            fg: theme.foreground,
            bg: theme.background,
            palette: theme.palette.to_vec(),
            cursor: theme.cursor,
            cursor_text: theme.cursor_text,
            selection_bg: theme.selection_background,
            selection_fg: theme.selection_foreground,
        }
    }
}

/// Something wrong with the daemon that no call caused (the window's
/// problems badge): `kind` is the wire's name (`state_set_aside`, …),
/// `place` the file or the listen entry, `detail` what the system said.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DaemonIssue {
    pub kind: String,
    pub place: String,
    pub detail: String,
}

impl From<&molf_proto::DaemonProblem> for DaemonIssue {
    fn from(problem: &molf_proto::DaemonProblem) -> Self {
        use molf_proto::DaemonProblem as P;
        let (kind, place, detail) = match problem {
            P::StateSetAside { kept_as, detail } => ("state_set_aside", kept_as.display(), detail),
            P::StateUnreadable { path, detail } => ("state_unreadable", path.display(), detail),
            P::StateNotWritten { path, detail } => ("state_not_written", path.display(), detail),
            P::RemoteListen { listen, detail } => ("remote_listen", listen.clone(), detail),
            P::RemoteIdentity { path, detail } => ("remote_identity", path.display(), detail),
            P::RolledBack { path, detail } => ("rolled_back", path.display(), detail),
        };
        DaemonIssue { kind: kind.into(), place, detail: detail.clone() }
    }
}

/// Which of the two files a setting lives in (S1): the window's
/// `settings.json` or the daemon's `daemon.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingsFile {
    Window,
    Daemon,
}

/// A pairing code the window shows (MB4): the link the QR carries, the
/// addresses the phone has to reach, and how long the code lives.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Pairing {
    pub link: String,
    pub addrs: Vec<String>,
    pub expires_in_secs: u64,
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
    pub fg: u32,
    pub bg: u32,
    pub scroll_total: u64,
    pub scroll_offset: u64,
    pub scroll_len: u64,
    /// The program has a mouse mode on: swipes are the program's (D107).
    pub mouse: bool,
    /// A search under way (T8), with its matches on the rows held.
    #[uniffi(default = None)]
    pub search: Option<SearchSnapshot>,
    /// Bells rung since the showing began: a flash when it grows (T19).
    #[uniffi(default = 0)]
    pub bells: u64,
    #[uniffi(default = None)]
    pub cursor_color: Option<u32>,
    #[uniffi(default = None)]
    pub cursor_text: Option<u32>,
    #[uniffi(default = None)]
    pub selection_bg: Option<u32>,
    #[uniffi(default = None)]
    pub selection_fg: Option<u32>,
}

/// A run of cells a search matched, by absolute row; `len` may run on
/// into the next row, where a soft-wrapped line continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CellMatch {
    pub row: u64,
    pub col: u16,
    pub len: u16,
}

/// `found`: `None` while the daemon has not answered, then whether it
/// found anything; `current` is where it scrolled to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchSnapshot {
    pub query: String,
    pub matches: Vec<CellMatch>,
    pub current: Option<CellMatch>,
    pub found: Option<bool>,
}

impl From<molf_proto::search::Match> for CellMatch {
    fn from(m: molf_proto::search::Match) -> Self {
        Self { row: m.row, col: m.col, len: m.len }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum HostState {
    #[default]
    Offline,
    Connecting,
    Connected,
}

/// One row of the Computers screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostInfo {
    /// The fingerprint, 64 hex digits: the id everywhere.
    pub id: String,
    pub name: String,
    pub addrs: Vec<String>,
    pub state: HostState,
    pub sessions: u32,
    /// Sessions whose agent waits for an answer and has not been seen.
    pub waiting: u32,
    /// Sessions whose agent waits, or finished a turn nobody has seen.
    #[uniffi(default = 0)]
    pub needs_you: u32,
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
    #[uniffi(default = None)]
    pub ask: Option<AgentAsk>,
    /// Seconds since the Unix epoch, on the computer's clock.
    #[uniffi(default = None)]
    pub since: Option<u64>,
    #[uniffi(default = false)]
    pub chat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AgentAsk {
    Edit { path: String },
    Run { command: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChatEntry {
    User { number: u64, text: String },
    Assistant { number: u64, text: String },
    Tool { number: u64, name: String, summary: String, output: Option<String>, failed: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DiffMark {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatDiffLine {
    pub mark: DiffMark,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatQuestion {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub detail: Vec<ChatDiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatCommandRow {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatSnapshot {
    pub entries: Vec<ChatEntry>,
    pub streaming: String,
    pub question: Option<ChatQuestion>,
    pub model: Option<String>,
    pub mode: Option<String>,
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
    #[uniffi(default = "")]
    pub title: String,
    /// Not running because its folder is gone (DM13): Retry or another folder.
    #[uniffi(default = false)]
    pub folder_missing: bool,
    /// Not running because the process could not start: why, verbatim.
    #[uniffi(default = None)]
    pub failed: Option<String>,
    #[uniffi(default = None)]
    pub resume: Option<String>,
    #[uniffi(default = None)]
    pub progress: Option<ProgressRow>,
}

/// OSC 9;4 of the program in the session: a bar under its title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ProgressRow {
    pub state: ProgressKind,
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProgressKind {
    Normal,
    Error,
    Indeterminate,
    Paused,
}

impl From<molf_proto::Progress> for ProgressRow {
    fn from(progress: molf_proto::Progress) -> Self {
        let state = match progress.state {
            molf_proto::ProgressState::Normal => ProgressKind::Normal,
            molf_proto::ProgressState::Error => ProgressKind::Error,
            molf_proto::ProgressState::Indeterminate => ProgressKind::Indeterminate,
            molf_proto::ProgressState::Paused => ProgressKind::Paused,
        };
        ProgressRow { state, percent: progress.percent }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkRange {
    pub url: String,
    pub range: CellRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CellRange {
    pub revision: u64,
    pub start_row: u64,
    pub start_col: u16,
    pub end_row: u64,
    pub end_col: u16,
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
            id: s.id.0,
            incarnation: s.incarnation,
            name: s.name.clone(),
            title: s.title.clone(),
            cwd: s.cwd.display_from(home),
            pinned: s.pinned,
            running: s.lifecycle.is_running(),
            folder_missing: s.lifecycle == molf_proto::Lifecycle::MissingCwd,
            resume: s.resume.clone(),
            progress: s.progress.map(ProgressRow::from),
            failed: match &s.lifecycle {
                molf_proto::Lifecycle::Failed { reason } => Some(reason.clone()),
                _ => None,
            },
            agent: s.agent.as_ref().map(|a| AgentRow {
                name: a.name.clone(),
                state: a.state.into(),
                seen: a.seen,
                ask: a.ask.clone().map(|ask| match ask {
                    Ask::Edit(path) => AgentAsk::Edit { path },
                    Ask::Run(command) => AgentAsk::Run { command },
                }),
                since: a.since,
                chat: a.chat,
            }),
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
                                    fg: span.fg,
                                    bg: span.bg,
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
            fg: screen.fg,
            bg: screen.bg,
            cursor_color: screen.accents.cursor,
            cursor_text: screen.accents.cursor_text,
            selection_bg: screen.accents.selection_bg,
            selection_fg: screen.accents.selection_fg,
            scroll_total: screen.scrollback.total,
            scroll_offset: screen.scrollback.offset,
            scroll_len: screen.scrollback.len,
            mouse: screen.mouse,
            search: showing.search.as_ref().map(|search| {
                let rows: Vec<molf_proto::Line> =
                    (first_row..last).map(|row| replica.line_at(row).cloned().unwrap_or_default()).collect();
                SearchSnapshot {
                    query: search.query.clone(),
                    matches: molf_proto::search::visible_matches(&rows, first_row, &search.query)
                        .into_iter()
                        .map(Into::into)
                        .collect(),
                    current: search.current.map(Into::into),
                    found: search.found,
                }
            }),
            bells: showing.bells,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
