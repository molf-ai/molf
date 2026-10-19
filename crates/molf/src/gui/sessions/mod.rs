//! The session list beside the layout (S1–S3, W10): one list for every
//! window, in the person's order (D210). The window shows it and sends
//! gestures as calls; the order and the names change only by a person or a
//! reliable event of an agent.
//!
//! One list for every host (D211), as folders (S12, D290): the person's
//! projects, the repositories none of them holds, "Other" of each host;
//! sessions inside, a worktree's under its own line. A session of another
//! host names it in its row's tooltip (D433); this machine's name none. What
//! keeps a host from being served is one line at the foot of the list,
//! only while it does: a word, and a click for what to do about it —
//! infrastructure stays out of sight while all is well.

use std::{cell::Cell, collections::HashSet, path::PathBuf, rc::Rc};

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::DialogFooter,
    input::{InputEvent, InputState},
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, DragMoveEvent, Entity, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use molf_keymap::actions::sessions::*;
use molf_settings::Edit;

use super::{
    host::status::{Action, Status},
    shell::{self, Dragged, Shell, projects::ListFolder},
    table::{HostId, Key},
};
use crate::gui::scale::rems_from_px;
use crate::t;

pub(crate) mod add_project;
pub(crate) mod look_picker;
pub(crate) mod project;
mod row;

use row::Row;

/// What a stop question is about.
pub(crate) enum Asked {
    /// Stop in the list, with an agent living in the session (S2).
    Stop,
    /// The tab's close, with a program running in it (D115): its command
    /// line.
    Close { program: String },
}

/// Whether Claude Code runs in the session: the one agent whose
/// conversation "Stop and delete" can take with it (D444).
pub(crate) fn runs_claude(info: &molf_proto::SessionInfo) -> bool {
    info.agent.as_ref().is_some_and(|agent| agent.name == "claude")
}

/// The question before a session stops (S2, D115): Cancel or Stop; with
/// `deletable`, "Stop and delete" between them — the session stops and the
/// conversation its agent was in goes to the host's trash (D444); and
/// "Don't ask again", which a stop then turns this question off with —
/// `terminal.confirm_stop` for the list's Stop, `terminal.confirm_close`
/// for the tab's close; the settings' Terminal page turns it on again.
/// Enter is Stop, the default button, as in a macOS alert, and takes the
/// box with it; a button the keyboard moved to takes Enter itself.
/// The process asked about is the one stopped: a shell replaced meanwhile
/// is not. "Pin & hide" went with Pinned (D290, D314); the protocol's flag
/// stays.
pub(crate) fn ask_stop(
    session: Key,
    incarnation: u32,
    name: String,
    asked: Asked,
    deletable: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let (tag, key, title, body, stop) = match &asked {
        Asked::Stop => (
            "stop",
            "confirm_stop",
            t!("stop-confirm-title"),
            t!("stop-confirm-body", name = name.as_str()),
            t!("stop-confirm-ok"),
        ),
        Asked::Close { program } => (
            "close",
            "confirm_close",
            t!("close-confirm-title", name = name.as_str()),
            t!("close-confirm-body", program = program.as_str()),
            t!("close-confirm-stop"),
        ),
    };
    // The box is the dialog's own: the dialog is built anew each frame, and
    // reads it each time.
    let quiet = Rc::new(Cell::new(false));
    window.open_alert_dialog(cx, move |alert, _, _| {
        let selected = |part: &str, element: AnyElement| {
            let selector = format!("{tag}-{part}");
            div().debug_selector(move || selector.clone()).child(element)
        };
        let id = |part: &str| SharedString::from(format!("{tag}-{part}"));
        let answer = |delete: bool| {
            let quiet = quiet.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                answered(session, incarnation, key, quiet.get(), delete, cx);
            }
        };
        let mut footer = DialogFooter::new().child(selected(
            "cancel",
            Button::new(id("cancel"))
                .label(t!("dialog-cancel"))
                .on_click(|_, window, cx| window.close_dialog(cx))
                .into_any_element(),
        ));
        if deletable {
            footer = footer.child(selected(
                "delete",
                Button::new(id("delete"))
                    .label(t!("stop-confirm-delete"))
                    .danger()
                    .on_click(answer(true))
                    .into_any_element(),
            ));
        }
        footer = footer.child(selected(
            "stop",
            Button::new(id("stop")).label(stop.clone()).danger().on_click(answer(false)).into_any_element(),
        ));
        let (ticked, entered) = (quiet.clone(), quiet.clone());
        alert
            .title(SharedString::from(title.clone()))
            .description(SharedString::from(body.clone()))
            // Without it the dialog's own Enter closes it, and nothing
            // stops: a footer of our own leaves the default handler to
            // nothing but closing.
            .on_ok(move |_, _, cx| {
                answered(session, incarnation, key, entered.get(), false, cx);
                true
            })
            .child(selected(
                "dont-ask",
                Checkbox::new(id("dont-ask"))
                    .label(t!("stop-confirm-dont-ask"))
                    .checked(quiet.get())
                    .on_click(move |checked, window, _| {
                        ticked.set(*checked);
                        window.refresh();
                    })
                    .into_any_element(),
            ))
            .footer(footer)
    });
}

