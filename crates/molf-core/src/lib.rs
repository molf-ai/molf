//! What a client of molf decides, apart from how it carries it out (D248,
//! D249). The window (GPUI) and the phone (its own threads behind UniFFI)
//! are executors: they turn what happened to them into events of these
//! automata and carry out the effects that come back, in their order. None
//! of them decides anything of its own about computers and sessions.
//!
//! Each automaton is small and stands alone — its state, its events, its
//! effects, one `apply`:
//!
//! - [`line`] — the line to one computer: tries and their numbers, the pace
//!   of retries — and, held only by the client that has them, the window's
//!   parts (the seat, `ssh`'s questions, a server put there, the name given)
//!   in [`line::window`] and the phone's background in [`line::phone`];
//! - [`status`] — how a computer stands, as a function of its line;
//! - [`sessions`] — every computer's sessions as one list, the person's
//!   order and the pin;
//! - [`attention`] — what agents ask of the person: notes and "seen";
//! - [`lists`] — the two above held together: a daemon's news reaches
//!   both through one `apply`;
//! - [`layout`] — the window's windows and tabs against the sessions: the
//!   saved layout restored, a computer's list reconciled;
//! - [`window`] — not an automaton: the window's rules over its layout and
//!   its list together — closing a tab, where a new terminal opens, a row
//!   dropped in a strip;
//! - [`computers`] — the window's other computers against `computers` in
//!   its settings, and its own changes to that list;
//! - [`provider`] — not an automaton: which computer carries out a service
//!   that may run anywhere (voice), and whether there is a choice to show.
//!
//! No GPUI, UniFFI, threads, sockets or clock here: time comes in as
//! events, and a try's number makes news of an older one stale by type.

pub mod attention;
pub mod computers;
pub mod layout;
pub mod line;
mod list;
pub mod lists;
pub mod order;
pub mod provider;
pub mod retry;
pub mod sessions;
pub mod status;
pub mod window;
