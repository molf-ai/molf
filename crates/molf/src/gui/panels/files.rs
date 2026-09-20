//! Files: a lazy tree of the folder a person opened (V11, V12, D63).
//!
//! The daemon lists only the directories that were asked for; this panel keeps
//! what is expanded and what is selected, and nothing else. There is no walk of
//! the project and no index. The root is set by an explicit Open folder —
//! neither focus, nor `cd`, nor a Git pin ever moves it — and a file opened
//! from here is an ordinary tab, not the panel's content.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, PathPromptOptions, Render, ScrollStrategy, SharedString,
    Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent},
    h_flex, v_flex,
};
use molf_keymap::registry::actions::files::*;
use molf_proto::{Call, CallResult, DirEntry, DirectoryListing, DirectoryStatus, EntryKind, WirePath};

use crate::{
    gui::{
        control::control,
        state::{TabAddress, ViewMode, WindowId},
        workspace::{Workspace, short_path},
    },
    t,
};

pub const NAME: &str = "Files";

const ROW_HEIGHT: f32 = 24.;

#[derive(Default)]
struct Folder {
    entries: Vec<DirEntry>,
    status: DirectoryStatus,
    /// Identifies the state of the directory the portions were cut from.
    revision: String,
    /// More to come (V12): shown as "Load more", never glued on silently.
    continuation: Option<String>,
    loading: bool,
    /// The newest request for this folder; an older answer is dropped.
    request: u64,
}

#[derive(Clone)]
enum Row {
    Entry { path: PathBuf, depth: usize, entry: DirEntry, expanded: bool },
    LoadMore { folder: PathBuf, depth: usize },
    Status { depth: usize, text: String },
}

pub struct FilesPanel {
    workspace: Entity<Workspace>,
    window: WindowId,
    focus: FocusHandle,
    root: Option<PathBuf>,
    /// Relative to the root; the root itself is the empty path.
    expanded: BTreeSet<PathBuf>,
    folders: HashMap<PathBuf, Folder>,
    selected: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    next_request: u64,
    _subscriptions: Vec<Subscription>,
}

impl FilesPanel {
    pub fn new(window: WindowId, workspace: Entity<Workspace>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let saved = workspace.update(cx, |ws, _| {
            let record = ws.windows.get_mut(&window)?;
            record.files_panel = Some(this);
            Some(record.files.clone())
        });
        let saved = saved.unwrap_or_default();
        let mut panel = Self {
            workspace,
            window,
            focus: cx.focus_handle(),
            root: saved.root.clone(),
            expanded: saved.expanded.into_iter().collect(),
            folders: HashMap::new(),
            selected: saved.selected,
            scroll: UniformListScrollHandle::new(),
            next_request: 1,
            _subscriptions: Vec::new(),
        };
        // Restored: only the branches that were open are read again, and a
        // root that is gone shows as missing — never swapped for a cwd (ST5).
        if panel.root.is_some() {
            panel.reload_all(cx);
        }
        panel
    }

    pub fn focus_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The first call on a window that has no root yet takes the folder of
        // the active tab (V11). After that only Open folder moves it.
        if self.root.is_none() {
            let source = {
                let ws = self.workspace.read(cx);
                ws.source_of(ws.windows.get(&self.window).and_then(|r| r.active_tab)).map(|s| s.cwd)
            };
            if let Some(cwd) = source {
                self.set_root(cwd, cx);
            }
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Open folder: documents stay open, no project is registered (V11).
    pub fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.unwatch_all(cx);
        self.root = Some(root);
        self.expanded.clear();
        self.folders.clear();
        self.selected = None;
        self.reload_all(cx);
        self.persist(cx);
        cx.notify();
    }

    fn persist(&self, cx: &mut Context<Self>) {
        let (root, expanded, selected, window) = (self.root.clone(), self.expanded.iter().cloned().collect(), self.selected.clone(), self.window);
        self.workspace.update(cx, |ws, _| {
            if let Some(record) = ws.windows.get_mut(&window) {
                record.files.root = root;
                record.files.expanded = expanded;
                record.files.selected = selected;
            }
        });
        // Dock serialization reads every panel; wait until this panel is released.
        let workspace = self.workspace.clone();
        cx.defer(move |cx| workspace.read(cx).save(cx));
    }

    // ------------------------------------------------------------ listing

    fn reload_all(&mut self, cx: &mut Context<Self>) {
        self.load(PathBuf::new(), false, cx);
        for folder in self.expanded.clone() {
            self.load(folder, false, cx);
        }
    }

