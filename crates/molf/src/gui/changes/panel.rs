//! The panel (D300): a card at the window's right edge about the session in
//! front — its branch and how far it is from its upstream, the changed
//! files with their lines, one file's diff, and a box to commit, push and
//! open a pull request. One per window, while open; dropping it closes it
//! (`Shell::close_changes`).
//!
//! Every call goes to the session's host and its answer comes back here,
//! said inline in words (`words`). Nothing is asked of a model unless the
//! person presses Suggest: that is a request on their Claude plan (D303).

use std::{collections::HashMap, ops::Range, rc::Rc};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Enter, Input, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, DragMoveEvent, Entity, Hsla, ListHorizontalSizingBehavior, MouseButton,
    SharedString, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use molf_layout::WindowId;
use molf_proto::{Call, CallError, CallResult, GitChange, GitFile, GitState, GitStatus};

use super::{
    Glyph, added_color,
    diff::{self, Kind, Line},
    line_counts, removed_color, words,
};
use crate::gui::{
    look,
    scale::rems_from_px,
    shell,
    table::{Key, wire},
};
use crate::t;

/// The panel's width at first, and the least and most a drag gives it.
const WIDTH: f32 = 440.;
const MIN_WIDTH: f32 = 300.;
const MAX_SHARE: f32 = 0.75;
/// On a small screen the panel gives way to the terminal beside it (D436):
/// never more than this share of the island, whatever its width, and never
/// narrower than `NARROWEST`, where its rows still read.
const ISLAND_SHARE: f32 = 0.6;
const NARROWEST: f32 = 240.;
/// How much of an added or removed line's colour is under it.
const LINE_FILL_ALPHA: f32 = 0.12;

/// The panel's left edge, being dragged.
#[derive(Clone, Copy)]
struct Edge;

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// What is being done, one thing at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Busy {
    Commit,
    CommitPush,
    Push,
    Suggest,
    Draft,
    Pr,
}

/// A line of what the last action came to.
struct Said {
    ok: bool,
    text: String,
    /// A pull request's page, to open.
    url: Option<String>,
}

/// One file's diff, as the panel shows it.
struct Shown {
    lines: Rc<[Line]>,
    widest: Option<usize>,
    truncated: bool,
    binary: bool,
}

/// The file whose diff is open: the file as the status listed it when its
/// diff was asked for — another listing of it asks again — and the diff,
/// `None` until the first one comes. While a newer one is on its way the
/// older stays on screen, where it was scrolled to: an agent editing the
/// file must not make the diff blink back to its top every few seconds.
struct OpenFile {
    file: GitFile,
    diff: Option<Result<Shown, String>>,
    asking: bool,
}

/// The pull request about to be opened.
struct PrForm {
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    draft: bool,
    /// Title and body from the commits, for the next frame to put in.
    pending: Option<(String, String)>,
}

pub struct ChangesPanel {
    window: WindowId,
    /// The session the panel is about, as of the last frame.
    key: Option<Key>,
    open: Option<OpenFile>,
    message: Entity<TextareaState>,
    /// What the field takes at the next frame, where there is a window to
    /// set it with: a suggestion came, a commit emptied it, the session in
    /// front changed.
    pending_message: Option<String>,
    /// Each session's unfinished message, while another is in front.
    drafts: HashMap<Key, String>,
    staged_only: bool,
    pr: Option<PrForm>,
    busy: Option<Busy>,
    said: Vec<Said>,
    /// In window pixels: the drag that sets it is in them.
    width: f32,
    diff_scroll: UniformListScrollHandle,
    _subscriptions: Vec<gpui_kit::Subscription>,
}