/// The stop question answered with a stop, by a button or by Enter:
/// `delete`, the conversation with it; `quiet`, the question turned off
/// (`terminal.<key>`).
fn answered(session: Key, incarnation: u32, key: &'static str, quiet: bool, delete: bool, cx: &mut App) {
    shell::later(cx, move |shell, cx| {
        if quiet {
            shell.edit_settings(vec![Edit::set(&["terminal", key], false)], cx);
        }
        match delete {
            true => shell.stop_and_delete(session, incarnation, cx),
            false => shell.stop_incarnation(session, incarnation, cx),
        }
    });
}

/// What a name field in the list renames: a session, or a folder of the
/// list — a project, or a repository that becomes one (D437).
enum Renamed {
    Session(Key),
    Folder(crate::gui::shell::projects::ListFolder),
}

struct Editing {
    target: Renamed,
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl Editing {
    fn session(&self) -> Option<Key> {
        match self.target {
            Renamed::Session(session) => Some(session),
            Renamed::Folder(_) => None,
        }
    }

    /// Whether this field renames `folder`: the same folder of the list,
    /// known by where it is.
    fn renames(&self, folder: &crate::gui::shell::projects::ListFolder) -> bool {
        matches!(&self.target, Renamed::Folder(f) if f.host == folder.host && f.root == folder.root)
    }
}

pub struct SessionList {
    window: molf_layout::WindowId,
    focus: FocusHandle,
    /// The keyboard's row (S2).
    cursor: Option<Key>,
    editing: Option<Editing>,
    /// The window this list is in: a tab dropped on the list goes to it.
    view: gpui_kit::WeakEntity<super::window::WindowView>,
    /// Where a row being moved would land: before this index of the list,
    /// in the folder at this place of the list.
    drop_index: Option<Slot>,
    /// The host whose foot line has its popover open.
    open_line: Option<HostId>,
    /// The Claude Code account, under everything else (D295).
    accounts: Entity<crate::gui::accounts::AccountSwitcher>,
    /// Folders folded in this window's list (S12); the others' stay as
    /// they are. Not kept past the window process.
    folded: HashSet<Fold>,
    /// Folders showing their tools' worktrees too (D332), here only, as
    /// folding is.
    all_worktrees: HashSet<Fold>,
    /// Folders whose idle worktrees are shown, not folded into one line
    /// (D391), here only, as folding is.
    idle_open: HashSet<Fold>,
    /// The head or worktree line under the pointer: only it shows its
    /// buttons, laid over its end (D425).
    hovered: Option<Hovered>,
    /// The menu of an item of the list that is open, by its entity: while
    /// it is, no item shows its tooltip or card. GPUI times a tooltip by
    /// where the pointer is, not by what covers it, and a head's card came
    /// up over the head's own menu (D426).
    menu: Option<gpui_kit::EntityId>,
    /// The head whose "+" menu is open (D445): it keeps its buttons while
    /// the pointer is on the menu, or the menu would go with its button.
    plus_open: Option<Fold>,
    /// How far the rows are scrolled. Kept here, not in the element's
    /// state: that is found by the ids of every element above it, and a
    /// switch of project (W13) puts the list in a group of a new id — the
    /// rows would jump to the top under the head just clicked.
    scroll: ScrollHandle,
    _subscription: Subscription,
}

/// What of the list the pointer is over, for the buttons it shows.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Hovered {
    Head(Fold),
    Line(HostId, PathBuf),
}