    fn load(&mut self, folder: PathBuf, more: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let Some(client) = self.workspace.read(cx).client(cx) else { return };
        let request = self.next_request;
        self.next_request += 1;
        let first_load = !self.folders.contains_key(&folder);
        let state = self.folders.entry(folder.clone()).or_default();
        state.loading = true;
        state.request = request;
        let continuation = if more { state.continuation.clone() } else { None };
        let reply = client.request(Call::DirectoryList {
            root: WirePath::new(root.clone()),
            path: WirePath::new(folder.clone()),
            request,
            continuation,
        });
        // Watched while it is open and the panel is there (V12).
        if first_load {
            self.workspace.update(cx, |ws, cx| ws.watch_directory(&root, &folder, cx));
        }
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |panel, cx| {
                if let Ok(CallResult::Directory(listing)) = result {
                    panel.listed(root, folder, listing, more, cx);
                }
            });
        })
        .detach();
    }

    fn listed(&mut self, root: PathBuf, folder: PathBuf, listing: DirectoryListing, more: bool, cx: &mut Context<Self>) {
        // A late answer for a root that has been replaced, or for an older
        // request of the same folder, draws nothing (V12).
        if self.root.as_ref() != Some(&root) {
            return;
        }
        let Some(state) = self.folders.get_mut(&folder) else { return };
        if state.request != listing.request {
            return;
        }
        state.loading = false;
        state.status = listing.status;
        // Portions of two different states of a directory are never glued
        // together: another revision replaces what is there.
        if more && state.revision == listing.revision {
            state.entries.extend(listing.entries);
        } else {
            state.entries = listing.entries;
        }
        state.revision = listing.revision;
        state.continuation = listing.continuation;
        cx.notify();
    }

    /// The daemon says a watched directory may have changed: it is listed
    /// again, and neither the selection nor the scroll position move.
    pub fn directory_changed(&mut self, root: &Path, folder: &Path, cx: &mut Context<Self>) {
        if self.root.as_deref() == Some(root) && (folder.as_os_str().is_empty() || self.expanded.contains(folder)) {
            self.load(folder.to_path_buf(), false, cx);
        }
    }

    fn unwatch_all(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let folders: Vec<PathBuf> = self.folders.keys().cloned().collect();
        self.workspace.update(cx, |ws, cx| {
            for folder in folders {
                ws.unwatch_directory(&root, &folder, cx);
            }
        });
    }

    fn collapse(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        // Everything under it folds with it, and none of it is watched any more.
        let gone: Vec<PathBuf> = self.expanded.iter().filter(|p| p.starts_with(folder)).cloned().collect();
        for path in gone {
            self.expanded.remove(&path);
            self.folders.remove(&path);
            self.workspace.update(cx, |ws, cx| ws.unwatch_directory(&root, &path, cx));
        }
        self.persist(cx);
        cx.notify();
    }

    fn expand(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if self.expanded.insert(folder.clone()) {
            self.load(folder, false, cx);
            self.persist(cx);
        }
        cx.notify();
    }

    // ------------------------------------------------------------ rows

    fn rows(&self, cx: &App) -> Vec<Row> {
        let show_hidden = self.workspace.read(cx).settings.settings().files.show_hidden;
        let mut rows = Vec::new();
        self.push_folder(Path::new(""), 0, show_hidden, &mut rows);
        rows
    }

    fn push_folder(&self, folder: &Path, depth: usize, show_hidden: bool, rows: &mut Vec<Row>) {
        let Some(state) = self.folders.get(folder) else { return };
        // Each state is a sentence of its own, next to the thing it is about.
        let status = match state.status {
            DirectoryStatus::Ready if state.entries.is_empty() && !state.loading => Some(t!("files-empty")),
            DirectoryStatus::Ready => None,
            DirectoryStatus::Missing => Some(t!("files-missing")),
            DirectoryStatus::PermissionDenied => Some(t!("files-permission-denied")),
            DirectoryStatus::NotDirectory => Some(t!("files-not-a-folder")),
            DirectoryStatus::Error | DirectoryStatus::Unknown => Some(t!("files-error")),
        };
        if state.loading && state.entries.is_empty() {
            rows.push(Row::Status { depth, text: t!("files-loading") });
        }
        for entry in &state.entries {
            let name = entry.name.as_path();
            if !show_hidden && name.to_string_lossy().starts_with('.') {
                continue;
            }
            let path = folder.join(name);
            let expanded = entry.kind == EntryKind::Directory && self.expanded.contains(&path);
            rows.push(Row::Entry { path: path.clone(), depth, entry: entry.clone(), expanded });
            if expanded {
                self.push_folder(&path, depth + 1, show_hidden, rows);
            }
        }
        if let Some(text) = status {
            rows.push(Row::Status { depth, text });
        }
        if state.continuation.is_some() {
            rows.push(Row::LoadMore { folder: folder.to_path_buf(), depth });
        }
    }

    fn selected_index(&self, rows: &[Row]) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        rows.iter().position(|row| matches!(row, Row::Entry { path, .. } if path == selected))
    }

    fn select_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let entries: Vec<usize> = rows.iter().enumerate().filter(|(_, r)| matches!(r, Row::Entry { .. })).map(|(i, _)| i).collect();
        if entries.is_empty() {
            return;
        }
        let current = self.selected_index(&rows).and_then(|ix| entries.iter().position(|e| *e == ix));
        let next = match current {
            Some(i) => (i as isize + delta).clamp(0, entries.len() as isize - 1) as usize,
            None => 0,
        };
        if let Row::Entry { path, .. } = &rows[entries[next]] {
            self.selected = Some(path.clone());
            self.scroll.scroll_to_item(entries[next], ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn entry_at(&self, path: &Path, cx: &App) -> Option<DirEntry> {
        self.rows(cx).into_iter().find_map(|row| match row {
            Row::Entry { path: p, entry, .. } if p == path => Some(entry),
            _ => None,
        })
    }

    // ------------------------------------------------------------ opening

    fn open_file(&mut self, path: &Path, split: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let address = TabAddress::File { root, path: path.to_path_buf(), mode: ViewMode::Source, language: None };
        let window = self.window;
        self.workspace.update(cx, |ws, cx| ws.open_document(window, address, split, cx));
    }

    fn activate(&mut self, path: PathBuf, split: bool, cx: &mut Context<Self>) {
        let Some(entry) = self.entry_at(&path, cx) else { return };
        self.selected = Some(path.clone());
        match entry.kind {
            EntryKind::Directory if entry.outside_root => {
                // A link that leads out of the root is shown, not followed;
                // going there is an explicit Open folder (V12).
                cx.notify();
            }
            EntryKind::Directory => {
                if self.expanded.contains(&path) { self.collapse(&path, cx) } else { self.expand(path, cx) }
            }
            EntryKind::File => self.open_file(&path, split, cx),
            // Devices, sockets and FIFOs are listed and never read.
            EntryKind::Special | EntryKind::Unknown => cx.notify(),
        }
        self.persist(cx);
    }

    // ------------------------------------------------------------ actions

    fn on_open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(root) = paths.into_iter().next()
            {
                let _ = this.update(cx, |panel, cx| panel.set_root(root, cx));
            }
        })
        .detach();
    }

    fn on_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.select_by(1, cx);
    }

    fn on_select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.select_by(-1, cx);
    }

    /// Right: a folded folder opens; an open one hands the selection to its
    /// first child.
    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else { return self.select_by(0, cx) };
        match self.entry_at(&path, cx) {
            Some(entry) if entry.kind == EntryKind::Directory && !entry.outside_root => {
                if self.expanded.contains(&path) { self.select_by(1, cx) } else { self.expand(path, cx) }
            }
            _ => {}
        }
    }

    /// Left: an open folder folds; a leaf goes to its parent.
    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else { return };
        if self.expanded.contains(&path) {
            self.collapse(&path, cx);
        } else if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            self.selected = Some(parent.to_path_buf());
            cx.notify();
        }
    }

    fn on_open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected.clone() {
            self.activate(path, false, cx);
        }
    }

    fn on_open_in_split(&mut self, _: &OpenInSplit, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected.clone() {
            self.activate(path, true, cx);
        }
    }

    fn on_refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.reload_all(cx);
    }

    /// Reveals the file of the active tab. Outside the root it says so and
    /// offers Open folder; it never moves the root by itself (V11).
    fn on_reveal_active_file(&mut self, _: &RevealActiveFile, _: &mut Window, cx: &mut Context<Self>) {
        let target = {
            let ws = self.workspace.read(cx);
            ws.windows.get(&self.window).and_then(|r| r.active_tab).and_then(|t| ws.tabs.get(&t)).and_then(|t| match &t.address {
                TabAddress::File { root, path, .. } | TabAddress::Diff { root, path, .. } => Some(root.join(path)),
                _ => None,
            })
        };
        let (Some(target), Some(root)) = (target, self.root.clone()) else { return };
        let Ok(relative) = target.strip_prefix(&root) else {
            self.workspace.update(cx, |_, cx| cx.emit(crate::gui::workspace::Notice(t!("files-outside-root"))));
            return;
        };
        let mut folder = PathBuf::new();
        for part in relative.parent().into_iter().flat_map(|p| p.components()) {
            folder.push(part);
            self.expand(folder.clone(), cx);
        }
        self.selected = Some(relative.to_path_buf());
        self.persist(cx);
        cx.notify();
    }

    fn render_row(&self, row: &Row, icons: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let (muted, hover, active_bg, active_fg, warning) = (theme.muted_foreground, theme.list_hover, theme.list_active, theme.foreground, theme.warning);
        match row {
            Row::Status { depth, text } => div()
                .h(px(ROW_HEIGHT))
                .pl(px(10. + 14. * *depth as f32))
                .text_xs()
                .text_color(muted)
                .flex()
                .items_center()
                .child(SharedString::from(text.clone()))
                .into_any_element(),
            Row::LoadMore { folder, depth } => {
                let folder = folder.clone();
                div()
                    .id(SharedString::from(format!("more-{}", folder.display())))
                    .h(px(ROW_HEIGHT))
                    .pl(px(10. + 14. * *depth as f32))
                    .flex()
                    .items_center()
                    .child(
                        Button::new("load-more")
                            .label(t!("files-load-more"))
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| this.load(folder.clone(), true, cx))),
                    )
                    .into_any_element()
            }
            Row::Entry { path, depth, entry, expanded } => {
                let selected = self.selected.as_ref() == Some(path);
                let name = SharedString::from(entry.name.display());
                let is_dir = entry.kind == EntryKind::Directory;
                // The icon never replaces the name, and an unknown kind gets
                // the general one (V11).
                let icon = match (is_dir, *expanded) {
                    (true, true) => IconName::FolderOpen,
                    (true, false) => IconName::Folder,
                    (false, _) => IconName::File,
                };
                let path = path.clone();
                control(gpui::Role::TreeItem, name.clone())
                    .id(SharedString::from(format!("file-{}", path.display())))
                    .h(px(ROW_HEIGHT))
                    .pl(px(6. + 14. * *depth as f32))
                    .pr(px(6.))
                    .gap(px(5.))
                    .flex()
                    .items_center()
                    .text_sm()
                    .cursor_pointer()
                    .when(selected, |s| s.bg(active_bg).text_color(active_fg))
                    .when(!selected, |s| s.hover(|s| s.bg(hover)))
                    .when(is_dir, |s| s.aria_expanded(*expanded))
                    .child(if is_dir {
                        Icon::new(IconName::ChevronRight).size_3().text_color(muted).when(*expanded, |i| i.rotate(gpui::percentage(0.25))).into_any_element()
                    } else {
                        div().w(px(12.)).into_any_element()
                    })
                    .when(icons, |s| s.child(Icon::new(icon).size_4().text_color(muted)))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().when(entry.broken, |d| d.text_color(warning)).child(name))
                    .when(entry.symlink, |s| s.child(Icon::new(IconName::ExternalLink).size_3().text_color(muted)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.activate(path.clone(), false, cx);
                    }))
                    .into_any_element()
            }
        }
    }
}

