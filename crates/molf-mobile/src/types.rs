//! The records Kotlin sees (MB1), and how each is made from what the
//! protocol carries. Nothing here holds state.

use molf_client::View;
use molf_proto::{AgentState, CursorShape, ExtraKey, SessionInfo, Theme};
use serde::{Deserialize, Serialize};

use crate::showing::Showing;

/// The phone's one theme, Ayu Dark (spec/mobile.md): the text and
/// background of the mockup, which Kotlin paints the rest with too, and the
/// sixteen ANSI colours the window derives from the theme file
/// (`molf/src/gui/look.rs`). Screens arrive with their colours by name, and
/// this is what the phone makes of them (T11); a daemon is told of it so
/// that a program started from the phone hears it has a dark background.
pub(crate) const THEME: Theme = Theme {
    fg: 0xd5d2c8,
    bg: 0x0b0e14,
    ansi: [
        0x0d1016, 0xef7177, 0xaad84c, 0xfeb454, 0x5ac1fe, 0xd2a6ff, 0x5a728b, 0xb3b1ad, 0x52514f, 0xc25e64, 0x8bb041,
        0xce9348, 0x4b9ed0, 0xab88d0, 0x4b5e74, 0xffffff,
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

/// A terminal view's grid (MB3, D364): how many cells fit, and what one of
/// them measures.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct Grid {
    pub cols: u16,
    pub rows: u16,
    /// `None` before the view has been laid out: the showing is asked for
    /// at the last size known, and nothing is said of the cell.
    pub cell: Option<CellSize>,
}

/// A cell of the terminal view in the phone's pixels, as the view lays
/// its grid out — fractions and all. The daemon is told it in whole
/// pixels, as a window tells its own (T3a): while the phone is where the
/// typing comes from, programs size their pictures by it.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct CellSize {
    pub width: f32,
    pub height: f32,
}

impl CellSize {
    /// The cell as the wire carries it: whole pixels, never none.
    pub(crate) fn wire(self) -> molf_proto::CellPixels {
        let whole = |side: f32| side.round().clamp(1.0, f32::from(u16::MAX)) as u16;
        molf_proto::CellPixels(whole(self.width), whole(self.height))
    }
}

/// A rectangle of the terminal view in the phone's pixels: `x` from the
/// left edge of the grid, `y` from the top of the first row the snapshot
/// holds (`ScreenSnapshot::first_row`) — the view moves it with its rows.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct PictureRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl From<molf_client::images::place::Rect> for PictureRect {
    fn from(rect: molf_client::images::place::Rect) -> Self {
        Self { x: rect.x, y: rect.y, width: rect.width, height: rect.height }
    }
}

/// Which pass of a frame draws a picture — kitty's rule (T16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PictureLayer {
    /// Under the cells' own backgrounds.
    BelowBackground,
    /// Over the backgrounds, under the text.
    BelowText,
    OverText,
}

impl From<molf_client::images::place::Layer> for PictureLayer {
    fn from(layer: molf_client::images::place::Layer) -> Self {
        use molf_client::images::place::Layer;
        match layer {
            Layer::BelowBackground => Self::BelowBackground,
            Layer::BelowText => Self::BelowText,
            Layer::OverText => Self::OverText,
        }
    }
}

/// What stands where a picture is placed.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum PictureWhat {
    /// The interface holds its copy `picture` (`Listener::picture_arrived`):
    /// drawn stretched over `whole`, and seen only within `shown` — a
    /// placement may show a part of its picture.
    Here { picture: u64, shown: PictureRect, whole: PictureRect },
    /// On its way for long enough to say so: a frame, a pale fill, and a
    /// bar for the `part` of it that came — `None` until the daemon has
    /// said how much there is.
    Coming { part: Option<f32> },
    /// It came and cannot be drawn: an empty frame says a picture belongs
    /// there.
    Unusable,
}

/// One picture on the screen (T16, D364), as a frame draws it. A picture
/// with nothing to draw yet — its first moments on the way — is not among
/// them.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct PictureSnapshot {
    pub layer: PictureLayer,
    /// The cells it covers.
    pub cells: PictureRect,
    pub what: PictureWhat,
}

/// What the viewer draws of the picture opened in it (MB16).
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum ViewedWhat {
    /// The interface holds the copy `picture` of it; the picture itself is
    /// `width` by `height` pixels, whatever the copy kept of them.
    Here { picture: u64, width: u32, height: u32 },
    /// On its way: the `part` of it that came, `None` until the daemon
    /// has said how much there is.
    Coming { part: Option<f32> },
    /// It cannot be shown.
    Unusable,
}