impl ChangesPanel {
    pub fn new(window_id: WindowId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8).placeholder(t!("changes-message-placeholder")));
        let shell = shell::shell(cx);
        let follow = cx.observe(&shell, |_, _, cx| cx.notify());
        let watched = cx.observe_global::<super::Changes>(|_, cx| cx.notify());
        cx.on_release(move |_, cx| shell::later(cx, move |shell, cx| shell.close_changes(window_id, cx))).detach();
        shell::later(cx, move |shell, cx| shell.open_changes(window_id, cx));
        Self {
            window: window_id,
            key: None,
            open: None,
            message,
            pending_message: None,
            drafts: HashMap::new(),
            staged_only: false,
            pr: None,
            busy: None,
            said: Vec::new(),
            width: WIDTH,
            diff_scroll: UniformListScrollHandle::new(),
            _subscriptions: vec![follow, watched],
        }
    }

    /// A call about the session in front, answered here; `then` is not run
    /// if the panel is gone by then, or shows another session: a commit's
    /// "Committed" must not land under the tab brought forward meanwhile.
    fn ask(
        &self,
        key: Key,
        call: Call,
        then: impl FnOnce(&mut Self, CallResult, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            shell.request(key.host, call, move |_, result, cx| {
                // Deferred: the answer arrives while the shell is being
                // updated, and `then` reads the shell (a host's name) — a
                // second lease of it aborts the process.
                cx.defer(move |cx| {
                    let _ = panel.update(cx, |panel, cx| {
                        if panel.key == Some(key) {
                            then(panel, result, cx);
                            cx.notify();
                        }
                    });
                });
            });
        });
    }

    fn host_name(&self, key: Key, cx: &App) -> String {
        shell::shell(cx).read(cx).host_name(key.host)
    }

    fn fail(&mut self, key: Key, error: &CallError, cx: &App) {
        let text = words::describe(error, &self.host_name(key, cx));
        self.said.push(Said { ok: false, text, url: None });
        self.busy = None;
    }

    /// Another session came to the front: what was about the last one goes,
    /// its unfinished message kept for when it is back.
    fn switch_to(&mut self, key: Option<Key>, cx: &App) {
        if let Some(old) = self.key {
            let text = self.message.read(cx).value().to_string();
            if text.trim().is_empty() {
                self.drafts.remove(&old);
            } else {
                self.drafts.insert(old, text);
            }
        }
        self.key = key;
        self.pending_message = Some(key.and_then(|key| self.drafts.get(&key).cloned()).unwrap_or_default());
        self.open = None;
        self.pr = None;
        self.said.clear();
        self.staged_only = false;
        self.busy = None;
    }

    fn show_file(&mut self, key: Key, file: GitFile, cx: &mut Context<Self>) {
        let call = Call::GitDiff { session: wire(key), path: file.path.clone(), from: file.from.clone() };
        let path = file.path.clone();
        match self.open.as_mut().filter(|open| open.file.path == path) {
            Some(open) => {
                open.file = file;
                open.asking = true;
            }
            None => {
                self.open = Some(OpenFile { file, diff: None, asking: true });
                self.diff_scroll = UniformListScrollHandle::new();
            }
        }
        self.ask(
            key,
            call,
            move |panel, result, cx| {
                let host = panel.host_name(key, cx);
                // Another file was opened meanwhile, or none.
                let Some(open) = panel.open.as_mut().filter(|open| open.file.path == path) else { return };
                open.asking = false;
                open.diff = Some(match result {
                    CallResult::GitDiff(found) => {
                        let lines: Rc<[Line]> = diff::parse(&found.text).into();
                        Ok(Shown {
                            widest: diff::widest(&lines),
                            lines,
                            truncated: found.truncated,
                            binary: found.binary,
                        })
                    }
                    CallResult::Error(error) => Err(words::describe(&error, &host)),
                    other => Err(format!("{other:?}")),
                });
            },
            cx,
        );
    }

    /// The open file as the status lists it now: listed differently, its
    /// diff is asked again; gone from the list — committed, reverted — it
    /// closes.
    fn follow_open_file(&mut self, key: Key, status: &GitStatus, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        match status.files.iter().find(|file| file.path == open.file.path) {
            None => self.open = None,
            Some(file) if *file != open.file && !open.asking => self.show_file(key, file.clone(), cx),
            Some(_) => {}
        }
    }

    fn commit(&mut self, push: bool, cx: &mut Context<Self>) {
        let Some(key) = self.key else { return };
        if self.busy.is_some() {
            return;
        }
        let message = self.message.read(cx).value().to_string();
        self.said.clear();
        if message.trim().is_empty() {
            self.said.push(Said { ok: false, text: t!("changes-error-empty-message"), url: None });
            cx.notify();
            return;
        }
        self.busy = Some(if push { Busy::CommitPush } else { Busy::Commit });
        let call = Call::GitCommit { session: wire(key), message, all: !self.staged_only };
        self.ask(
            key,
            call,
            move |panel, result, cx| match result {
                CallResult::GitCommitted { commit } => {
                    panel.said.push(Said { ok: true, text: t!("changes-committed", commit = commit), url: None });
                    panel.pending_message = Some(String::new());
                    panel.drafts.remove(&key);
                    panel.staged_only = false;
                    panel.busy = None;
                    if push {
                        panel.push(cx);
                    }
                }
                CallResult::Error(error) => panel.fail(key, &error, cx),
                _ => panel.busy = None,
            },
            cx,
        );
        cx.notify();
    }

    fn push(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key else { return };
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(Busy::Push);
        self.ask(
            key,
            Call::GitPush { session: wire(key) },
            move |panel, result, cx| match result {
                CallResult::GitPushed { upstream } => {
                    panel.said.push(Said { ok: true, text: t!("changes-pushed", upstream = upstream), url: None });
                    panel.busy = None;
                }
                CallResult::Error(error) => panel.fail(key, &error, cx),
                _ => panel.busy = None,
            },
            cx,
        );
        cx.notify();
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key else { return };
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(Busy::Suggest);
        self.said.clear();
        self.ask(
            key,
            Call::GitSuggest { session: wire(key) },
            move |panel, result, cx| match result {
                CallResult::Text { text } => {
                    panel.pending_message = Some(text);
                    panel.busy = None;
                }
                CallResult::Error(error) => panel.fail(key, &error, cx),
                _ => panel.busy = None,
            },
            cx,
        );
        cx.notify();
    }

    fn open_pr_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.key else { return };
        if self.busy.is_some() {
            return;
        }
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(t!("changes-pr-title-placeholder")));
        let body =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10).placeholder(t!("changes-pr-body-placeholder")));
        self.pr = Some(PrForm { title, body, draft: true, pending: None });
        self.said.clear();
        self.busy = Some(Busy::Draft);
        self.ask(
            key,
            Call::GitPrDraft { session: wire(key) },
            move |panel, result, cx| match result {
                CallResult::GitPrDraft { title, body } => {
                    if let Some(form) = panel.pr.as_mut() {
                        form.pending = Some((title, body));
                    }
                    panel.busy = None;
                }
                CallResult::Error(error) => panel.fail(key, &error, cx),
                _ => panel.busy = None,
            },
            cx,
        );
        cx.notify();
    }

    fn create_pr(&mut self, cx: &mut Context<Self>) {
        let (Some(key), Some(form)) = (self.key, self.pr.as_ref()) else { return };
        if self.busy.is_some() {
            return;
        }
        let title = form.title.read(cx).value().to_string();
        let body = form.body.read(cx).value().to_string();
        self.said.clear();
        if title.trim().is_empty() {
            self.said.push(Said { ok: false, text: t!("changes-error-empty-message"), url: None });
            cx.notify();
            return;
        }
        self.busy = Some(Busy::Pr);
        let call = Call::GitPr { session: wire(key), title, body, draft: form.draft };
        self.ask(
            key,
            call,
            move |panel, result, cx| match result {
                CallResult::PullRequest { url, existed } => {
                    let text = if existed { t!("changes-pr-existed") } else { t!("changes-pr-opened") };
                    panel.said.push(Said { ok: true, text, url: Some(url) });
                    panel.pr = None;
                    panel.busy = None;
                }
                CallResult::Error(error) => panel.fail(key, &error, cx),
                _ => panel.busy = None,
            },
            cx,
        );
        cx.notify();
    }
}