/// A place in the list: before this index of the person's order, in the
/// folder at `group` of the list as drawn, so that a line is drawn only in
/// the folder the pointer is over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Slot {
    index: usize,
    group: usize,
}

/// A folder that is folded, by what outlives its place in the list: a
/// project or a repository by its host and folder, "Other" by its host.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Fold {
    Folder(HostId, PathBuf),
    Other(HostId),
}

impl Fold {
    fn of(folder: &ListFolder) -> Fold {
        match &folder.root {
            Some(root) => Fold::Folder(folder.host, root.clone()),
            None => Fold::Other(folder.host),
        }
    }
}

impl SessionList {
    pub fn new(
        window: molf_layout::WindowId,
        view: gpui_kit::WeakEntity<super::window::WindowView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let shell = shell::shell(cx);
        Self {
            window,
            view,
            focus: cx.focus_handle(),
            cursor: None,
            editing: None,
            drop_index: None,
            open_line: None,
            accounts: cx.new(|cx| crate::gui::accounts::AccountSwitcher::new(window, cx)),
            folded: HashSet::new(),
            all_worktrees: HashSet::new(),
            idle_open: HashSet::new(),
            hovered: None,
            menu: None,
            plus_open: None,
            scroll: ScrollHandle::new(),
            _subscription: cx.observe(&shell, |_, _, cx| cx.notify()),
        }
    }

    /// Into the list: the cursor lands on this window's active session, else
    /// on the first row (S2).
    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        if self.cursor.is_none_or(|c| shell.session(c).is_none()) {
            let active = shell.model().selected_session(self.window);
            self.cursor =
                active.filter(|s| shell.session(*s).is_some()).or_else(|| self.visible(shell).first().copied());
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The rows as they are shown, top to bottom: in their folders (S12), a
    /// folded folder's left out.
    fn visible(&self, shell: &Shell) -> Vec<Key> {
        shell
            .list_folders()
            .into_iter()
            .filter(|folder| !self.folded.contains(&Fold::of(folder)))
            .flat_map(|folder| folder.rows)
            .map(|row| row.key)
            .collect()
    }

    /// Through the rows as they are shown.
    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let shown = self.visible(shell);
        if shown.is_empty() {
            return;
        }
        let next = match self.cursor.and_then(|c| shown.iter().position(|k| *k == c)) {
            Some(i) => (i as isize + delta).clamp(0, shown.len() as isize - 1) as usize,
            None => 0,
        };
        self.cursor = Some(shown[next]);
        cx.notify();
    }

    /// Click or Enter (S2): raise the window where the session is open; a
    /// hidden one opens in the active group of this window.
    fn show(&mut self, session: Key, cx: &mut Context<Self>) {
        let here = self.window;
        shell::later(cx, move |shell, cx| shell.reveal(session, here, cx));
        // Shown to be used: the keyboard goes with it.
        self.keyboard_to_terminal(cx);
    }

    fn keyboard_to_terminal(&self, cx: &mut Context<Self>) {
        let here = self.window;
        shell::later(cx, move |shell, cx| shell.focus_terminal(here, cx));
    }

    fn start_rename(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = shell::shell(cx).read(cx).session(session).map(|s| s.name.clone()) else { return };
        self.cursor = Some(session);
        self.begin_rename(Renamed::Session(session), name, t!("session-name-placeholder"), window, cx);
    }

    /// A folder's name in place, as a session's (D437): double click on its
    /// head, or "Rename" in its menu. "Other" has no name of its own.
    fn start_folder_rename(
        &mut self,
        folder: crate::gui::shell::projects::ListFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if folder.root.is_none() {
            return;
        }
        let name = folder.name.clone();
        self.begin_rename(Renamed::Folder(folder), name, t!("project-name-placeholder"), window, cx);
    }

