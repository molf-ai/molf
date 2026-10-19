//! "Clean up worktrees…" (D354): the old worktrees of a project, each with
//! why — what the host says now, judged by `molf_core::worktrees` (D352) —
//! those whose work is safe elsewhere ticked, those that would lose or stop
//! something shown and not tickable, those that keep their branch anyway
//! shown unticked. "Remove N worktrees" removes the ticked ones one after
//! another the way "Remove worktree…" does (`RemoveWorktree`, D317: a
//! branch only when merged, never with changes), then one toast with an
//! undo for all of them.
//!
//! The removals run on the shell's side (D427): the sheet only shows them.
//! Closed meanwhile — Cancel, Esc, a click beside it — it stops what was
//! not begun, and what was removed still leaves the list and gets its Undo.

use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    rc::{Rc, Weak},
};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    notification::Notification,
    spinner::Spinner,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, ClickEvent, Context, IntoElement, ParentElement as _,
    SharedString, Styled as _, WeakEntity, Window, div, prelude::*,
};
use molf_core::worktrees::{Keep, Verdict, Why};
use molf_proto::{Call, CallResult, RemoveWorktree, RemovedWorktree, WirePath};

use super::{
    card::{self, Tone},
    refusal,
    remove::UNDO_FOR,
};
use crate::gui::{
    look,
    scale::{rems_from_px, scaled_px},
    shell::{self, Shell, facts::Judged, facts::unix_now},
    table::HostId,
};
use crate::t;

/// The id of the clean-up's undo toast, by the folder it cleaned.
struct UndoCleanup;

/// How a tick that cannot be ticked is drawn: the library's disabled box
/// is all but the same as an enabled one.
const UNTICKABLE: f32 = 0.4;

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Asking,
    Ready,
    /// This many of so many done.
    Removing {
        done: usize,
        of: usize,
    },
    /// Done, with something left: what and why stay on screen.
    Done,
    Failed(String),
}

pub(crate) struct CleanupDialog {
    host: HostId,
    root: PathBuf,
    handle: AnyWindowHandle,
    open: Weak<()>,
    phase: Phase,
    /// What the sheet offers, as judged when the host answered.
    rows: Vec<Judged>,
    ticked: HashSet<PathBuf>,
    /// Worktrees not removed, by name, and why.
    refused: Vec<(String, String)>,
}

/// A clean-up under way: what is left to remove, what was and what was
/// not. It belongs to the chain of calls, not to the sheet, which only
/// shows it.
struct Removal {
    host: HostId,
    root: PathBuf,
    handle: AnyWindowHandle,
    open: Weak<()>,
    left: VecDeque<Judged>,
    of: usize,
    removed: Vec<RemovedWorktree>,
    refused: Vec<(String, String)>,
}