impl Drop for FilesPanel {
    fn drop(&mut self) {
        // The interest of Files goes with the panel; open documents and Git
        // keep their own (V12). The workspace drops this window's watches when
        // the window goes, so nothing to call from a destructor.
    }
}

impl EventEmitter<PanelEvent> for FilesPanel {}

impl Focusable for FilesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for FilesPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn zoomable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for FilesPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(t!("panel-files"))
    }

    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        Some(vec![
            Button::new("open-folder")
                .icon(IconName::FolderOpen)
                .ghost()
                .xsmall()
                .tooltip(t!("cmd-files-open-folder"))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx)),
            Button::new("refresh-files")
                .icon(IconName::LoaderCircle)
                .ghost()
                .xsmall()
                .tooltip(t!("cmd-files-refresh"))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(Refresh), cx)),
        ])
    }
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icons = self.workspace.read(cx).settings.settings().files.icons;
        let muted = cx.theme().muted_foreground;
        let body = match &self.root {
            // An empty window offers Open folder and nothing else (V11).
            None => v_flex()
                .p(px(12.))
                .gap(px(8.))
                .child(div().text_sm().text_color(muted).child(SharedString::from(t!("files-no-folder"))))
                .child(
                    Button::new("open-folder-empty")
                        .label(t!("cmd-files-open-folder"))
                        .small()
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx)),
                )
                .into_any_element(),
            Some(root) => {
                let rows = self.rows(cx);
                let count = rows.len();
                v_flex()
                    .size_full()
                    .child(
                        h_flex()
                            .h(px(24.))
                            .px(px(8.))
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(SharedString::from(short_path(root))),
                    )
                    .child(
                        uniform_list(
                            "files-rows",
                            count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                let rows = this.rows(cx);
                                range.filter_map(|ix| rows.get(ix).map(|row| this.render_row(row, icons, cx))).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .flex_1(),
                    )
                    .into_any_element()
            }
        };

        v_flex()
            .id("files")
            .size_full()
            .key_context("FilesPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_select_next))
            .on_action(cx.listener(Self::on_select_previous))
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(Self::on_open))
            .on_action(cx.listener(Self::on_open_in_split))
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_reveal_active_file))
            .child(body)
    }
}