    fn begin_rename(
        &mut self,
        target: Renamed,
        name: String,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |state, cx| {
            state.set_value(name, window, cx);
            state.select_all(window, cx);
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.commit_rename(window, cx),
            InputEvent::Blur => this.cancel_rename(cx),
            _ => {}
        });
        self.editing = Some(Editing { target, input: input.clone(), _subscription: subscription });
        // The field exists on the next frame; it gets the keyboard then.
        window.defer(cx, move |window, cx| {
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        let value = editing.input.read(cx).value().to_string();
        match editing.target {
            Renamed::Session(session) => shell::later(cx, move |shell, cx| shell.rename(session, Some(value), cx)),
            Renamed::Folder(folder) => shell::later(cx, move |shell, cx| shell.rename_project(&folder, &value, cx)),
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            cx.notify();
        }
    }

    /// Stop (S2): with a living agent, a question first — unless the
    /// person ticked "Don't ask again" (`terminal.confirm_stop`, D444); the
    /// answer "no" leaves the session as it was.
    fn stop(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) {
        use molf_core::sessions::Stop;
        let shell = shell::shell(cx);
        let (stop, name, confirm, deletable) = {
            let shell = shell.read(cx);
            let info = shell.session(session);
            let name = info.map(|s| s.name.clone()).unwrap_or_default();
            (shell.stop_of(session), name, shell.settings().terminal.confirm_stop, info.is_some_and(runs_claude))
        };
        let incarnation = match stop {
            None => return,
            Some(Stop::Ask { incarnation }) if confirm => incarnation,
            Some(Stop::Kill { incarnation } | Stop::Ask { incarnation }) => {
                shell::later(cx, move |shell, cx| shell.stop_incarnation(session, incarnation, cx));
                return;
            }
        };
        ask_stop(session, incarnation, name, Asked::Stop, deletable, window, cx);
    }

    /// A row let go over the list: to where the pointer last said, or to
    /// `fallback` when it said nothing. Anywhere: the order is this
    /// window's, whichever host the rows are of (D210). Which folder it is
    /// in is its folder's to say, not the drop's (S12), and a pin stays as
    /// it was: the list has no pinned part any more (D290).
    fn drop_row(&mut self, drag: &Dragged, fallback: Slot, cx: &mut Context<Self>) {
        let Dragged::Session(session) = *drag else { return };
        let Slot { index: to, .. } = self.drop_index.take().unwrap_or(fallback);
        shell::shell(cx).update(cx, |shell, _| shell.take_drag());
        shell::later(cx, move |shell, cx| {
            let pinned = shell.session(session).is_some_and(|info| info.pinned);
            shell.move_row(session, to, pinned, cx)
        });
        cx.notify();
    }

    /// Where a row goes when dropped on this: `target`, while the pointer
    /// is over it.
    fn track_drop(&mut self, event: &DragMoveEvent<Dragged>, target: Slot, cx: &mut Context<Self>) {
        let Dragged::Session(_) = *event.drag(cx) else { return };
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        if self.drop_index != Some(target) {
            self.drop_index = Some(target);
            cx.notify();
        }
    }

    /// A folder folded or unfolded, here only.
    fn toggle_fold(&mut self, fold: Fold, cx: &mut Context<Self>) {
        if !self.folded.remove(&fold) {
            self.folded.insert(fold);
        }
        cx.notify();
    }

    /// A folder's tools' worktrees shown or left out again, here only
    /// (D332). Shown, they are not folded away (D391): the menu says "show",
    /// and a count that merely grew is not what was asked for. Left out, the
    /// idle ones fold again.
    fn toggle_all_worktrees(&mut self, fold: Fold, cx: &mut Context<Self>) {
        if self.all_worktrees.remove(&fold) {
            self.idle_open.remove(&fold);
        } else {
            self.all_worktrees.insert(fold.clone());
            self.idle_open.insert(fold);
        }
        cx.notify();
    }

    /// "Show all worktrees" of `folder`'s menu, which the tests cannot open.
    #[cfg(test)]
    pub(crate) fn toggle_all_worktrees_of(&mut self, folder: &ListFolder, cx: &mut Context<Self>) {
        self.toggle_all_worktrees(Fold::of(folder), cx);
    }

    /// A folder's idle worktrees shown under their line, or folded into it
    /// again, here only (D391).
    fn toggle_idle(&mut self, fold: Fold, cx: &mut Context<Self>) {
        if !self.idle_open.remove(&fold) {
            self.idle_open.insert(fold);
        }
        cx.notify();
    }

    /// The pointer came onto `what`, or left it.
    fn hover(&mut self, what: Hovered, hovered: bool, cx: &mut Context<Self>) {
        let now = match (hovered, &self.hovered) {
            (true, _) => Some(what),
            (false, Some(current)) if *current == what => None,
            // Left one after entering another: the other stays.
            (false, _) => return,
        };
        if self.hovered != now {
            self.hovered = now;
            cx.notify();
        }
    }

    /// What an item of the list filled with `fill` comes out as over what
    /// the list stands on — the window's material as the sidebar, the
    /// island otherwise: what its hover buttons are laid on (D425).
    fn hovered_fill(&self, fill: gpui_kit::Hsla, shell: &Shell, chrome: &crate::gui::look::Chrome) -> gpui_kit::Hsla {
        let on_material =
            shell.model().window(self.window).is_none_or(|model| crate::gui::window::list_on_material(model.root()));
        crate::gui::look::over(fill, if on_material { chrome.material } else { chrome.island })
    }

    fn with_cursor(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Key, &mut Context<Self>)) {
        if let Some(session) = self.cursor {
            f(self, session, cx);
        }
    }