/// What the panel reads of the shell for one frame.
struct Facts {
    front: Option<Key>,
    connected: bool,
    host: String,
    folder: String,
    /// The session's agent is Claude Code: Suggest is offered.
    claude: bool,
    mono: SharedString,
    font_size: f32,
}

fn facts(window: WindowId, cx: &App) -> Facts {
    let shell = shell::shell(cx);
    let shell = shell.read(cx);
    let front = shell.front_of(window);
    let info = front.and_then(|key| shell.session(key));
    let settings = shell.settings();
    Facts {
        front,
        connected: front.is_some_and(|key| shell.connected_to(key.host)),
        host: front.map(|key| shell.host_name(key.host)).unwrap_or_default(),
        folder: front.zip(info).map(|(key, info)| info.cwd.display_from(shell.home_of(key.host))).unwrap_or_default(),
        claude: info.and_then(|info| info.agent.as_ref()).is_some_and(|agent| agent.name == "claude"),
        mono: settings.terminal.font_family.clone().into(),
        font_size: settings.terminal.font_size.get(),
    }
}

/// The letter a file's change goes by, and its colour.
fn letter(change: GitChange, theme: &Theme) -> (String, String, Hsla) {
    match change {
        GitChange::Added => (t!("changes-letter-added"), t!("changes-added"), added_color(theme)),
        GitChange::Untracked => (t!("changes-letter-untracked"), t!("changes-untracked"), added_color(theme)),
        GitChange::Deleted => (t!("changes-letter-deleted"), t!("changes-deleted"), removed_color(theme)),
        GitChange::Modified => (t!("changes-letter-modified"), t!("changes-modified"), theme.warning),
        GitChange::Renamed => (t!("changes-letter-renamed"), t!("changes-renamed"), theme.info),
        GitChange::Copied => (t!("changes-letter-copied"), t!("changes-copied"), theme.info),
        GitChange::TypeChanged => (t!("changes-letter-type-changed"), t!("changes-type-changed"), theme.warning),
        GitChange::Conflicted => (t!("changes-letter-conflicted"), t!("changes-conflicted"), theme.danger),
    }
}

