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
//!   in [`line::window`] and the phone's background in [`line::phone`];
//! - [`status`] — how a host stands, as a function of its link;
//! - [`sessions`] — every host's sessions as one list, the person's
//!   order and the pin;
//! - [`attention`] — what agents ask of the person: notes and "seen";
//! - [`lists`] — the two above held together: a daemon's news reaches
//!   both through one `apply`;
//! - [`layout`] — the window's windows and tabs against the sessions: the
//!   saved layout restored, a host's list reconciled;
//! - [`window`] — not an automaton: the window's rules over its layout and
//!   its list together — closing a tab, where a new terminal opens, a row
//!   dropped in a strip;
//! - [`hosts`] — the window's other hosts against `hosts` in
//!   its settings, and its own changes to that list;
//! - [`chat`] — a client's copy of one chat and the messages it sent (D292);
//! - [`provider`] — not an automaton: which host carries out a service
//!   that may run anywhere (voice), and whether there is a choice to show;
//! - [`projects`] — not an automaton: which project's folder holds a
//!   session, the list in its groups, and what a project's mark is;
//! - [`accounts`] — not an automaton: what a host's Claude Code accounts
//!   are called, how their limits stand, and which one to offer;
//! - [`worktrees`] — not an automaton: which worktrees of a repository
//!   are old enough to clean up, and why the others are not;
//! - [`upload`] — not an automaton: how much of a file is on its way to a
//!   daemon at once, by the pace its link has shown.
//!
//! No GPUI, UniFFI, threads, sockets or clock here: time comes in as
//! events, and a try's number makes news of an older one stale by type.

pub mod accounts;
pub mod attention;
pub mod chat;
pub mod hosts;
pub mod layout;
pub mod link;
mod list;
pub mod lists;
pub mod order;
pub mod projects;
pub mod provider;
pub mod retry;
pub mod sessions;
pub mod status;
pub mod upload;
pub mod window;
pub mod worktrees;