    // ── Drawing ─────────────────────────────────────────────────────────

    /// The list as folders (S12, D290): each under its head, its own rows
    /// first, then each worktree's under a line of its name, then the
    /// worktrees nobody works in folded into one line (D391), then — while
    /// no agent works in it — the conversations it offers to resume (S13,
    /// D392). Every host's rows in them, in the person's order (D211).
    fn sections(&self, focused: bool, shell: &Shell, cx: &Context<Self>) -> Vec<AnyElement> {
        let sessions = shell.sessions();
        let folders = shell.list_folders();
        let mut rows = Vec::new();
        for (group, folder) in folders.iter().enumerate() {
            // A row dropped on the head lands before the folder's first
            // row; on an empty folder's, at the end of the list.
            let first = folder.rows.first().map_or(sessions.len(), |row| row.index);
            let target = Slot { index: first, group };
            let fold = Fold::of(folder);
            let folded = self.folded.contains(&fold);
            let all = self.all_worktrees.contains(&fold);
            let resumable: Vec<molf_proto::Conversation> =
                shell.conversations_of(&folders, group).into_iter().cloned().collect();
            // Old enough to clean up (D352), judged once per folder.
            let stale = if folded { Default::default() } else { shell.stale_paths(folder, all) };
            rows.push(self.folder_head(folder, group, target, fold.clone(), folded, resumable, shell, cx));
            if folded {
                continue;
            }
            let row = |n: usize, filed: &molf_core::projects::Filed<Key>| {
                let next = folder.rows.get(n + 1).map(|row| row.index);
                let info = sessions[filed.index].1;
                // Shown here, in another window, or nowhere: the layout's
                // knowledge; everything else is the daemon's.
                let place = shell.model().whereabouts(filed.key, self.window);
                let row = Row { key: filed.key, index: filed.index, group, next, info, place };
                self.row(row, focused, shell, cx)
            };
            // The project's own rows, then each worktree's line over its
            // rows — those sessions work in first, in the order the rows
            // are in, then the idle ones the host listed (D332).
            for (n, filed) in folder.rows.iter().enumerate().filter(|(_, filed)| filed.worktree.is_none()) {
                rows.push(row(n, filed));
            }
            let (busy, idle): (Vec<_>, Vec<_>) =
                shell.worktree_lines_of(folder, all).into_iter().partition(|line| line.sessions > 0);
            for line in busy {
                // Named by its branch, as git or the daemon read it from
                // the checkout; by its folder when it has none.
                let branch = line.branch.clone().or_else(|| {
                    folder.rows.iter().find(|r| r.worktree.as_ref() == Some(&line.path)).and_then(|filed| {
                        let repo = sessions[filed.index].1.repo.as_ref()?;
                        (repo.worktree.as_path() == line.path.as_path()).then(|| repo.branch.clone()).flatten()
                    })
                });
                let old = stale.contains(&line.path);
                rows.push(self.worktree_line(folder, &line, branch, old, shell, cx));
                let in_line = |filed: &&molf_core::projects::Filed<Key>| filed.worktree.as_ref() == Some(&line.path);
                for (n, filed) in folder.rows.iter().enumerate().filter(|(_, filed)| in_line(filed)) {
                    rows.push(row(n, filed));
                }
            }
            // Those nobody works in: one line, unless there is just one or
            // the person opened it here (D391).
            let open = idle.len() < 2 || self.idle_open.contains(&fold);
            if idle.len() >= 2 {
                rows.push(self.idle_worktrees(folder, group, fold.clone(), &idle, open, all, shell, cx));
            }
            if open {
                for line in &idle {
                    let old = stale.contains(&line.path);
                    rows.push(self.worktree_line(folder, line, line.branch.clone(), old, shell, cx));
                }
            }
            // While an agent works here, the newest conversation is most
            // likely its own, and the rows are where the eye is: the
            // conversations wait in the head's menu (D392).
            let agents = folder.rows.iter().any(|filed| sessions[filed.index].1.agent.is_some());
            if !agents {
                rows.extend(self.conversations(&folders, group, shell, cx));
            }
        }
        rows
    }

