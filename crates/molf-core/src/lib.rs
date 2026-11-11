//! What a client of molf decides, apart from how it carries it out (D248,
//! D249). The window (GPUI) and the phone (its own threads behind UniFFI)
//! are executors: they turn what happened to them into events of these
//! automata and carry out the effects that come back, in their order. None
//! of them decides anything of its own about hosts and sessions.
//!
//! Each automaton is small and stands alone — its state, its events, its
//! effects, one `apply`:
//!
//! - [`link`] — the link to one host: tries and their numbers, the pace
//!   of retries — and, held only by the client that has them, the window's
//!   parts (the seat, `ssh`'s questions, a server put there, the name given)
//!   in [`link::window`] and the phone's background in [`link::phone`];
//! - [`status`] — how a host stands, as a function of its link;
//! - [`activity`] — not an automaton: everything a client tells a person
//!   beside a terminal, one list of entries every client draws alike;
//! - [`sessions`] — every host's sessions as one list and the person's
//!   order;
//! - [`attention`] — what agents and programs ask of the person: notes
//!   after their second, "seen", and the mark every client draws;
//! - [`presence`] — when to tell a daemon the person is here, so that only
//!   the device they are at notifies;
//! - [`lists`] — the two above held together: a daemon's news reaches
//!   both through one `apply`;
//! - [`layout`] — the window's windows and tabs against the sessions: the
//!   saved layout restored, a host's list reconciled;
//! - [`window`] — not an automaton: the window's rules over its layout and
//!   its list together — closing a tab, where a new terminal opens, a row
//!   dropped in a strip;
//! - [`hosts`] — the window's other hosts against `hosts` in
//!   its settings, and its own changes to that list;
//! - [`provider`] — not an automaton: which host carries out a service
//!   that may run anywhere (voice), and whether there is a choice to show.
//!
//! No GPUI, UniFFI, threads, sockets or clock here: time comes in as
//! events or arguments, and a try's number makes news of an older one stale
//! by type.

pub mod activity;
pub mod attention;
pub mod hosts;
pub mod layout;
pub mod link;
mod list;
pub mod lists;
pub mod order;
pub mod presence;
pub mod provider;
pub mod retry;
pub mod sessions;
pub mod status;
pub mod window;