/// The picture a person opened to look at alone (MB16), as the viewer
/// draws it now.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ViewedPicture {
    /// The session whose picture it is, as `picture_view` named it: the
    /// viewer stands over that session's terminal and no other.
    pub host: String,
    pub session: u64,
    /// The picture it is of, as `picture_view` named it: a viewer opened
    /// on another since draws nothing of this.
    pub image: u64,
    pub what: ViewedWhat,
    /// A more detailed copy is on its way for the zoom the viewer is at:
    /// the part of it that came. The copy there is drawn meanwhile.
    pub finer: Option<f32>,
    /// Where the whole picture lies in the viewer, in the phone's pixels
    /// from the viewer's top left corner — fitted as it opens, then as
    /// the gestures left it (`molf_client::images::view`). `None` until
    /// the picture's size and the viewer's are both known.
    pub at: Option<PictureRect>,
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
    /// The pictures standing on the rows held, in the order to draw them
    /// within a layer. None while the phone shows none (`show_images`).
    pub pictures: Vec<PictureSnapshot>,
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
/// swipe up gives, and what each of them is — the interface draws it,
/// holds the modifiers and the keyboard, and hands the rest to
/// `Core::extra_key`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExtraKeyInfo {
    pub key: String,
    pub popup: Option<String>,
    pub role: KeyRole,
    /// What the popup is, by the same names as a key: `HOME` under `←` is
    /// the key, `|` under `-` is typed.
    pub popup_role: Option<KeyRole>,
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
    /// `KEYBOARD`: shows the system keyboard, or hides it. A tap on the
    /// screen of a program with the mouse is its click (MB12), so the
    /// keyboard needs a key of its own there.
    Keyboard,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExtraKeyRow {
    pub keys: Vec<ExtraKeyInfo>,
}

/// Whether to wait or to act (D254, D260): what the core's standing asks
/// of the person (`molf_core::status::Standing::need`).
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
    /// The first seconds of a link lost or not yet made: the quick tries
    /// (D238), or a return from the background. Said only under the host's
    /// name — a short drop is not worth a screen (D342).
    Connecting,
    /// Still out of reach after the quick tries: the screen says so, with
    /// Try now, whether or not a slow try is under way.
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

    /// How the host of `link` stands on the phone.
    pub fn of(link: &molf_core::link::Link) -> Self {
        Self::from_standing(molf_core::status::of(link), quick(link))
    }

    /// `quick`: the link is within its quick tries (`quick`).
    pub(crate) fn from_standing(standing: molf_core::status::Standing, quick: bool) -> Self {
        use molf_core::status::{Action, Kind};
        let kind = match standing.need {
            None => HostKind::Connected,
            Some(Kind::Note | Kind::Progress) => HostKind::NotConnected,
            Some(Kind::Action | Kind::Failure) => HostKind::ActionNeeded,
        };
        // Start, Bring and Reopen are the window's: the phone cannot start
        // a daemon on its host, has no build to bring there and no window
        // to reopen.
        let action = standing.action.and_then(|action| match action {
            Action::Retry => Some(HostAction::TryAgain),
            Action::Pair => Some(HostAction::PairAgain),
            Action::Start | Action::Bring | Action::Reopen => None,
        });
        Self { kind, reason: host_reason(standing.reason, quick), action }
    }
}

/// Whether a link not serving is still in its first seconds: the quick
/// tries a lost link makes before it settles to once a minute (D222,
/// D238). The phone says only "Connecting…" meanwhile; after, the screen
/// is the matter (D342).
pub(crate) fn quick(link: &molf_core::link::Link) -> bool {
    link.tries() < molf_core::retry::QUICK_TRIES
}

