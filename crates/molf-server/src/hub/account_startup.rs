//! A move or restore owns startup input until the new prompt or a bounded timeout.

use super::Hub;
use crate::{
    accounts::{same_dir, startup},
    entry::Entry,
    submit,
};
use molf_proto::{CallError, CallResult, RefusedReason};
use molf_session::{Key, Session};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) struct Startup<'a> {
    pub account: &'a Path,
    pub conversation: &'a str,
    pub args: &'a [String],
    pub incarnation: u32,
    pub epoch: u64,
    pub before: &'a str,
}

pub(super) struct Continuation<'a> {
    pub run: &'a str,
    pub account: &'a Path,
    pub incarnation: u32,
    pub epoch: u64,
    pub text: &'static str,
    /// Moves follow the latest choice; a restore resumes its saved account.
    pub require_selected_account: bool,
}

impl Hub {
    pub(super) fn finish_claude_startup(
        &self,
        entry: &Entry,
        session: &Session,
        startup: Startup<'_>,
    ) -> Option<String> {
        let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
        let bypass = startup.args.iter().any(|a| {
            matches!(
                a.as_str(),
                "--dangerously-skip-permissions"
                    | "--allow-dangerously-skip-permissions"
                    | "--permission-mode=bypassPermissions"
            )
        }) || startup.args.windows(2).any(|a| a == ["--permission-mode", "bypassPermissions"]);
        let deadline = Instant::now() + self.timing.move_startup;
        let mut process = None;
        let mut selected = [false; 2];
        let mut accepted = [false; 2];
        let mut stable = None;
        let mut since = Instant::now();
        let mut last_screen = String::new();
        while Instant::now() < deadline {
            if entry.incarnation() != startup.incarnation
                || entry.input_epoch.load(Ordering::Acquire) != startup.epoch
                || !session.is_alive()
            {
                break;
            }
            let front = session.foreground();
            let pid = front.map(|f| f.pid);
            if process.is_none() {
                process =
                    pid.filter(|pid| molf_session::arguments(*pid).is_some_and(|argv| argv.ends_with(startup.args)));
            }
            if process.is_some() && pid == process {
                let screen = startup::screen(session);
                let dialog = startup::dialog(&screen, &cwd, bypass);
                let run = {
                    let meta = entry.meta.lock().unwrap();
                    meta.agent
                        .run()
                        .filter(|run| {
                            molf_agents::run_pid(run).map(|p| p as i32) == process
                                && meta.agent.idle()
                                && meta.agent.conversation().is_some_and(|c| {
                                    c.id == startup.conversation
                                        && crate::accounts::account_of(&c.transcript)
                                            .is_some_and(|dir| same_dir(dir, startup.account))
                                })
                        })
                        .map(str::to_owned)
                };
                let prompt = run.is_some() && startup::prompt(session);
                let observation = (dialog, prompt);
                if stable != Some(observation) || (dialog.is_some() && screen != last_screen) {
                    stable = Some(observation);
                    since = Instant::now();
                }
                last_screen = screen;
                if last_screen != startup.before && since.elapsed() >= Duration::from_millis(300) {
                    if prompt && dialog.is_none() {
                        return run;
                    }
                    if let Some(dialog) = dialog {
                        let index = dialog.consent.index();
                        let key = if accepted[index] {
                            None
                        } else if dialog.selected {
                            accepted[index] = true;
                            Some("enter")
                        } else if !selected[index] {
                            selected[index] = true;
                            Some(dialog.direction)
                        } else {
                            None
                        };
                        if let Some(key) = key {
                            // A second look excludes a frame that changed while
                            // process identity and hooks were being checked.
                            if startup::screen(session) != last_screen {
                                continue;
                            }
                            let _meta = entry.meta.lock().unwrap();
                            if entry.incarnation() != startup.incarnation
                                || entry.input_epoch.load(Ordering::Acquire) != startup.epoch
                            {
                                break;
                            }
                            tracing::info!(session = %entry.id, consent = ?dialog.consent, key, "answering Claude startup consent");
                            if session.input_key(&Key::press(key, 0)).is_err() {
                                break;
                            }
                        }
                    }
                }
            } else if process.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let screen: String = last_screen.chars().take(2048).collect();
        tracing::warn!(session = %entry.id, account = %startup.account.display(), screen = ?screen,
            "Claude startup stopped without a recognized prompt");
        None
    }

    pub(super) fn continue_claude(
        self: &Arc<Self>,
        entry: &Arc<Entry>,
        session: &Arc<Session>,
        continuation: Continuation<'_>,
    ) -> bool {
        let Continuation { run, account, incarnation, epoch, text, require_selected_account } = continuation;
        let target = entry.clone();
        let live = session.clone();
        let run = run.to_string();
        let account = account.to_path_buf();
        let hub = self.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let pasted = AtomicBool::new(false);
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        entry.meta.lock().unwrap().queue.awaiting_turn = true;
        submit::queue(
            &entry.submits,
            submit::Job {
                session: session.clone(),
                text: text.into(),
                attachments: Vec::new(),
                settle: submit::settle(self.timing.submit_settle, text.len()),
                picture_wait: self.timing.submit_picture,
                confirm: Some(self.timing.submit_confirm),
                gate: Some(Box::new(move |write| {
                    let accounts = hub.accounts.claude.shown.lock().unwrap();
                    let meta = target.meta.lock().unwrap();
                    if cancel.load(Ordering::Acquire)
                        || target.incarnation() != incarnation
                        || target.input_epoch.load(Ordering::Acquire) != epoch
                        || meta.agent.run() != Some(run.as_str())
                        || !meta.agent.idle()
                        || (require_selected_account
                            && !same_dir(accounts.account_for(meta.cwd.cwd()).as_path(), &account))
                        || !meta.agent.conversation().is_some_and(|c| {
                            crate::accounts::account_of(&c.transcript).is_some_and(|dir| same_dir(dir, &account))
                        })
                        || (!pasted.load(Ordering::Acquire) && !startup::prompt(&live))
                    {
                        return Err(CallError::refused(RefusedReason::Busy));
                    }
                    write()?;
                    pasted.store(true, Ordering::Release);
                    Ok(())
                })),
                answer: Box::new(move |result| {
                    let _ = send.send(result);
                }),
            },
        );
        let delivered = matches!(receive.recv_timeout(Duration::from_secs(15)), Ok(CallResult::Ok));
        cancelled.store(true, Ordering::Release);
        if !delivered {
            entry.meta.lock().unwrap().queue.awaiting_turn = false;
            tracing::warn!(session = %entry.id, "Claude continuation was not submitted");
        }
        delivered
    }

    pub(super) fn complete_automatic_move(&self, entry: &Entry, to: &Path, continued: bool) {
        let registry = self.registry.lock().unwrap();
        let mut shown = self.accounts.claude.shown.lock().unwrap();
        if let Some(event) = &mut shown.automatic
            && same_dir(event.to.as_path(), to)
            && let Some(moved) = event.moves.iter_mut().find(|m| m.session == entry.id)
        {
            moved.continued = Some(continued);
            registry.tell_changed(&molf_proto::StateChange { accounts: Some(shown.clone()), ..Default::default() });
        }
    }
}
