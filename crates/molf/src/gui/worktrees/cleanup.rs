//! "Clean up worktrees…" (D354): the old worktrees of a project, each with
//! why — what the host says now, judged by `molf_core::worktrees` (D352) —
//! those whose work is safe elsewhere ticked, those that would lose or stop
//! something shown and not tickable, those that keep their branch anyway
//! shown unticked. "Remove N worktrees" removes the ticked ones one after
//! another the way "Remove worktree…" does (`RemoveWorktree`, D317: a
//! branch only when merged, never with changes), then one toast with an
//! undo for all of them.

use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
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
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::*,
};
use molf_core::worktrees::{Keep, Verdict, Why};
use molf_proto::{Call, CallResult, RemoveWorktree, RemovedWorktree, WirePath};

use super::{card, refusal, remove::UNDO_FOR};
use crate::gui::{
    look,
    scale::{rems_from_px, scaled_px},
    shell::{self, facts::Judged, facts::unix_now},
    table::HostId,
};
use crate::t;

/// The id of the clean-up's undo toast, by the folder it cleaned.
struct UndoCleanup;

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Asking,
    Ready,
    Removing,
    /// Done, with something left: what and why stay on screen.
    Done,
    Failed(String),
}

pub(crate) struct CleanupDialog {
    host: HostId,
    root: PathBuf,
    handle: AnyWindowHandle,
    phase: Phase,
    /// What the sheet offers, as judged when the host answered.
    rows: Vec<Judged>,
    ticked: HashSet<PathBuf>,
    /// The ticked ones not removed yet, while removing.
    queue: VecDeque<Judged>,
    of: usize,
    removed: Vec<RemovedWorktree>,
    /// Worktrees not removed, by name, and why.
    refused: Vec<(String, String)>,
}

/// The sheet for the project whose folder is `root` on `host`, its tools'
/// worktrees too with `all` — as its list shows them — in `window`.
pub fn open(host: HostId, root: PathBuf, all: bool, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let view = cx.new(|cx| {
        let dialog = CleanupDialog {
            host,
            root: root.clone(),
            handle,
            phase: Phase::Asking,
            rows: Vec::new(),
            ticked: HashSet::new(),
            queue: VecDeque::new(),
            of: 0,
            removed: Vec::new(),
            refused: Vec::new(),
        };
        let me = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            // Asked anew whatever is kept: what goes must be judged by
            // what is true now.
            let call = Call::WorktreeFacts { folder: WirePath::new(&root), paths: Vec::new() };
            shell.request(host, call, move |shell, result, cx| {
                let failed = match &result {
                    CallResult::WorktreeFacts(_) => None,
                    other => Some(refusal(other)),
                };
                shell.take_facts(host, &root, result, true, cx);
                let rows: Vec<Judged> = shell
                    .folder_at(host, &root)
                    .map(|folder| shell.judged(&folder, all))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|judged| judged.verdict.listed())
                    .collect();
                let _ = me.update(cx, |dialog: &mut CleanupDialog, cx| {
                    dialog.ticked =
                        rows.iter().filter(|row| row.verdict.offered()).map(|row| row.line.path.clone()).collect();
                    dialog.rows = rows;
                    dialog.phase = failed.map_or(Phase::Ready, Phase::Failed);
                    cx.notify();
                });
            });
        });
        dialog
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .title(SharedString::from(t!("worktree-cleanup-title")))
            .w(scaled_px(520., window))
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.child(view.clone()))
    });
}

/// What a row is called: its branch, else its folder's name.
fn name_of(row: &Judged) -> String {
    row.line.branch.clone().or_else(|| row.facts.branch.clone()).unwrap_or_else(|| {
        row.line.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    })
}

/// Why a row is offered or only shown, in words.
fn why(row: &Judged, default: &str, host: &str) -> String {
    match row.verdict {
        Verdict::Stale(Why::Merged) => t!("worktree-cleanup-merged", base = default),
        Verdict::Stale(Why::Idle { days }) => t!("worktree-cleanup-idle", count = days),
        Verdict::Kept(Keep::Dirty) => t!("worktree-cleanup-dirty", count = row.facts.changes.unwrap_or(1)),
        Verdict::Kept(Keep::Sessions) => t!("worktree-cleanup-sessions"),
        Verdict::Kept(Keep::Unpushed) => t!("worktree-cleanup-unpushed", count = row.facts.unpushed.unwrap_or(1)),
        Verdict::Kept(Keep::UpstreamGone) => t!("worktree-cleanup-gone"),
        Verdict::Kept(Keep::NoRemote) => t!("worktree-cleanup-no-remote"),
        Verdict::Kept(Keep::Unknown) => t!("worktree-cleanup-unknown", host = host),
        Verdict::Fresh | Verdict::Excluded => String::new(),
    }
}

