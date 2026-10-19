//! An agent's past conversation deleted for good, and the undo (D444).
//!
//! "For good" is a move, not an unlink: the daemon puts the files into a
//! trash of its own, where `RestoreConversation` finds them for as long as
//! the window offers its Undo, and empties what is older than thirty days.

use serde::{Deserialize, Serialize};

use crate::{path::WirePath, session::SessionId};

/// Which conversation `DeleteConversation` deletes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "of", rename_all = "snake_case")]
pub enum WhichConversation {
    /// One `Conversations` listed, named as it said: `claude`, the id, and
    /// the configuration directory when it was not the default one.
    Listed {
        agent: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        config_dir: Option<WirePath>,
    },
    /// The one this session's agent is in now — "Stop and delete": the
    /// process is stopped as `Kill` stops it, and the conversation goes
    /// once its agent has. Only the daemon knows which conversation an
    /// agent is in, so the window names the session, not the conversation.
    Session { session: SessionId, incarnation: u32 },
}

/// What `DeleteConversation` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedConversation {
    /// The conversation's id, as `Conversations` lists it.
    pub id: String,
    /// The trash's name for it: what `RestoreConversation` takes back.
    pub trashed: String,
}

/// Why `DeleteConversation` or `RestoreConversation` did nothing, typed so
/// the window picks its own words (PR8): the answer `ConversationRefused`.
/// What the file system said is quoted data, not ours to translate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum ConversationFailure {
    /// An agent may be in it now: deleting it would pull the file from
    /// under a running agent. A session's agent a hook placed in it; a
    /// Claude Code in a session of its folder that no hook placed in any;
    /// or, by id, a write to its files within the last minute — a Claude
    /// Code the daemon cannot place, outside molf or unheard.
    Running,
    /// No such conversation in the agent's folders, or nothing in the
    /// trash by that name: gone already.
    NotFound,
    /// The agent, the id, the folder or the trash's name is not one the
    /// daemon lists: nothing outside the agent's own folders is touched.
    Outside,
    /// Something is where the conversation would go back to.
    Occupied,
    /// "Stop and delete": the session stopped, and its agent was in no
    /// conversation the daemon knows of — nothing was deleted.
    NoConversation,
    /// "Stop and delete": the session stopped, and its agent had not gone
    /// in time; its conversation is left as it was.
    DidNotStop,
    /// The file system refused: its words.
    Io { said: String },
}