/// `src/gui/panel.rs` as its name and, quieter, where it is.
fn split_path(path: &str) -> (&str, Option<&str>) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name, Some(dir)),
        None => (path, None),
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let facts = facts(self.window, cx);
        if facts.front != self.key {
            self.switch_to(facts.front, cx);
        }
        if let Some(text) = self.pending_message.take() {
            self.message.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        if let Some(form) = self.pr.as_mut()
            && let Some((title, body)) = form.pending.take()
        {
            form.title.update(cx, |state, cx| state.set_value(title, window, cx));
            form.body.update(cx, |state, cx| state.set_value(body, window, cx));
        }
        let state = facts.front.and_then(|key| super::state(key, cx)).cloned();
        if let (Some(key), Some(status)) = (facts.front, state.as_ref().and_then(GitState::status)) {
            self.follow_open_file(key, status, cx);
        }

        let theme = cx.theme().clone();
        let chrome = look::Chrome::of(&theme);
        let body: AnyElement = match (facts.front, state) {
            (None, _) => self.empty(t!("changes-no-session"), &theme),
            (Some(_), _) if !facts.connected => {
                self.empty(t!("changes-not-connected", host = facts.host.as_str()), &theme)
            }
            (Some(_), None) => self.empty(t!("changes-looking"), &theme),
            (Some(_), Some(GitState::NotARepository)) => {
                self.empty(t!("changes-not-a-repository", folder = facts.folder.as_str()), &theme)
            }
            (Some(_), Some(GitState::Failed { failure })) => {
                self.empty(words::describe(&CallError::git(failure), &facts.host), &theme)
            }
            (Some(key), Some(GitState::Repository(status))) => self.repository(key, &status, &facts, cx),
        };

        let edge = div()
            .id("changes-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(look::SPLIT_GRAB))
            .cursor_col_resize()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_drag(Edge, |_, _, _, cx| cx.new(|_| Nothing));
        v_flex()
            .id("changes")
            .debug_selector(|| "changes-panel".into())
            .relative()
            .flex_none()
            .w(px(self.width))
            .max_w(gpui_kit::relative(ISLAND_SHARE))
            .min_w(px(NARROWEST))
            .h_full()
            .border_l_1()
            .border_color(chrome.edge)
            .overflow_hidden()
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Edge>, window, cx| {
                let right = event.bounds.right();
                let wanted = f32::from(right - event.event.position.x);
                let most = f32::from(window.viewport_size().width) * MAX_SHARE;
                this.width = wanted.clamp(MIN_WIDTH, most.max(MIN_WIDTH));
                cx.notify();
            }))
            .child(self.title_bar(&theme))
            .child(body)
            .child(edge)
    }
}

