//! "Remove worktree…" (D317): first what would be lost — changes not
//! committed, commits not pushed, the sessions working there, whether the
//! branch goes too — as the host's daemon says it (`WorktreeState`); then
//! the removal by that daemon (`RemoveWorktree`), with "discard changes"
//! the only way past changes; then ten seconds to undo, which makes the
//! worktree again from the commit it was at.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    notification::Notification,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window,
    div, prelude::*,
};
use molf_layout::Place;
use molf_proto::{Call, CallResult, NewWorktree, RemoveWorktree, RemovedWorktree, WirePath, WorktreeState};

use super::refusal;
use crate::gui::{
    scale::scaled_px,
    shell::{self, Shell},
    table::HostId,
};
use crate::t;

/// How long the undo is offered.
pub(crate) const UNDO_FOR: Duration = Duration::from_secs(10);

/// The id of the undo toasts: one per worktree, by its folder.
struct UndoRemoval;

/// Whether the list offers to remove the worktree at `path`, with
/// `sessions` working in it. Claude Code's own worktrees
/// (`.claude/worktrees/*`) are its to clean up — unless the person works in
/// one through flof.
pub(crate) fn removable(path: &Path, sessions: usize) -> bool {
    sessions > 0 || !molf_core::worktrees::claude_own(path)
}

/// What the dialog is doing.
#[derive(PartialEq)]
enum Phase {
    Asking,
    Ready,
    Removing,
    Failed(String),
}

pub(crate) struct RemoveDialog {
    host: HostId,
    path: PathBuf,
    handle: AnyWindowHandle,
    state: Option<WorktreeState>,
    discard: bool,
    phase: Phase,
}

/// The dialog for the worktree at `path` on `host`, in `window`.
pub fn open(host: HostId, path: PathBuf, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let view = cx.new(|cx| {
        let dialog =
            RemoveDialog { host, path: path.clone(), handle, state: None, discard: false, phase: Phase::Asking };
        let me = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            shell.request(host, Call::WorktreeState { path: WirePath::new(&path) }, move |_, result, cx| {
                let _ = me.update(cx, |dialog: &mut RemoveDialog, cx| {
                    match result {
                        CallResult::WorktreeState(state) => {
                            dialog.state = Some(state);
                            dialog.phase = Phase::Ready;
                        }
                        other => dialog.phase = Phase::Failed(refusal(&other)),
                    }
                    cx.notify();
                });
            });
        });
        dialog
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .title(SharedString::from(t!("worktree-remove-title")))
            .w(scaled_px(480., window))
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.child(view.clone()))
    });
}

impl RemoveDialog {
    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &self.state else { return };
        if self.phase == Phase::Removing || state.main || (state.changes > 0 && !self.discard) {
            return;
        }
        self.phase = Phase::Removing;
        cx.notify();
        let request = RemoveWorktree { path: state.path.clone(), discard: self.discard };
        let (me, host, handle) = (cx.weak_entity(), self.host, self.handle);
        shell::later(cx, move |shell, _| {
            shell.request(host, Call::RemoveWorktree(request), move |shell, result, cx| match result {
                CallResult::WorktreeRemoved(removed) => {
                    // Its line goes from the list with it (D332).
                    shell.ask_worktrees(Some(host), true, cx);
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| window.close_dialog(cx));
                        undo_toast(host, removed, handle, cx);
                    })
                }
                other => {
                    let said = refusal(&other);
                    let _ = me.update(cx, |dialog: &mut RemoveDialog, cx| {
                        dialog.phase = Phase::Failed(said);
                        cx.notify();
                    });
                }
            });
        });
    }
}

/// "Removed …" with an Undo for [`UNDO_FOR`], in the window it was removed
/// from.
fn undo_toast(host: HostId, removed: RemovedWorktree, handle: AnyWindowHandle, cx: &mut App) {
    let name = removed.path.as_path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = match (&removed.branch, removed.branch_deleted) {
        (Some(branch), true) => t!("worktree-removed-branch-deleted", name = name.as_str(), branch = branch.as_str()),
        (Some(branch), false) => t!("worktree-removed-branch-kept", name = name.as_str(), branch = branch.as_str()),
        (None, _) => t!("worktree-removed", name = name.as_str()),
    };
    // On no branch, there is nothing to make it again from by name.
    if removed.branch.is_none() {
        let _ = handle.update(cx, |_, window, cx| window.push_notification(Notification::info(text), cx));
        return;
    }
    let id = removed.path.display();
    let undo_id = id.clone();
    let note = Notification::info(text).id1::<UndoRemoval>(SharedString::from(id.clone())).action(move |_, _, _| {
        let (removed, undo_id) = (removed.clone(), undo_id.clone());
        Button::new("worktree-undo")
            .debug_selector(|| "worktree-undo".into())
            .label(t!("worktree-undo"))
            .small()
            .on_click(move |_, window, cx| {
                let removed = removed.clone();
                window.remove_notification1::<UndoRemoval>(SharedString::from(undo_id.clone()), cx);
                shell::later(cx, move |shell, cx| shell.undo_removal(host, removed, cx));
            })
    });
    let _ = handle.update(cx, |_, window, cx| window.push_notification(note, cx));
    cx.spawn(async move |cx| {
        cx.background_executor().timer(UNDO_FOR).await;
        let _ =
            handle.update(cx, |_, window, cx| window.remove_notification1::<UndoRemoval>(SharedString::from(id), cx));
    })
    .detach();
}