impl CleanupDialog {
    fn toggle(&mut self, path: PathBuf, on: bool, cx: &mut Context<Self>) {
        if on {
            self.ticked.insert(path);
        } else {
            self.ticked.remove(&path);
        }
        cx.notify();
    }

    /// What "Remove" removes: ticked, and allowed to be.
    fn chosen(&self) -> Vec<Judged> {
        self.rows.iter().filter(|row| row.verdict.tickable() && self.ticked.contains(&row.line.path)).cloned().collect()
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Ready {
            return;
        }
        self.queue = self.chosen().into();
        self.of = self.queue.len();
        if self.of == 0 {
            return;
        }
        self.phase = Phase::Removing;
        self.next(cx);
    }

    /// The next one, after the one before is done: git takes the
    /// repository's locks for each, and two at once would refuse each
    /// other.
    fn next(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(row) = self.queue.pop_front() else {
            self.finish(cx);
            return;
        };
        let (me, host) = (cx.weak_entity(), self.host);
        shell::later(cx, move |shell, cx| {
            let (path, name) = (row.line.path.clone(), name_of(&row));
            // A session that started there since would be stopped by the
            // removal (D317): the person did not tick that.
            if shell.working_in(host, &path) > 0 {
                let _ = me.update(cx, |dialog: &mut CleanupDialog, cx| {
                    dialog.refused.push((name, t!("worktree-cleanup-started")));
                    dialog.next(cx);
                });
                return;
            }
            let request = RemoveWorktree { path: WirePath::new(&path), discard: false };
            shell.request(host, Call::RemoveWorktree(request), move |shell, result, cx| {
                let outcome = match result {
                    CallResult::WorktreeRemoved(removed) => {
                        shell.forget_facts(host, &path);
                        Ok(removed)
                    }
                    other => Err(refusal(&other)),
                };
                let _ = me.update(cx, |dialog: &mut CleanupDialog, cx| {
                    match outcome {
                        Ok(removed) => dialog.removed.push(removed),
                        Err(said) => dialog.refused.push((name, said)),
                    }
                    dialog.next(cx);
                });
            });
        });
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let removed = std::mem::take(&mut self.removed);
        let (host, handle, root) = (self.host, self.handle, self.root.clone());
        let stays = !self.refused.is_empty();
        self.phase = Phase::Done;
        shell::later(cx, move |shell, cx| {
            // Their lines go from the list with them (D332).
            shell.ask_worktrees(Some(host), true, cx);
            cx.defer(move |cx| {
                if !stays {
                    let _ = handle.update(cx, |_, window, cx| window.close_dialog(cx));
                }
                if !removed.is_empty() {
                    undo_toast(host, root, removed, handle, cx);
                }
            });
        });
    }
}

/// "Removed N worktrees." with one Undo for all of them, for [`UNDO_FOR`].
fn undo_toast(host: HostId, root: PathBuf, removed: Vec<RemovedWorktree>, handle: AnyWindowHandle, cx: &mut App) {
    let text = t!("worktree-cleanup-done", count = removed.len());
    // One on no branch has nothing to be made again from by name.
    let again: Vec<RemovedWorktree> = removed.into_iter().filter(|removed| removed.branch.is_some()).collect();
    if again.is_empty() {
        let _ = handle.update(cx, |_, window, cx| window.push_notification(Notification::info(text), cx));
        return;
    }
    let id = SharedString::from(root.display().to_string());
    let undo_id = id.clone();
    let note = Notification::info(text).id1::<UndoCleanup>(id.clone()).action(move |_, _, _| {
        let (again, undo_id) = (again.clone(), undo_id.clone());
        Button::new("worktree-cleanup-undo")
            .debug_selector(|| "worktree-cleanup-undo".into())
            .label(t!("worktree-undo"))
            .small()
            .on_click(move |_, window, cx| {
                let again = again.clone();
                window.remove_notification1::<UndoCleanup>(undo_id.clone(), cx);
                shell::later(cx, move |shell, cx| shell.undo_removals(host, again.into(), cx));
            })
    });
    let _ = handle.update(cx, |_, window, cx| window.push_notification(note, cx));
    cx.spawn(async move |cx| {
        cx.background_executor().timer(UNDO_FOR).await;
        let _ = handle.update(cx, |_, window, cx| window.remove_notification1::<UndoCleanup>(id, cx));
    })
    .detach();
}

