//! What is true while its cause is (D157, D330): a file that does not read,
//! an address that is taken, a keyring that is locked. A condition is not an
//! event and is not closed by a cross: it goes when whoever makes it stops
//! seeing the cause. Every source sends its whole set each time, and the set
//! replaces the one before.
//!
//! A code and its data, never a sentence (L5, D91): the words are each
//! client's own. What can be done about it is data as well — a remedy names
//! a file, a setting or a command, never a closure — because it comes over
//! the wire from a daemon, and a daemon of another machine must not make a
//! window run whatever it likes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::WirePath;

/// D157's four levels, by what the state means to the person. Ordered:
/// the worst of several is their maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// A fact; nothing to do. Said only beside its own setting: never in a
    /// badge or a list of problems (D330).
    Info,
    /// All is well.
    Done,
    /// Something is wrong, and work goes on.
    Attention,
    /// What should be is not.
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    pub kind: ConditionKind,
    /// Decided by whoever makes the condition: it knows what it means.
    pub level: Level,
    /// Which setting it is about; `None` for a capability as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<About>,
    /// What can be done about it, the main one first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remedies: Vec<Remedy>,
}

/// What is wrong, with its facts. `detail` is what the operating system or
/// a parser said, verbatim and untranslated: for an explicitly opened
/// "details", never the label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConditionKind {
    /// An entry of `net.listen` in daemon.json is not listened on: a
    /// wildcard, a spelling that is neither `<interface>:<port>` nor
    /// `<ip>:<port>`, or a port that is taken (MB5). The other entries
    /// are served. `listen` is the address that was tried, or the entry
    /// itself when it never became one.
    NetListen { listen: String, detail: String },
    /// The daemon's own key or certificate under `net/` cannot be read.
    /// It is not replaced — a new key would unpair every phone at once —
    /// and nothing is listened on until it is readable again.
    NetIdentity { path: WirePath, detail: String },
    /// Sessions kept by holders that need a newer daemon than this one
    /// (`min_daemon`, D313). They are left running, unseen here, for a
    /// daemon that can read them; none is ended over its version.
    NewerSessions { count: u32 },
    /// Something in `daemon.json` could not be applied (C3); `about` says
    /// where.
    Config { problem: ConfigProblem },
    /// Output history is wanted, the machine has a desktop, and there is no
    /// keyring to keep its key in (D329, D330).
    HistoryNoKeyring,
    /// The keyring is there and locked: nothing is written until it is
    /// opened.
    HistoryKeyringLocked,
    /// The keyring answered with an error of its own.
    HistoryKeyringFailed { detail: String },
    /// Sessions could not be written to disk — a full disk, no permission,
    /// a file another program holds: what is on disk is older than what is
    /// on screen. Gone once a write passes again (restore.md, step 3).
    HistoryNotWritten { detail: String },
}

/// A problem of a settings file as data — the kinds `daemon.json` can have
/// (`molf_settings::ProblemKind`, whose `keymap.json` kinds never travel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConfigProblem {
    /// The file is there and could not be read; the last valid values stay.
    Read {
        detail: String,
    },
    /// The text is not JSONC; the last valid values stay.
    Syntax {
        detail: String,
    },
    NotAnObject,
    /// A key nothing reads, kept in the file.
    UnknownKey {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        near: Option<String>,
    },
    /// A section of an earlier molf, under its new name now (D209).
    Renamed {
        key: String,
        now: String,
    },
    /// A value of the wrong type or out of range; the key keeps its last
    /// valid value.
    BadValue {
        key: String,
        detail: String,
    },
    Unrepairable,
}

/// The setting a condition is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub file: ConfigFile,
    /// The path of the key, as an edit writes it: `["sessions",
    /// "keep_output"]`. An element of a list is named by its value:
    /// `["net", "listen", "wlan0:7600"]`. Empty is the file as a whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key: Vec<String>,
    /// Where in the file, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<FilePlace>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFile {
    Settings,
    Keymap,
    /// `daemon.json` of the host the condition came from.
    Daemon,
}

/// 1-based, columns counted in characters — what an editor shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePlace {
    pub line: u32,
    pub column: u32,
}

/// One thing the person can do about a condition. The label is the
/// client's, by the kind of remedy — or the command's own name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "remedy", rename_all = "snake_case")]
pub enum Remedy {
    /// The file of `about` in an editor (C5).
    OpenFile,
    /// The settings window, on the page and the row of `about`.
    ShowSetting,
    /// Write `value` at `key` of the file of `about` — on the host the
    /// condition came from, for `daemon.json`; `None` takes the key out, back
    /// to its default. The condition is not taken away by the client: it
    /// goes once its source has read the file again.
    Set {
        key: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        label: SetLabel,
    },
    /// A command of the registry (`daemon::UnlockKeyring`), on the host the
    /// condition came from: its name and its meaning are the command's own.
    Command {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<Value>,
    },
}

/// What a `Set` says on its button: a short closed list, so that a daemon
/// cannot put words of its own on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetLabel {
    TurnOff,
}