impl ChangesPanel {
    /// As tall as the island's tab bars, so the panel's top lines up with
    /// the terminal's.
    fn title_bar(&self, theme: &Theme) -> impl IntoElement + use<> {
        use molf_keymap::actions::workspace::ToggleChanges;
        h_flex()
            .flex_none()
            .h(rems_from_px(look::TAB_BAR_HEIGHT))
            .px(rems_from_px(12.))
            .gap_2()
            .child(Icon::new(Glyph::Diff).size_3p5().text_color(theme.muted_foreground))
            .child(div().flex_1().text_size(rems_from_px(look::TEXT_LABEL)).child(t!("changes-title")))
            .child(
                Button::new("changes-close")
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .accessibility_label(t!("changes-close"))
                    .tooltip_with_action(t!("changes-close"), &ToggleChanges, None)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleChanges), cx)),
            )
    }

    fn empty(&self, text: String, theme: &Theme) -> AnyElement {
        div()
            .flex_1()
            .p(rems_from_px(16.))
            .text_size(rems_from_px(look::TEXT_BODY))
            .text_color(theme.muted_foreground)
            .child(text)
            .into_any_element()
    }

    fn repository(&mut self, key: Key, status: &GitStatus, facts: &Facts, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let share = self.share_button(key, cx);
        let header = self.header(status, share, &theme);
        let files = self.files(key, status, &theme, cx);
        let diff = self.open.as_ref().map(|_| self.diff_view(facts, &theme, cx));
        let commit = self.commit_box(status, facts, cx);
        v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(
                // With a diff open the list keeps a third of the height.
                div()
                    .id("changes-files")
                    .flex_none()
                    .when(diff.is_some(), |el| el.max_h(gpui_kit::relative(0.3)))
                    .when(diff.is_none(), |el| el.flex_1().min_h_0())
                    .overflow_y_scroll()
                    .px(rems_from_px(look::CONTENT_INSET))
                    .child(files),
            )
            .children(diff)
            .child(commit)
            .into_any_element()
    }

    /// "Share diff" (D405): the open file's diff, or every change, published
    /// through the session's host — which reads the repository itself. Only
    /// while that host has a paste service connected.
    fn share_button(&self, key: Key, cx: &App) -> Option<AnyElement> {
        use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
        if !shell::shell(cx).read(cx).paste_ready(key.host) {
            return None;
        }
        let open = self.open.as_ref().map(|open| open.file.path.clone());
        let share = move |path: Option<String>, cx: &mut App| {
            let source = molf_proto::PasteSource::Diff { session: wire(key), path };
            shell::later(cx, move |shell, _| shell.publish(key.host, source, None, None));
        };
        let button = Button::new("changes-share")
            .debug_selector(|| "changes-share".into())
            .label(t!("changes-share"))
            .ghost()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = match open.clone() {
                    Some(path) => menu.item(
                        PopupMenuItem::new(t!("changes-share-file"))
                            .on_click(move |_, _, cx| share(Some(path.clone()), cx)),
                    ),
                    None => menu,
                };
                menu.item(PopupMenuItem::new(t!("changes-share-all")).on_click(move |_, _, cx| share(None, cx)))
            });
        Some(button.into_any_element())
    }

    /// The branch, how far it is from its upstream, and the lines all told.
    fn header(&self, status: &GitStatus, share: Option<AnyElement>, theme: &Theme) -> impl IntoElement + use<> {
        let branch: SharedString = match &status.branch {
            Some(branch) => branch.clone().into(),
            None => t!("changes-detached").into(),
        };
        let (added, removed) = status.totals();
        let far = |count: u32, words: String| {
            (count > 0).then(|| div().flex_none().text_color(theme.muted_foreground).child(words))
        };
        v_flex()
            .flex_none()
            .px(rems_from_px(12.))
            .py(rems_from_px(8.))
            .gap(rems_from_px(2.))
            .child(
                h_flex()
                    .gap_2()
                    .text_size(rems_from_px(look::TEXT_BODY))
                    .child(Icon::new(Glyph::Branch).size_3p5().text_color(theme.muted_foreground))
                    .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(branch))
                    .child(div().flex_1())
                    .child(line_counts(added, removed, theme))
                    .children(share),
            )
            .child(
                h_flex()
                    .gap_2()
                    .text_size(rems_from_px(look::TEXT_SMALL))
                    .text_color(theme.muted_foreground)
                    .whitespace_nowrap()
                    .children(status.upstream.clone().map(|upstream| {
                        // A long remote branch is cut, not pushed out of a
                        // narrow panel (D436).
                        div()
                            .debug_selector(|| "changes-upstream".into())
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(upstream)
                    }))
                    .children(far(status.ahead, t!("changes-ahead", count = status.ahead)))
                    .children(far(status.behind, t!("changes-behind", count = status.behind)))
                    .child(div().flex_1())
                    .child(div().flex_none().child(match status.files.len() {
                        0 => t!("changes-clean"),
                        count => t!("changes-files", count = count),
                    })),
            )
            .when(status.truncated, |el| {
                el.child(
                    div()
                        .text_size(rems_from_px(look::TEXT_SMALL))
                        .text_color(theme.warning)
                        .child(t!("changes-truncated", count = status.files.len())),
                )
            })
    }

    fn files(&self, key: Key, status: &GitStatus, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.open.as_ref().map(|open| open.file.path.clone());
        let hover = theme.list_hover;
        let active = theme.list_active;
        v_flex().pb(rems_from_px(4.)).children(status.files.iter().enumerate().map(|(index, file)| {
            let (letter, name_of_change, color) = letter(file.change(), theme);
            let (name, dir) = split_path(&file.path);
            let is_selected = selected.as_deref() == Some(file.path.as_str());
            let clicked = file.clone();
            let tooltip: SharedString = match (file.change(), &file.from) {
                (GitChange::Renamed, Some(from)) => t!("changes-renamed-from", path = from.as_str()).into(),
                (GitChange::Copied, Some(from)) => t!("changes-copied-from", path = from.as_str()).into(),
                _ => name_of_change.into(),
            };
            h_flex()
                .id(("changes-file", index))
                .debug_selector(move || format!("changes-file-{index}"))
                .h(rems_from_px(26.))
                .px(rems_from_px(6.))
                .gap_2()
                .rounded(rems_from_px(look::HOVER_RADIUS))
                .text_size(rems_from_px(look::TEXT_BODY))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .when(is_selected, |s| s.bg(active))
                .child(
                    div()
                        .id(("changes-letter", index))
                        .flex_none()
                        .w(rems_from_px(12.))
                        .text_size(rems_from_px(look::TEXT_SMALL))
                        .text_color(color)
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                        })
                        .child(letter),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(gpui_kit::relative(0.6))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(name.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(rems_from_px(look::TEXT_SMALL))
                        .text_color(theme.muted_foreground)
                        .children(dir.map(str::to_string)),
                )
                .child(match file.lines {
                    Some((added, removed)) => div()
                        .text_size(rems_from_px(look::TEXT_SMALL))
                        .child(line_counts(added, removed, theme))
                        .into_any_element(),
                    None => div()
                        .flex_none()
                        .text_size(rems_from_px(look::TEXT_SMALL))
                        .text_color(theme.muted_foreground)
                        .child(t!("changes-binary"))
                        .into_any_element(),
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.open.as_ref().is_some_and(|open| open.file.path == clicked.path) {
                        this.open = None;
                    } else {
                        this.show_file(key, clicked.clone(), cx);
                    }
                    cx.notify();
                }))
        }))
    }

    fn diff_view(&self, facts: &Facts, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = &self.open else { return div().into_any_element() };
        let muted = theme.muted_foreground;
        let path = match &open.file.from {
            Some(from) => t!("changes-diff-moved", from = from.as_str(), path = open.file.path.as_str()),
            None => open.file.path.clone(),
        };
        let bar = h_flex()
            .flex_none()
            .px(rems_from_px(8.))
            .py(rems_from_px(4.))
            .gap_2()
            .border_t_1()
            .border_color(look::Chrome::of(theme).edge)
            .child(
                Button::new("changes-diff-close")
                    .icon(IconName::ArrowLeft)
                    .ghost()
                    .xsmall()
                    .accessibility_label(t!("changes-diff-close"))
                    .tooltip(t!("changes-diff-close"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.open = None;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(rems_from_px(look::TEXT_SMALL))
                    .font_family(facts.mono.clone())
                    .child(path),
            );
        let note = |text: String| {
            div()
                .p(rems_from_px(12.))
                .text_size(rems_from_px(look::TEXT_BODY))
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let content = match &open.diff {
            None => note(t!("changes-diff-loading")),
            Some(Err(error)) => note(error.clone()),
            Some(Ok(shown)) if shown.binary => note(t!("changes-diff-binary")),
            Some(Ok(shown)) if shown.lines.is_empty() => note(t!("changes-diff-empty")),
            Some(Ok(shown)) => {
                let lines = shown.lines.clone();
                let digits = lines.iter().filter_map(|l| l.new.max(l.old)).max().unwrap_or(1).to_string().len().max(3);
                let size = facts.font_size;
                let mono = facts.mono.clone();
                let truncated = shown.truncated;
                let count = lines.len();
                let list = uniform_list(
                    "changes-diff",
                    count,
                    cx.processor(move |_, range: Range<usize>, _, cx| {
                        let theme = cx.theme();
                        range.map(|index| diff_row(&lines[index], digits, size, &mono, theme)).collect::<Vec<_>>()
                    }),
                )
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .with_width_from_item(shown.widest)
                .track_scroll(&self.diff_scroll)
                .flex_1()
                .size_full();
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .when(truncated, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px(rems_from_px(12.))
                                .py(rems_from_px(4.))
                                .text_size(rems_from_px(look::TEXT_SMALL))
                                .text_color(theme.warning)
                                .child(t!("changes-diff-truncated")),
                        )
                    })
                    .into_any_element()
            }
        };
        v_flex().flex_1().min_h_0().child(bar).child(content).into_any_element()
    }

    fn commit_box(&self, status: &GitStatus, facts: &Facts, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let busy = self.busy;
        let idle = busy.is_none();
        let dirty = !status.is_clean();
        let on_branch = status.branch.is_some();
        // A new branch, or commits the upstream lacks: there is something
        // to push.
        let can_push = on_branch && status.remote && (status.upstream.is_none() || status.ahead > 0);
        // Pushed to a branch of its own, nothing left to push: ready for a
        // pull request. Not from the branch everybody merges into.
        let mainline = matches!(status.branch.as_deref(), Some("main" | "master"));
        let can_pr = on_branch && status.remote && status.upstream.is_some() && status.ahead == 0 && !mainline;
        let both = status.has_staged() && status.has_unstaged();

        let message = div()
            .capture_action(cx.listener(|this, action: &Enter, _, cx| {
                // ⌘⏎ commits and pushes; the field would take it for a newline.
                if action.secondary {
                    cx.stop_propagation();
                    this.commit(true, cx);
                }
            }))
            .child(Textarea::new(&self.message).small().font_family(facts.mono.clone()).disabled(!idle));
        let suggest = facts.claude.then(|| {
            Button::new("changes-suggest")
                .debug_selector(|| "changes-suggest".into())
                .label(t!("changes-suggest"))
                .ghost()
                .xsmall()
                .loading(busy == Some(Busy::Suggest))
                .disabled(!idle || !dirty)
                .tooltip(t!("changes-suggest-about", host = facts.host.as_str()))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.suggest(cx)))
        });
        let staged_only = both.then(|| {
            Checkbox::new("changes-staged-only")
                .label(t!("changes-staged-only"))
                .checked(self.staged_only)
                .small()
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.staged_only = *checked;
                    cx.notify();
                }))
        });
        // What does not fit goes onto a line of its own, at the right
        // (D436): on a narrow panel the buttons stood past its edge.
        let commit_row = h_flex()
            .debug_selector(|| "changes-commit-row".into())
            .flex_wrap()
            .justify_end()
            .gap_1()
            .children(suggest.map(|suggest| div().mr_auto().child(suggest)))
            .child(
                Button::new("changes-commit")
                    .debug_selector(|| "changes-commit".into())
                    .label(t!("changes-commit"))
                    .outline()
                    .small()
                    .loading(busy == Some(Busy::Commit))
                    .disabled(!idle || !dirty)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.commit(false, cx))),
            )
            .child(
                Button::new("changes-commit-push")
                    .debug_selector(|| "changes-commit-push".into())
                    .label(t!("changes-commit-push"))
                    .primary()
                    .small()
                    .loading(busy == Some(Busy::CommitPush) || (busy == Some(Busy::Push) && dirty))
                    .disabled(!idle || !dirty || !on_branch || !status.remote)
                    .tooltip(if cfg!(target_os = "macos") {
                        t!("changes-commit-push-key")
                    } else {
                        t!("changes-commit-push-key-other")
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.commit(true, cx))),
            );
        let push_row = (can_push && !dirty).then(|| {
            h_flex().gap_1().child(div().flex_1()).child(
                Button::new("changes-push")
                    .label(t!("changes-push"))
                    .primary()
                    .small()
                    .loading(busy == Some(Busy::Push))
                    .disabled(!idle)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.push(cx))),
            )
        });
        let pr_row = (can_pr && self.pr.is_none()).then(|| {
            h_flex().gap_1().child(div().flex_1()).child(
                Button::new("changes-open-pr")
                    .label(t!("changes-open-pr"))
                    .outline()
                    .small()
                    .disabled(!idle)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_pr_form(window, cx))),
            )
        });
        let pr_form = self.pr.as_ref().map(|form| self.pr_form(form, &theme, cx));
        let outcome = self.outcome(facts, &theme);
        v_flex()
            .flex_none()
            .gap(rems_from_px(6.))
            .p(rems_from_px(10.))
            .border_t_1()
            .border_color(look::Chrome::of(&theme).edge)
            .children(staged_only)
            .when(dirty, |el| el.child(message).child(commit_row))
            .children(push_row)
            .children(pr_row)
            .children(pr_form)
            .child(outcome)
    }

    fn pr_form(&self, form: &PrForm, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let busy = self.busy;
        let idle = busy.is_none();
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_size(rems_from_px(look::TEXT_SMALL))
                    .text_color(theme.muted_foreground)
                    .child(t!("changes-open-pr")),
            )
            .child(Input::new(&form.title).small().disabled(!idle))
            .child(Textarea::new(&form.body).small().disabled(!idle))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_1()
                    .child(
                        div().mr_auto().child(
                            Checkbox::new("changes-pr-draft")
                                .label(t!("changes-pr-draft"))
                                .checked(form.draft)
                                .small()
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(form) = this.pr.as_mut() {
                                        form.draft = *checked;
                                    }
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(Button::new("changes-pr-cancel").label(t!("changes-pr-cancel")).ghost().small().on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.pr = None;
                            if this.busy == Some(Busy::Draft) {
                                this.busy = None;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(
                        Button::new("changes-pr-create")
                            .label(t!("changes-pr-create"))
                            .primary()
                            .small()
                            .loading(busy == Some(Busy::Pr) || busy == Some(Busy::Draft))
                            .disabled(!idle)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.create_pr(cx))),
                    ),
            )
    }

    /// What is being done now, and what the last action came to.
    fn outcome(&self, facts: &Facts, theme: &Theme) -> impl IntoElement + use<> {
        let working = self.busy.map(|busy| {
            let text = match busy {
                Busy::Commit | Busy::CommitPush => t!("changes-committing"),
                Busy::Push => t!("changes-pushing"),
                Busy::Suggest => t!("changes-suggesting", host = facts.host.as_str()),
                Busy::Draft => t!("changes-drafting"),
                Busy::Pr => t!("changes-pr-creating"),
            };
            div().text_size(rems_from_px(look::TEXT_SMALL)).text_color(theme.muted_foreground).child(text)
        });
        let said = self.said.iter().map(|said| {
            let color = if said.ok { theme.muted_foreground } else { theme.danger };
            let url = said.url.clone();
            h_flex()
                .gap_2()
                .text_size(rems_from_px(look::TEXT_SMALL))
                .text_color(color)
                .child(div().flex_1().min_w_0().child(said.text.clone()))
                .children(url.map(|url| {
                    Button::new(SharedString::from(format!("changes-view-{url}")))
                        .label(t!("changes-pr-view"))
                        .link()
                        .xsmall()
                        .tooltip(url.clone())
                        .on_click(move |_, _, cx| cx.open_url(&url))
                }))
        });
        v_flex().gap_1().children(working).children(said)
    }
}