    /// The foot of the list: a line per host that cannot be served as
    /// it is (D211) — a word, and on a click what it is and what to do.
    /// A host that is merely away with its rows in the list has none:
    /// its rows fade, and their tooltips say "offline" (D433).
    fn foot(&self, shell: &Shell, cx: &Context<Self>) -> Option<AnyElement> {
        let lines: Vec<AnyElement> = shell
            .hosts()
            .into_iter()
            .filter_map(|host| {
                let status = shell.status(host);
                status.foot.then(|| self.foot_line(host, status, shell, cx))
            })
            .collect();
        if lines.is_empty() {
            return None;
        }
        let theme: &Theme = cx.theme();
        Some(
            v_flex()
                .debug_selector(|| "list-foot".into())
                .flex_none()
                .p_1()
                .gap(rems_from_px(2.))
                .border_t_1()
                .border_color(theme.border)
                .children(lines)
                .into_any_element(),
        )
    }

    fn foot_line(&self, host: HostId, status: Status, shell: &Shell, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let name = shell.host_name(host);
        let word: SharedString = status.word.clone().into();
        let warn = status.warns();
        let selector = format!("host-line-{host}");
        let spoken = t!("host-line", host = name.as_str(), state = word.as_ref());
        let line = Button::new(SharedString::from(selector.clone()))
            .accessibility_label(spoken)
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .ghost()
            .w_full()
            .h(rems_from_px(30.))
            .child(
                gpui_kit::component::h_flex()
                    .w_full()
                    .gap_2()
                    .text_sm()
                    .child(
                        gpui_kit::component::Icon::new(IconName::HardDrive).xsmall().text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_left()
                            .child(SharedString::from(name)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(if warn { theme.warning } else { theme.muted_foreground })
                            .child(word),
                    ),
            );
        // The copy's progress, a thin bar under the line.
        let bar =
            status.progress.map(|done| {
                div().mx_2().h(px(2.)).rounded_full().bg(theme.border).child(
                    div().h_full().rounded_full().bg(theme.primary).w(gpui_kit::relative(f32::from(done) / 100.)),
                )
            });
        let open = self.open_line == Some(host);
        let list = cx.entity().downgrade();
        let details = status;
        let popover = gpui_kit::component::popover::Popover::new(SharedString::from(format!("{selector}-popover")))
            .anchor(gpui_kit::Anchor::BottomLeft)
            .trigger(line)
            .trigger_style(gpui_kit::StyleRefinement::default().w_full())
            .open(open)
            .on_open_change({
                let list = list.clone();
                move |open, _, cx| {
                    let open = *open;
                    let _ = list.update(cx, |this, cx| {
                        this.open_line = open.then_some(host);
                        cx.notify();
                    });
                }
            })
            .content(move |_, _, cx| trouble_details(host, &details, list.clone(), cx));
        v_flex().child(popover).children(bar).into_any_element()
    }
}

impl Focusable for SessionList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SessionList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.contains_focused(window, cx);
        let (rows, foot) = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            (self.sections(focused, shell, cx), self.foot(shell, cx))
        };
        // While a name is being typed the list's keys are not the list's:
        // Enter commits the name and must not also show the session, Delete
        // deletes a character and must not stop it. The context says so.
        let editing = self.editing.is_some();
        v_flex()
            .id("session-list")
            .when(!editing, |list| list.key_context("SessionList"))
            // Escape in the name field: the field has nothing to do with it
            // and passes it up; here it means "never mind".
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                if this.editing.is_some() {
                    this.cancel_rename(cx);
                    window.focus(&this.focus, cx);
                }
            }))
            .track_focus(&self.focus)
            .size_full()
            .p_1()
            .gap_1()
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_cursor(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.move_cursor(-1, cx)))
            .on_action(cx.listener(|this, _: &Show, _, cx| this.with_cursor(cx, |this, s, cx| this.show(s, cx))))
            .on_action(cx.listener(|this, _: &Rename, window, cx| {
                if let Some(s) = this.cursor {
                    this.start_rename(s, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ResetName, _, cx| {
                this.with_cursor(cx, |_, s, cx| shell::later(cx, move |shell, cx| shell.rename(s, None, cx)))
            }))
            .on_action(cx.listener(|this, _: &OpenInNewWindow, _, cx| {
                this.with_cursor(cx, |_, s, cx| shell::later(cx, move |shell, cx| shell.open_in_new_window(s, cx)))
            }))
            .on_action(cx.listener(|this, _: &TogglePin, _, cx| {
                this.with_cursor(cx, |_, s, cx| shell::later(cx, move |shell, cx| shell.toggle_pin(s, cx)))
            }))
            .on_action(cx.listener(|this, _: &Stop, window, cx| {
                if let Some(s) = this.cursor {
                    this.stop(s, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &LeaveList, _, cx| {
                // Back to the terminal (S2).
                this.cancel_rename(cx);
                this.keyboard_to_terminal(cx);
            }))
            .child(
                v_flex()
                    .id("session-rows")
                    .debug_selector(|| "session-rows".into())
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p_1()
                    .gap(rems_from_px(2.))
                    .children(rows),
            )
            .children(foot)
            .child(self.accounts.clone())
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Dragged>, _, cx| {
                if !event.bounds.contains(&event.event.position) && this.drop_index.take().is_some() {
                    cx.notify();
                }
            }))
            // A row let go anywhere over the list — a gap between rows, the
            // space below them — stays the list's: where the line last stood,
            // or nowhere. Otherwise the layout under the list took it and
            // split beside the list instead of pinning (D115). GPUI gives a
            // drop to the innermost taker only, so a row or a head under the
            // pointer comes first. A tab is handed to the list's group as it
            // would have reached it: `can_drop` cannot let it through, since
            // GPUI takes the drag before it asks.
            .on_drop(cx.listener(|this, drag: &Dragged, window, cx| match (*drag, this.drop_index) {
                (Dragged::Session(_), Some(target)) => this.drop_row(drag, target, cx),
                (Dragged::Session(_), None) => {
                    shell::shell(cx).update(cx, |shell, _| shell.take_drag());
                }
                (Dragged::Tab(_), _) => {
                    // After this update: the window reads the list as it
                    // takes the drop.
                    let (drag, view) = (*drag, this.view.clone());
                    window.defer(cx, move |window, cx| {
                        let _ = view.update(cx, |view, cx| view.drop_on_list(&drag, window, cx));
                    });
                }
            }))
    }
}

/// A menu of an item of `list` is being built: the list's tooltips hold
/// until it is dismissed or gone (D426).
fn menu_opened(list: &gpui_kit::WeakEntity<SessionList>, cx: &mut Context<PopupMenu>) {
    let id = cx.entity_id();
    let _ = list.update(cx, |this, _| this.menu = Some(id));
    let closed = {
        let list = list.clone();
        move |cx: &mut App| {
            let _ = list.update(cx, |this, cx| {
                if this.menu == Some(id) {
                    this.menu = None;
                    cx.notify();
                }
            });
        }
    };
    let gone = closed.clone();
    cx.subscribe_self(move |_, _: &gpui_kit::DismissEvent, cx| closed(cx)).detach();
    cx.on_release(move |_, cx| gone(cx)).detach();
}

/// Whether the list's tooltips hold: one of its menus is open.
fn tooltips_held(list: &gpui_kit::WeakEntity<SessionList>, cx: &App) -> bool {
    list.upgrade().is_some_and(|list| list.read(cx).menu.is_some())
}

/// A tooltip that shows nothing: what an item offers while a menu holds
/// them.
fn nothing(cx: &mut App) -> gpui_kit::AnyView {
    cx.new(|_| gpui_kit::Empty).into()
}

/// What a foot line's popover says and offers: the host's status
/// whole, and a way to its page in the settings.
fn trouble_details(
    host: HostId,
    status: &Status,
    list: gpui_kit::WeakEntity<SessionList>,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> AnyElement {
    let theme: &Theme = cx.theme();
    let close = {
        let list = list.clone();
        move |cx: &mut App| {
            let _ = list.update(cx, |this, cx| {
                this.open_line = None;
                cx.notify();
            });
        }
    };
    let button = |id: String, label: String| {
        let id = format!("{id}-{host}");
        Button::new(SharedString::from(id.clone())).debug_selector(move || id.clone()).label(label).small()
    };
    let mut actions = Vec::new();
    match status.action {
        // A try again can need a look at how the host is reached first.
        // Pairing anew is the phone's; the window, never refused a
        // handshake, would only try again.
        Some(Action::Retry | Action::Pair) => {
            actions.push(button("host-settings".into(), t!("host-settings")).ghost().on_click({
                let close = close.clone();
                move |_, _, cx| {
                    close(cx);
                    crate::gui::settings::open_on(Some(crate::gui::settings::Section::Host), Some(host), cx);
                }
            }))
        }
        // Destructive: the way out is as near as the way in.
        Some(Action::Restart) => actions.push(button("host-not-now".into(), t!("host-not-now")).ghost().on_click({
            let close = close.clone();
            move |_, _, cx| close(cx)
        })),
        Some(Action::Start) | None => {}
    }
    if let Some(action) = status.action {
        let id = match action {
            Action::Retry | Action::Pair => "host-retry",
            Action::Start => "host-start",
            Action::Restart => "host-restart",
        };
        let close = close.clone();
        let button = button(id.into(), crate::gui::host::status::label(action)).on_click(move |_, _, cx| {
            close(cx);
            shell::later(cx, move |shell, cx| shell.retry_host(host, action.replaces(), cx));
        });
        actions.push(if action.replaces() { button.danger() } else { button.primary() });
    }
    let copy = status.said.clone().map(|said| {
        Button::new(SharedString::from(format!("host-copy-{host}")))
            .label(t!("host-copy"))
            .small()
            .ghost()
            .on_click(move |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(said.clone())))
    });
    v_flex()
        .w(rems_from_px(280.))
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(div().text_sm().text_color(theme.foreground).child(SharedString::from(status.title.clone())))
                .children(status.detail.iter().map(|body| {
                    div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(body.clone()))
                })),
        )
        .children(status.said.clone().map(|said| {
            div()
                .p_2()
                .rounded(theme.radius)
                .bg(theme.secondary)
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(SharedString::from(said))
        }))
        .when(!actions.is_empty() || copy.is_some(), |d| {
            d.child(gpui_kit::component::h_flex().gap_2().justify_end().children(copy).children(actions))
        })
        .into_any_element()
}
