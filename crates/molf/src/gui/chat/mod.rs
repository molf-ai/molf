//! Writing to an agent without typing into its terminal (D291): the field
//! that sends a message whole (`compose`), under the terminal or at the foot
//! of the chat; and the agent's conversation as a chat in place of its
//! terminal (`view`, D292, D293).

pub mod compose;
pub mod view;