/// What makes `removed` again where it was, from the commit it was at — its
/// branch, kept or made again; `None` on no branch.
fn remade(removed: &RemovedWorktree) -> Option<NewWorktree> {
    Some(NewWorktree {
        repo: removed.repo.clone(),
        branch: removed.branch.clone()?,
        base: Some(removed.head.clone()),
        path: Some(removed.path.clone()),
        fetch: false,
        copy_env: true,
        setup: false,
    })
}

impl Shell {
    /// The worktree back where it was, with a terminal in it, so that it is
    /// in the list again. Changes it had that were not committed are not
    /// in any commit, and do not come back.
    pub fn undo_removal(&mut self, host: HostId, removed: RemovedWorktree, _: &mut Context<Self>) {
        let Some(request) = remade(&removed) else { return };
        let window = self.model().active_window();
        self.request(host, Call::CreateWorktree(request), move |shell, result, cx| match result {
            CallResult::WorktreeCreated(made) => {
                shell.ask_worktrees(Some(host), true, cx);
                shell.start_in(host, made.path.as_path().to_path_buf(), None, None, Place::Window(window), cx)
            }
            other => shell.notice(refusal(&other), cx),
        });
    }

    /// The clean-up's undo (D354): each back where it was, one after
    /// another — the repository's locks again — and no terminal in any:
    /// their lines come back by themselves (D332), where a terminal each
    /// would bury the window in tabs.
    pub fn undo_removals(&mut self, host: HostId, mut left: VecDeque<RemovedWorktree>, cx: &mut Context<Self>) {
        let Some(removed) = left.pop_front() else {
            self.ask_worktrees(Some(host), true, cx);
            return;
        };
        let Some(request) = remade(&removed) else { return self.undo_removals(host, left, cx) };
        self.request(host, Call::CreateWorktree(request), move |shell, result, cx| {
            if !matches!(result, CallResult::WorktreeCreated(_)) {
                shell.notice(refusal(&result), cx);
            }
            shell.undo_removals(host, left, cx);
        });
    }
}

impl Render for RemoveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, warning) = (theme.muted_foreground, theme.danger, theme.warning);
        let mono = theme.mono_font_family.clone();
        let home = shell::shell(cx).read(cx).home_of(self.host).map(Path::to_path_buf);
        let shown = WirePath::new(&self.path).display_from(home.as_deref());
        let line = |text: String| div().text_sm().child(SharedString::from(text));
        let mut body = v_flex()
            .debug_selector(|| "worktree-remove".into())
            .gap_3()
            .child(div().text_sm().font_family(mono).text_color(muted).child(SharedString::from(shown)));
        if let Some(state) = &self.state {
            let mut facts = v_flex().gap_1();
            if state.main {
                facts = facts.child(line(t!("worktree-remove-main")).text_color(danger));
            }
            facts = facts.child(match state.changes {
                0 => line(t!("worktree-remove-clean")),
                n => line(t!("worktree-remove-changes", count = n)).text_color(warning),
            });
            facts = facts.child(match state.unpushed {
                None => line(t!("worktree-remove-no-remote")),
                Some(0) => line(t!("worktree-remove-pushed")),
                Some(n) => line(t!("worktree-remove-unpushed", count = n)).text_color(warning),
            });
            if !state.sessions.is_empty() {
                facts = facts.child(line(t!("worktree-remove-sessions", count = state.sessions.len())));
            }
            facts = facts.child(match (&state.branch, state.merged) {
                (Some(branch), true) => line(t!("worktree-remove-branch-merged", branch = branch.as_str())),
                (Some(branch), false) => line(t!("worktree-remove-branch-kept", branch = branch.as_str())),
                (None, _) => line(t!("worktree-remove-detached")),
            });
            body = body.child(facts.debug_selector(|| "worktree-remove-facts".into()));
            if state.changes > 0 && !state.main {
                let me = cx.weak_entity();
                body = body.child(
                    div().debug_selector(|| "worktree-discard".into()).child(
                        Checkbox::new("worktree-discard")
                            .checked(self.discard)
                            .label(t!("worktree-remove-discard"))
                            .on_click(move |checked, _, cx| {
                                let checked = *checked;
                                let _ = me.update(cx, |dialog: &mut RemoveDialog, cx| {
                                    dialog.discard = checked;
                                    cx.notify();
                                });
                            }),
                    ),
                );
            }
        }
        match &self.phase {
            Phase::Asking | Phase::Removing => {
                body = body.child(h_flex().child(Spinner::new().xsmall().color(muted)));
            }
            Phase::Failed(said) => {
                body = body.child(
                    div()
                        .debug_selector(|| "worktree-remove-error".into())
                        .text_sm()
                        .text_color(danger)
                        .child(SharedString::from(said.clone())),
                );
            }
            Phase::Ready => {}
        }
        let allowed = self.phase != Phase::Removing
            && self.state.as_ref().is_some_and(|state| !state.main && (state.changes == 0 || self.discard));
        body.child(
            h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("worktree-remove-cancel")
                        .label(t!("dialog-cancel"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    div().debug_selector(|| "worktree-remove-confirm".into()).child(
                        Button::new("worktree-remove-confirm")
                            .label(t!("worktree-remove-confirm"))
                            .danger()
                            .disabled(!allowed)
                            .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                    ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_s_own_worktrees_are_offered_only_with_sessions_in_them() {
        let claude = Path::new("/home/u/Git/app/.claude/worktrees/wf_12");
        assert!(!removable(claude, 0));
        assert!(removable(claude, 1));
        assert!(removable(Path::new("/home/u/Git/app-fix"), 0));
        assert!(removable(Path::new("/home/u/worktrees/seoffy/839e"), 0));
    }
}
