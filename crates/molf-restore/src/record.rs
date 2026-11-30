//! The open part of a session on disk: what is needed to bring it back
//! without its output, readable by a person who opens the folder.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Bumped when a field changes meaning. A record of another version is not
/// read: there is no compatibility before the first release.
pub const RECORD_VERSION: u32 = 1;

/// A session as it is brought back: the same id (`windows.json` names
/// sessions by it), name and place in the list, its folder and size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub version: u32,
    /// `SessionId`'s number; the folder is named by it in hex, as the id
    /// prints.
    pub id: u64,
    /// The name the person gave, if they gave one; the rest of the naming
    /// ladder is worked out again.
    pub name: Option<String>,
    /// Its place in the session list.
    pub order: u64,
    /// Where its shell was last; a fresh shell starts there (or at home,
    /// when the folder is gone).
    #[serde(with = "path_repr")]
    pub cwd: Option<PathBuf>,
    pub cols: u16,
    pub rows: u16,
    /// When this was written, in seconds since the epoch.
    pub written: i64,
    /// Empty until agents are resumed after a restart: here so that step
    /// does not change the format.
    pub agent: AgentSlot,
}

impl Record {
    pub fn new(id: u64) -> Self {
        Self {
            version: RECORD_VERSION,
            id,
            name: None,
            order: 0,
            cwd: None,
            cols: 80,
            rows: 24,
            written: 0,
            agent: AgentSlot::default(),
        }
    }
}

/// Which agent ran in the session and how to continue its conversation.
/// Written out with nulls rather than left out, so the shape is visible in
/// the file before anything fills it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSlot {
    /// `claude-code`, `codex`, `opencode`.
    pub kind: Option<String>,
    /// The agent's own id for the conversation.
    pub id: Option<String>,
    /// What to type into the fresh shell to continue it.
    pub resume: Option<String>,
}

/// A folder as text when it is UTF-8, and as its bytes when it is not: a
/// Unix path is bytes, and a record that silently lost its folder would
/// bring the shell back at home. The same shape as `molf_proto::WirePath`,
/// without the dependency.
mod path_repr {
    use std::path::PathBuf;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Text(String),
        Bytes { b: Vec<u8> },
    }

    pub fn serialize<S: Serializer>(path: &Option<PathBuf>, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(path) = path else {
            return serializer.serialize_none();
        };
        match path.to_str() {
            Some(text) => Repr::Text(text.to_string()).serialize(serializer),
            None => match bytes_of(path) {
                Some(b) => Repr::Bytes { b }.serialize(serializer),
                None => serializer.serialize_none(),
            },
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<PathBuf>, D::Error> {
        Ok(match Option::<Repr>::deserialize(deserializer)? {
            None => None,
            Some(Repr::Text(text)) => Some(PathBuf::from(text)),
            Some(Repr::Bytes { b }) => path_of(b),
        })
    }

    #[cfg(unix)]
    fn bytes_of(path: &std::path::Path) -> Option<Vec<u8>> {
        use std::os::unix::ffi::OsStrExt;
        Some(path.as_os_str().as_bytes().to_vec())
    }

    /// A Windows path that is not UTF-8 holds unpaired surrogates; rare
    /// enough that such a folder is left out rather than encoded.
    #[cfg(not(unix))]
    fn bytes_of(_: &std::path::Path) -> Option<Vec<u8>> {
        None
    }

    #[cfg(unix)]
    fn path_of(bytes: Vec<u8>) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
    }

    #[cfg(not(unix))]
    fn path_of(_: Vec<u8>) -> Option<PathBuf> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_slot_is_written_out_empty() {
        let json = serde_json::to_value(Record::new(7)).unwrap();
        assert_eq!(json["agent"], serde_json::json!({ "kind": null, "id": null, "resume": null }));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_utf8_survives() {
        use std::os::unix::ffi::OsStringExt;
        let mut record = Record::new(1);
        record.cwd = Some(PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/\xff\xfe".to_vec())));
        let back: Record = serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(back, record);

        record.cwd = Some(PathBuf::from("/home/person/проект"));
        let text = serde_json::to_string(&record).unwrap();
        assert!(text.contains("\"/home/person/проект\""), "{text}");
        assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), record);
    }
}