/// The core's reason as the phone words it.
pub(crate) fn host_reason(reason: molf_core::status::Reason, quick: bool) -> HostReason {
    use molf_core::status::Reason;
    match reason {
        Reason::Connected => HostReason::Connected,
        // A return from the background tries at once: not worth a screen
        // that would flash by.
        Reason::Connecting | Reason::Paused => HostReason::Connecting,
        // Every try of the first few, and the waits between them, read
        // alike: one line that does not flicker with each try.
        Reason::Retrying | Reason::Away if quick => HostReason::Connecting,
        Reason::NotLetIn => HostReason::NotPaired,
        _ => HostReason::Away,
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
    /// Sessions that wait for the person — an agent's answer, seen or not,
    /// or a program asking (`SessionMark::Waiting`), as the desk counts.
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

/// How a row's dot looks: `molf_core::attention::mark`, the desk's rule,
/// so that the phone and the window say the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SessionMark {
    Rest,
    Working,
    /// An agent waits, or a program asked for a look (D300).
    Waiting,
    /// A finished turn nobody has seen.
    Done,
    /// A failed turn nobody has seen.
    Failed,
}

impl From<molf_core::attention::Mark> for SessionMark {
    fn from(mark: molf_core::attention::Mark) -> Self {
        use molf_core::attention::Mark;
        match mark {
            Mark::Rest => SessionMark::Rest,
            Mark::Working => SessionMark::Working,
            Mark::Waiting => SessionMark::Waiting,
            Mark::Done => SessionMark::Done,
            Mark::Failed => SessionMark::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AgentDot {
    Present,
    Working,
    Waiting,
    Done,
    Failed,
}

/// What a waiting agent needs; the interface names it (D299).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AgentNeedKind {
    Permission,
    Question,
    Auth,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentRow {
    pub name: String,
    pub state: AgentDot,
    pub need: Option<AgentNeedKind>,
    /// The agent's own words: its question, summary or error. Data.
    pub message: Option<String>,
    pub seen: bool,
}

/// A program's own notification (OSC 9, OSC 777, D300), its words as data.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoticeRow {
    /// Empty when the program gave none.
    pub title: String,
    pub body: String,
}

impl From<&molf_proto::ProgramNotice> for NoticeRow {
    fn from(notice: &molf_proto::ProgramNotice) -> Self {
        NoticeRow { title: notice.title.clone(), body: notice.body.clone() }
    }
}

impl From<&molf_proto::AgentInfo> for AgentRow {
    fn from(agent: &molf_proto::AgentInfo) -> Self {
        AgentRow {
            name: agent.name.clone(),
            state: agent.state.into(),
            need: agent.need.map(|need| match need {
                molf_proto::AgentNeed::Permission => AgentNeedKind::Permission,
                molf_proto::AgentNeed::Question => AgentNeedKind::Question,
                molf_proto::AgentNeed::Auth => AgentNeedKind::Auth,
            }),
            message: agent.message.clone(),
            seen: agent.seen,
        }
    }
}

/// One row of the Sessions screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionRow {
    pub id: u64,
    pub incarnation: u32,
    pub name: String,
    pub cwd: String,
    pub running: bool,
    pub agent: Option<AgentRow>,
    /// Its dot; none with neither an agent nor a program's notice.
    pub mark: Option<SessionMark>,
}

/// A session as the phone names it (D210): its host's fingerprint and
/// that host's id — the key of the phone's order and lists. Its own
/// type, not `molf_layout::SessionId`, whose host is a number the
/// window gives out; and not the wire's, which names no host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SessionId {
    pub host: String,
    pub id: u64,
}

impl SessionId {
    pub fn new(host: impl Into<String>, id: u64) -> Self {
        SessionId { host: host.into(), id }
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

/// The host home shows (D149), by fingerprint: the one asked for, else
/// the one kept, else the first — each only while it is still paired.
/// `None` only while nothing is paired.
pub fn current(wanted: Option<String>, kept: Option<String>, hosts: &[String]) -> Option<String> {
    let stands = |id: &String| hosts.contains(id);
    wanted.filter(stands).or_else(|| kept.filter(stands)).or_else(|| hosts.first().cloned())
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
            AgentState::Failed => AgentDot::Failed,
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
            cwd: s.cwd.display_from(home),
            running: s.lifecycle.is_running(),
            agent: s.agent.as_ref().map(AgentRow::from),
            mark: molf_core::attention::mark(s).map(SessionMark::from),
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
            "KEYBOARD" => KeyRole::Keyboard,
            _ if engine_key(name).is_some() => KeyRole::Engine,
            _ => KeyRole::Text,
        }
    }
}

impl ExtraKeyInfo {
    fn new(key: &str, popup: Option<&str>) -> Self {
        ExtraKeyInfo {
            key: key.to_string(),
            popup: popup.map(str::to_string),
            role: KeyRole::of(key),
            popup_role: popup.map(KeyRole::of),
        }
    }
}

impl From<&ExtraKey> for ExtraKeyInfo {
    fn from(key: &ExtraKey) -> Self {
        ExtraKeyInfo::new(&key.key, key.popup.as_deref())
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
            .map(|row| row.iter().map(|key| ExtraKeyInfo::new(key.key(), key.popup())).collect())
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
    /// viewport and where the picture is drawn from now. `pictures` says
    /// what a frame draws of the screen's placements, given the first row
    /// held.
    pub fn of(showing: &mut Showing, pictures: impl FnOnce(&Showing, u64) -> Vec<PictureSnapshot>) -> Self {
        let view = showing.view();
        let replica = &showing.replica;
        let screen = &replica.screen;
        let overscan = u64::from(replica.overscan);
        let first_row = screen.scrollback.offset.saturating_sub(overscan);
        let end = screen.scrollback.offset + screen.rows.len() as u64;
        let last = (end + overscan).min(screen.scrollback.total.max(end));
        let theme = THEME.under(screen.fg, screen.bg);
        ScreenSnapshot {
            pictures: pictures(showing, first_row),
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
        assert_eq!(KeyRole::of("keyboard"), KeyRole::Keyboard);
    }

    /// MB6: before a daemon's rows, daemon.jsonc's, with their roles.
    #[test]
    fn the_default_rows_are_the_daemons_defaults() {
        let rows = ExtraKeyRow::defaults();
        assert_eq!(rows.len(), 2);
        let first = &rows[0].keys;
        assert_eq!((first[0].key.as_str(), first[0].role), ("ESC", KeyRole::Engine));
        assert_eq!((first[2].key.as_str(), first[2].popup.as_deref(), first[2].role), ("-", Some("|"), KeyRole::Text));
        assert_eq!(first[2].popup_role, Some(KeyRole::Text));
        assert_eq!((first[3].key.as_str(), first[3].role), ("KEYBOARD", KeyRole::Keyboard));
        assert_eq!(rows[1].keys[1].role, KeyRole::Ctrl);
        // HOME gave its place to the keyboard and went under ←, as a key.
        let left = &rows[1].keys[3];
        assert_eq!(
            (left.key.as_str(), left.popup.as_deref(), left.popup_role),
            ("LEFT", Some("HOME"), Some(KeyRole::Engine))
        );
    }

    /// D149: the host home shows — asked, else kept, else the first.
    #[test]
    fn the_current_host_falls_back_to_one_that_stands() {
        let id = |id: &str| Some(id.to_string());
        let two = ["a".to_string(), "b".to_string()];
        assert_eq!(current(id("b"), id("a"), &two), id("b"), "asked");
        assert_eq!(current(id("x"), id("b"), &two), id("b"), "asked is gone: kept");
        assert_eq!(current(None, id("x"), &two), id("a"), "kept is gone: the first");
        assert_eq!(current(id("a"), None, &[]), None, "nothing paired");
    }

    /// The phone takes the core's need and action as they are; of the
    /// reasons it words only its own, and of the actions only what it can
    /// do. A link out of reach is "Connecting" through its quick tries and
    /// "Away" after.
    #[test]
    fn the_phone_draws_the_cores_status() {
        use molf_core::status::{Action, Kind, Reason, Standing};
        let standing = |need, reason, action| Standing { need, reason, action };
        let status = HostStatus::from_standing(standing(Some(Kind::Note), Reason::Away, Some(Action::Retry)), true);
        assert_eq!(
            status,
            HostStatus {
                kind: HostKind::NotConnected,
                reason: HostReason::Connecting,
                action: Some(HostAction::TryAgain)
            }
        );
        let status =
            HostStatus::from_standing(standing(Some(Kind::Note), Reason::Retrying, Some(Action::Retry)), false);
        assert_eq!(status.reason, HostReason::Away, "past the quick tries");
        let status =
            HostStatus::from_standing(standing(Some(Kind::Action), Reason::NotLetIn, Some(Action::Pair)), false);
        assert_eq!(
            (status.kind, status.reason, status.action),
            (HostKind::ActionNeeded, HostReason::NotPaired, Some(HostAction::PairAgain))
        );
        let status =
            HostStatus::from_standing(standing(Some(Kind::Action), Reason::OtherBuildKept, Some(Action::Bring)), true);
        assert_eq!((status.kind, status.action), (HostKind::ActionNeeded, None), "a replacement is the window's");
        let status = HostStatus::from_standing(standing(None, Reason::Connected, None), true);
        assert_eq!(status.kind, HostKind::Connected);
    }
}