impl CleanupDialog {
    /// One row: the tick with the worktree's name, why, its last commit
    /// and its folder.
    fn row(&self, row: &Judged, default: &str, host_name: &str, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let chrome = look::Chrome::of(theme);
        let shell = shell::shell(cx).read(cx);
        let path = row.line.path.clone();
        let name = name_of(row);
        let selector = format!("cleanup-{name}");
        let ticked = self.ticked.contains(&path) && row.verdict.tickable();
        let tickable = row.verdict.tickable() && self.phase == Phase::Ready;
        let me = cx.weak_entity();
        let reason = why(row, default, host_name);
        let commit = row.facts.committed.map(|at| card::last_commit(at, unix_now()));
        let shown = WirePath::new(&path).display_from(shell.home_of(self.host));
        let line = |text: String| {
            div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(SharedString::from(text))
        };
        v_flex()
            .gap(rems_from_px(2.))
            .child(
                div().debug_selector(move || selector.clone()).child(
                    Checkbox::new(SharedString::from(format!("cleanup-tick-{name}")))
                        .checked(ticked)
                        .disabled(!tickable)
                        .label(name)
                        .on_click(move |checked, _, cx| {
                            let (checked, path) = (*checked, path.clone());
                            let _ = me.update(cx, |dialog: &mut CleanupDialog, cx| dialog.toggle(path, checked, cx));
                        }),
                ),
            )
            .child(
                v_flex()
                    .pl(rems_from_px(24.))
                    .text_xs()
                    .child(line(reason).text_color(if row.verdict.offered() {
                        chrome.secondary
                    } else {
                        chrome.needs_you
                    }))
                    .child(
                        h_flex()
                            .gap_2()
                            .text_color(chrome.muted)
                            .children(commit.map(|commit| div().flex_none().child(SharedString::from(commit))))
                            .children(row.facts.subject.clone().map(line)),
                    )
                    .child(line(shown).font_family(theme.mono_font_family.clone()).text_color(chrome.muted)),
            )
            .into_any_element()
    }
}

impl Render for CleanupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let shell = shell::shell(cx).read(cx);
        let host_name = shell.host_name(self.host);
        let default = shell.repo_facts(self.host, &self.root).map(|repo| repo.default.clone()).unwrap_or_default();
        let text = |text: String| div().text_sm().child(SharedString::from(text));
        // The rows scroll within what the window leaves: in a short window
        // a fixed height pushed "Remove" out of it.
        let rows_room = (window.viewport_size().height - scaled_px(300., window)).max(scaled_px(160., window));
        let mut body = v_flex().debug_selector(|| "worktree-cleanup".into()).gap_3();
        match &self.phase {
            Phase::Asking => {
                body = body.child(
                    h_flex()
                        .gap_2()
                        .child(Spinner::new().xsmall().color(muted))
                        .child(text(t!("worktree-cleanup-asking", host = host_name.as_str())).text_color(muted)),
                );
            }
            Phase::Failed(said) => {
                body = body
                    .child(text(said.clone()).debug_selector(|| "worktree-cleanup-error".into()).text_color(danger));
            }
            _ if self.rows.is_empty() => {
                body = body.child(text(t!("worktree-cleanup-none")).debug_selector(|| "worktree-cleanup-none".into()));
            }
            _ => {
                let rows: Vec<AnyElement> =
                    self.rows.iter().map(|row| self.row(row, &default, &host_name, cx)).collect();
                body = body.child(text(t!("worktree-cleanup-about")).text_color(muted)).child(
                    v_flex().id("worktree-cleanup-rows").max_h(rows_room).overflow_y_scroll().gap_3().children(rows),
                );
            }
        }
        if self.phase == Phase::Removing {
            let done = self.of - self.queue.len();
            body = body.child(
                h_flex()
                    .debug_selector(|| "worktree-cleanup-progress".into())
                    .gap_2()
                    .child(Spinner::new().xsmall().color(muted))
                    .child(text(t!("worktree-cleanup-removing", done = done, count = self.of)).text_color(muted)),
            );
        }
        if !self.refused.is_empty() {
            let refused = self.refused.iter().map(|(name, said)| {
                text(t!("worktree-cleanup-refused", name = name.as_str(), said = said.as_str())).text_color(danger)
            });
            body = body.child(v_flex().debug_selector(|| "worktree-cleanup-refused".into()).gap_1().children(refused));
        }
        let count = self.chosen().len();
        let footer = if self.phase == Phase::Done {
            h_flex().gap_2().justify_end().child(
                div().debug_selector(|| "worktree-cleanup-close".into()).child(
                    Button::new("worktree-cleanup-close")
                        .label(t!("worktree-cleanup-close"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
        } else {
            h_flex()
                .gap_2()
                .justify_end()
                // Also while removing: the sheet goes, and with it what was
                // not removed yet — the one under way finishes. A host gone
                // meanwhile would otherwise hold the sheet open for good.
                .child(
                    Button::new("worktree-cleanup-cancel")
                        .label(t!("dialog-cancel"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    div().debug_selector(|| "worktree-cleanup-confirm".into()).child(
                        Button::new("worktree-cleanup-confirm")
                            .label(t!("worktree-cleanup-remove", count = count))
                            .danger()
                            .disabled(self.phase != Phase::Ready || count == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                    ),
                )
        };
        body.child(footer)
    }
}
