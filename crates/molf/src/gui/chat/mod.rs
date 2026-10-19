//! Writing to an agent without typing into its terminal (D291): the field
//! that sends a message whole (`compose`) under the terminal; the agent's
//! conversation as a chat in place of its terminal (`view`, D292, D293), with
//! its own composer — the text, the model, the effort, the agent's commands
//! (`composer`, D362, D363) — and the pictures it sends with a message
//! (`pictures`, D361).

pub mod compose;
pub mod composer;
pub mod pictures;
pub mod view;