/// The sheet for the project whose folder is `root` on `host`, its tools'
/// worktrees too with `all` — as its list shows them — in `window`.
pub fn open(host: HostId, root: PathBuf, all: bool, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    // Only the active dialog's builder owns this token. Rendered views
    // can outlive a closed dialog, and another dialog can replace it
    // before the next frame; neither means this clean-up is still open.
    let open = Rc::new(());
    let view = cx.new(|cx| {
        let dialog = CleanupDialog {
            host,
            root: root.clone(),
            handle,
            open: Rc::downgrade(&open),
            phase: Phase::Asking,
            rows: Vec::new(),
            ticked: HashSet::new(),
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
        let _open = &open;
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

/// Why a row is offered or only shown, in a few words, and in what colour:
/// safe to go, stopped by something that would be lost, or kept-branch
/// news to weigh (D427). Each says whole what it means: the about line
/// over the rows says what happens to branches.
fn why(row: &Judged, default: &str, host: &str) -> (String, Tone) {
    match row.verdict {
        Verdict::Stale(Why::Merged) => (t!("worktree-cleanup-merged", base = default), Tone::Good),
        Verdict::Stale(Why::Idle { days }) => (t!("worktree-cleanup-idle", count = days), Tone::Good),
        Verdict::Kept(Keep::Dirty) => {
            (t!("worktree-cleanup-dirty", count = row.facts.changes.unwrap_or(1)), Tone::Heed)
        }
        Verdict::Kept(Keep::Sessions) => (t!("worktree-cleanup-sessions"), Tone::Heed),
        Verdict::Kept(Keep::Unpushed) => {
            (t!("worktree-cleanup-unpushed", count = row.facts.unpushed.unwrap_or(1)), Tone::Plain)
        }
        Verdict::Kept(Keep::UpstreamGone) => (t!("worktree-cleanup-gone"), Tone::Plain),
        Verdict::Kept(Keep::NoRemote) => (t!("worktree-cleanup-no-remote"), Tone::Plain),
        Verdict::Kept(Keep::Unknown) => (t!("worktree-cleanup-unknown", host = host), Tone::Plain),
        Verdict::Fresh | Verdict::Excluded => (String::new(), Tone::Quiet),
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
        let left: VecDeque<Judged> = self.chosen().into();
        if left.is_empty() {
            return;
        }
        let of = left.len();
        self.phase = Phase::Removing { done: 0, of };
        cx.notify();
        let run = Removal {
            host: self.host,
            root: self.root.clone(),
            handle: self.handle,
            open: self.open.clone(),
            left,
            of,
            removed: Vec::new(),
            refused: Vec::new(),
        };
        let sheet = cx.weak_entity();
        shell::later(cx, move |shell, cx| run.next(sheet, shell, cx));
    }
}

impl Removal {
    /// The next one, after the one before is done: git takes the
    /// repository's locks for each, and two at once would refuse each
    /// other. With the sheet gone nothing more is begun.
    fn next(mut self, sheet: WeakEntity<CleanupDialog>, shell: &mut Shell, cx: &mut Context<Shell>) {
        let done = self.of - self.left.len();
        let shown = self.open.upgrade().is_some()
            && sheet
                .update(cx, |dialog, cx| {
                    dialog.phase = Phase::Removing { done, of: self.of };
                    cx.notify();
                })
                .is_ok();
        if !shown {
            self.left.clear();
        }
        let Some(row) = self.left.pop_front() else { return self.finish(sheet, shell, cx) };
        let (host, path, name) = (self.host, row.line.path.clone(), name_of(&row));
        // A session that started there since would be stopped by the
        // removal (D317): the person did not tick that.
        if shell.working_in(host, &path) > 0 {
            self.refused.push((name, t!("worktree-cleanup-started")));
            return self.next(sheet, shell, cx);
        }
        let request = RemoveWorktree { path: WirePath::new(&path), discard: false };
        shell.request(host, Call::RemoveWorktree(request), move |shell, result, cx| {
            match result {
                CallResult::WorktreeRemoved(removed) => {
                    shell.forget_facts(host, &path);
                    self.removed.push(removed);
                }
                other => self.refused.push((name, refusal(&other))),
            }
            self.next(sheet, shell, cx);
        });
    }

    /// The list without the removed ones, the sheet closed unless it has
    /// something to say, and one toast with an Undo — the sheet there or
    /// not.
    fn finish(self, sheet: WeakEntity<CleanupDialog>, shell: &mut Shell, cx: &mut Context<Shell>) {
        let Removal { host, root, handle, open, removed, refused, .. } = self;
        // Their lines go from the list with them (D332).
        shell.ask_worktrees(Some(host), true, cx);
        let stays = !refused.is_empty();
        let shown = open.upgrade().is_some()
            && sheet
                .update(cx, |dialog, cx| {
                    dialog.phase = Phase::Done;
                    dialog.refused = refused;
                    cx.notify();
                })
                .is_ok();
        cx.defer(move |cx| {
            // Closing can be followed by a new dialog even between this
            // reply and the deferred update. Never close that new one.
            if shown && !stays && open.upgrade().is_some() {
                let _ = handle.update(cx, |_, window, cx| window.close_dialog(cx));
            }
            if !removed.is_empty() {
                undo_toast(host, root, removed, handle, cx);
            }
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
    /// One row, two lines (D427): the tick, the worktree's name and why it
    /// is offered or not; under them its last commit, how long ago and its
    /// subject. Its folder is the name's tooltip: every one of them is the
    /// repository's folder and the branch.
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
        let (reason, tone) = why(row, default, host_name);
        let commit = row.facts.committed.map(|at| card::ago(at, unix_now()));
        let shown: SharedString = WirePath::new(&path).display_from(shell.home_of(self.host)).into();
        let toggle = {
            let (me, path) = (me.clone(), path.clone());
            move |checked: bool, cx: &mut App| {
                let path = path.clone();
                let _ = me.update(cx, |dialog: &mut CleanupDialog, cx| dialog.toggle(path, checked, cx));
            }
        };
        let label_toggle = toggle.clone();
        h_flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .debug_selector(move || selector.clone())
                    .pt(rems_from_px(2.))
                    // Changes or a session: never removed from here, and
                    // the tick says so before it is tried.
                    .when(!row.verdict.tickable(), |tick| tick.opacity(UNTICKABLE))
                    .child(
                        Checkbox::new(SharedString::from(format!("cleanup-tick-{name}")))
                            .checked(ticked)
                            .disabled(!tickable)
                            .accessibility_label(name.clone())
                            .on_click(move |checked, _, cx| toggle(*checked, cx)),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(rems_from_px(2.))
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .id(SharedString::from(format!("cleanup-name-{name}")))
                                    .min_w(look::name_floor(&name))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_sm()
                                    .text_color(if row.verdict.tickable() { chrome.text } else { chrome.muted })
                                    .when(tickable, |label| label.cursor_pointer())
                                    .tooltip(move |window, cx| Tooltip::new(shown.clone()).build(window, cx))
                                    .on_click(move |_: &ClickEvent, _, cx| {
                                        if tickable {
                                            label_toggle(!ticked, cx)
                                        }
                                    })
                                    .child(SharedString::from(name)),
                            )
                            .child(
                                card::chip(tone, &chrome)
                                    .debug_selector(|| "cleanup-reason".into())
                                    .flex_shrink(1.)
                                    .min_w_0()
                                    .h_auto()
                                    .min_h(rems_from_px(18.))
                                    .whitespace_normal()
                                    .child(div().min_w_0().child(SharedString::from(reason))),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(rems_from_px(6.))
                            .min_w_0()
                            .text_xs()
                            .text_color(chrome.muted)
                            .children(commit.map(|commit| div().flex_none().child(SharedString::from(commit))))
                            .children(row.facts.subject.clone().map(|subject| {
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(SharedString::from(subject))
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The buttons, and while removing how far it got: in one line that
    /// keeps its height, so nothing under the pointer moves (D427).
    fn footer(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let progress = match self.phase {
            Phase::Removing { done, of } => {
                let label = t!("worktree-cleanup-removing", done = (done + 1), count = of);
                Some(
                    h_flex()
                        .debug_selector(|| "worktree-cleanup-progress".into())
                        .gap_2()
                        .min_w_0()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().xsmall().color(muted))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(SharedString::from(label)),
                        ),
                )
            }
            _ => None,
        };
        let buttons = if self.phase == Phase::Done {
            h_flex().gap_2().child(
                div().debug_selector(|| "worktree-cleanup-close".into()).child(
                    Button::new("worktree-cleanup-close")
                        .label(t!("worktree-cleanup-close"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
        } else {
            let count = self.chosen().len();
            h_flex()
                .gap_2()
                // Also while removing: the sheet goes, and with it what was
                // not begun — the one under way finishes, and what was
                // removed still gets its Undo. A host gone meanwhile would
                // otherwise hold the sheet open for good.
                .child(
                    div().debug_selector(|| "worktree-cleanup-cancel".into()).child(
                        Button::new("worktree-cleanup-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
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
        h_flex()
            .gap_3()
            .justify_between()
            .child(div().min_w_0().children(progress))
            .child(buttons.flex_none())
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
        if !self.refused.is_empty() {
            let refused = self.refused.iter().map(|(name, said)| {
                text(t!("worktree-cleanup-refused", name = name.as_str(), said = said.as_str())).text_color(danger)
            });
            body = body.child(v_flex().debug_selector(|| "worktree-cleanup-refused".into()).gap_1().children(refused));
        }
        body.child(self.footer(cx))
    }
}
