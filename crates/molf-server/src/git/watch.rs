//! What one connection watches (`GitWatch`, D300): the sessions whose
//! repositories it hears about, looked at on a thread of the connection's
//! own and told only when they look different.
//!
//! Polled, not watched through the file system: a worktree with
//! `node_modules` is more inotify watches than a host allows, and a status
//! is a few milliseconds of git. The pace is the window's choice — what a
//! Changes panel shows every few seconds, the rest for the list's badges
//! less often — and nothing at all is polled while no panel is open, since
//! then the window watches nothing. A session's folder is read at every
//! look: it follows `cd`.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use molf_proto::{GitFailure, GitState, SessionId, Update};

use crate::{contain::contain, hub::Hub, registry::Outbox};

/// How often the session a panel shows is looked at.
const FOCUSED_EVERY: Duration = Duration::from_secs(3);
/// How often the others are, for their badges.
const OTHERS_EVERY: Duration = Duration::from_secs(20);

#[derive(Default)]
struct State {
    sessions: Vec<SessionId>,
    focused: HashSet<SessionId>,
    /// When each session was last looked at, and what it looked like then
    /// — what the connection was last told.
    seen: HashMap<SessionId, (Instant, GitState)>,
    /// To be looked at now, whatever their pace: a commit just changed them.
    now: HashSet<SessionId>,
    running: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

/// The connection's watch. Dropped with the connection, which stops its
/// thread.
#[derive(Default)]
pub struct Watch {
    shared: Arc<Shared>,
}

/// A handle that asks for a look now, for a call's thread that has just
/// changed a repository.
#[derive(Clone)]
pub struct Kicker(Arc<Shared>);

impl Kicker {
    pub fn kick(&self, session: SessionId) {
        let mut state = self.0.state.lock().unwrap();
        if state.sessions.contains(&session) {
            state.now.insert(session);
            self.0.wake.notify_all();
        }
    }
}

impl Watch {
    pub fn kicker(&self) -> Kicker {
        Kicker(self.shared.clone())
    }

    /// What is watched from now on. A session new to the watch is looked at
    /// at once, and its first state told whatever it is.
    pub fn set(&self, hub: &Arc<Hub>, outbox: &Outbox, sessions: Vec<SessionId>, focused: Vec<SessionId>) {
        let mut state = self.shared.state.lock().unwrap();
        let mut all = sessions;
        all.extend(focused.iter().copied());
        all.sort();
        all.dedup();
        state.seen.retain(|session, _| all.binary_search(session).is_ok());
        state.now.retain(|session| all.binary_search(session).is_ok());
        state.sessions = all;
        state.focused = focused.into_iter().collect();
        if !state.running && !state.sessions.is_empty() {
            state.running = true;
            let (hub, outbox, shared) = (hub.clone(), outbox.clone(), self.shared.clone());
            let spawned =
                std::thread::Builder::new().name("git-watch".into()).spawn(move || run(&hub, &outbox, &shared));
            if let Err(error) = spawned {
                tracing::warn!("no thread to watch repositories: {error}");
                state.running = false;
            }
        }
        self.shared.wake.notify_all();
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().closed = true;
        self.shared.wake.notify_all();
    }
}

/// The sessions due a look, and when the next one is due otherwise.
fn due(state: &State, now: Instant) -> (Vec<SessionId>, Option<Instant>) {
    let mut due = Vec::new();
    let mut next: Option<Instant> = None;
    for session in &state.sessions {
        let pace = if state.focused.contains(session) { FOCUSED_EVERY } else { OTHERS_EVERY };
        match state.seen.get(session) {
            Some((at, _)) if !state.now.contains(session) && now < *at + pace => {
                next = Some(next.map_or(*at + pace, |next| next.min(*at + pace)));
            }
            _ => due.push(*session),
        }
    }
    (due, next)
}

/// A look whose reading of git panicked (D343).
fn unread() -> GitState {
    let message = "the daemon could not read what git said".to_string();
    GitState::Failed { failure: GitFailure::Command { program: "git".into(), code: None, message } }
}

fn run(hub: &Arc<Hub>, outbox: &Outbox, shared: &Shared) {
    let mut state = shared.state.lock().unwrap();
    loop {
        if state.closed || state.sessions.is_empty() {
            state.running = false;
            return;
        }
        let (due, next) = due(&state, Instant::now());
        if due.is_empty() {
            let wait = next.map_or(OTHERS_EVERY, |next| next.saturating_duration_since(Instant::now()));
            state = shared.wake.wait_timeout(state, wait).unwrap().0;
            continue;
        }
        state.now.retain(|session| !due.contains(session));
        drop(state);

        // Two tabs in one folder are one look.
        let mut by_folder: HashMap<PathBuf, GitState> = HashMap::new();
        let looked: Vec<(SessionId, Option<GitState>)> = due
            .into_iter()
            .map(|session| {
                let Ok(entry) = hub.find(session) else { return (session, None) };
                let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
                // What git prints, read with no lock held: a shape not
                // foreseen fails this look, not the daemon (D343).
                let look = || super::state(&cwd, super::session_env(hub, &cwd));
                let state = by_folder
                    .entry(cwd.clone())
                    .or_insert_with(|| contain("git-watch", look).unwrap_or_else(unread))
                    .clone();
                (session, Some(state))
            })
            .collect();

        state = shared.state.lock().unwrap();
        let at = Instant::now();
        for (session, looked) in looked {
            // Taken out of the watch while git ran: nobody asked any more.
            if !state.sessions.contains(&session) {
                continue;
            }
            match looked {
                Some(looked) => {
                    let changed = state.seen.get(&session).is_none_or(|(_, before)| *before != looked);
                    if changed {
                        outbox.update(Update::GitStatus { session, state: looked.clone() });
                    }
                    state.seen.insert(session, (at, looked));
                }
                // A session gone from the list: the window's next watch
                // leaves it out; until then it is not looked for again
                // sooner than its pace.
                None => {
                    let before = state.seen.get(&session).map(|(_, s)| s.clone());
                    state.seen.insert(session, (at, before.unwrap_or(GitState::NotARepository)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focused_session_is_due_sooner_and_a_new_one_at_once() {
        let start = Instant::now();
        let (a, b, c) = (SessionId(1), SessionId(2), SessionId(3));
        let mut state = State { sessions: vec![a, b, c], focused: [a].into_iter().collect(), ..State::default() };
        state.seen.insert(a, (start, GitState::NotARepository));
        state.seen.insert(b, (start, GitState::NotARepository));
        let (due_now, next) = due(&state, start + Duration::from_secs(1));
        assert_eq!(due_now, vec![c], "never looked at: at once");
        assert_eq!(next, Some(start + FOCUSED_EVERY));
        let (due_later, _) = due(&state, start + FOCUSED_EVERY);
        assert_eq!(due_later, vec![a, c]);
        state.now.insert(b);
        let (kicked, _) = due(&state, start + Duration::from_secs(1));
        assert_eq!(kicked, vec![b, c], "a kick does not wait for the pace");
    }
}