/// One row of a diff: the old and the new number, the sign, the text.
fn diff_row(line: &Line, digits: usize, size: f32, mono: &SharedString, theme: &Theme) -> AnyElement {
    let muted = theme.muted_foreground;
    let (color, fill, sign) = match line.kind {
        Kind::Added => (added_color(theme), Some(added_color(theme).opacity(LINE_FILL_ALPHA)), "+"),
        Kind::Removed => (removed_color(theme), Some(removed_color(theme).opacity(LINE_FILL_ALPHA)), "-"),
        Kind::Context => (theme.foreground, None, " "),
        Kind::Hunk => (muted, Some(theme.secondary), ""),
        Kind::Meta => (muted, None, ""),
    };
    // A monospace digit is about 0.6 of the size.
    let gutter = rems_from_px(size * 0.62 * digits as f32 + 8.);
    let number = |n: Option<u32>| {
        div()
            .flex_none()
            .w(gutter)
            .pr(rems_from_px(6.))
            .text_right()
            .text_color(muted.opacity(0.7))
            .children(n.map(|n| n.to_string()))
    };
    let numbered = matches!(line.kind, Kind::Added | Kind::Removed | Kind::Context);
    h_flex()
        .w_full()
        .h(rems_from_px((size * 1.45).round()))
        .font_family(mono.clone())
        .text_size(rems_from_px(size))
        .whitespace_nowrap()
        .when_some(fill, |row, fill| row.bg(fill))
        .when(numbered, |row| row.child(number(line.old)).child(number(line.new)))
        .child(div().flex_none().w(rems_from_px(size * 0.62 + 4.)).text_color(color).child(sign))
        .child(div().pr(rems_from_px(12.)).text_color(color).child(line.text.clone()))
        .into_any_element()
}
