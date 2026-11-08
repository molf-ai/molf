//! The one scale everything molf tells a person beside a terminal is
//! coloured and placed by (D342): not how bad it is, but what the person has
//! to do about it. A daemon's condition travels with it; a client's own
//! entries use the same four.

use serde::{Deserialize, Serialize};

/// What the person has to do about it. Ordered by urgency: the most urgent
/// of several is their maximum, and a list puts it first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Nothing: a fact, true while it is (waiting for a link, an update
    /// ready), or news that goes by itself.
    Note,
    /// Work under way, to watch or to stop; when it ends well, its result
    /// says so and the entry goes.
    Progress,
    /// Only the person can settle it; it stays while its cause does.
    Action,
    /// A try that did not work: to try again or to close.
    Failure,
}
