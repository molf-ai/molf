//! Writing to an agent without typing into its terminal (D290): the field
//! that sends a message whole (`compose`), under the terminal or at the foot
//! of the chat; and the agent's conversation as a chat in place of its
//! terminal (`view`, D291, D292).

pub mod compose;
pub mod view;
