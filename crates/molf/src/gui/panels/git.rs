//! Source Control consumes daemon snapshots; it never runs Git or reads files.
use crate::{
    gui::{
        control::control,
        state::{GitPanelState, TabAddress, ViewMode, WindowId},
        workspace::Workspace,
    },
    t,
};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Render,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*,
    px, uniform_list,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use molf_client::Client;
use molf_keymap::actions::git::*;
use molf_proto::{
    Call, CallResult, DiffSide, Freshness, GitChange, GitContextSource, GitOperation,
    GitOperationKind, GitOutcome, GitRootInfo, GitRootState, GitStageExpectation, GitStatusInfo,
    Observation, WirePath,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

pub const NAME: &str = "Git";
#[derive(Clone, Copy)]
enum Row {
    Heading(DiffSide),
    Entry(DiffSide, usize),
}

pub struct GitPanel {
    workspace: Entity<Workspace>,
    window: WindowId,
    context_id: u32,
    focus: FocusHandle,
    visible: bool,
    client: Option<Arc<Client>>,
    source: Option<GitContextSource>,
    revision: u64,
    context_loading: bool,
    pins: Vec<PathBuf>,
    selected_root: Option<PathBuf>,
    roots: Vec<GitRootInfo>,
    watched: Option<PathBuf>,
    status: Option<Arc<GitStatusInfo>>,
    selected: Option<(DiffSide, WirePath)>,
    selection: Vec<(DiffSide, WirePath)>,
    anchor: Option<(DiffSide, WirePath)>,
    message: Entity<TextareaState>,
    message_root: Option<PathBuf>,
    message_snapshot: String,
    commit_messages: HashMap<String, String>,
    collapsed: [bool; 2],
    _message_subscription: Subscription,
    operations: HashMap<PathBuf, GitOperation>,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl GitPanel {
    pub fn new(
        window: WindowId,
        workspace: Entity<Workspace>,
        window_handle: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let (context_id, saved) = workspace.update(cx, |ws, cx| {
            if let Some(record) = ws.windows.get_mut(&window) {
                record.git_panel = Some(this);
            }
            (
                ws.allocate_git_context(window),
                ws.git_panel_input(window, cx).saved,
            )
        });
        let subscription = cx.observe(&workspace, |this, _, cx| this.sync(cx));
        let message = cx.new(|cx| {
            TextareaState::new(window_handle, cx)
                .auto_grow(1, 5)
                .placeholder(t!("git-commit-message"))
        });
        let message_subscription = cx.subscribe(&message, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(root) = this.message_root.clone() {
                    let value = this.message.read(cx).value().to_string();
                    if value == this.message_snapshot {
                        return;
                    }
                    this.message_snapshot = value.clone();
                    this.workspace.update(cx, |ws, cx| {
                        if value.is_empty() {
                            ws.commit_drafts.remove(&root);
                        } else {
                            ws.commit_drafts.insert(root, value);
                        }
                        cx.notify();
                        let workspace = cx.weak_entity();
                        cx.defer(move |cx| {
                            let _ = workspace.update(cx, |ws, cx| ws.save(cx));
                        });
                    });
                }
                cx.notify();
            }
        });
        Self {
            workspace,
            window,
            context_id,
            focus: cx.focus_handle(),
            visible: false,
            client: None,
            source: None,
            revision: 0,
            context_loading: false,
            pins: saved.pins,
            selected_root: saved.selected,
            roots: vec![],
            watched: None,
            status: None,
            selected: None,
            selection: Vec::new(),
            anchor: None,
            message,
            message_root: None,
            message_snapshot: String::new(),
            commit_messages: HashMap::new(),
            collapsed: [false; 2],
            _message_subscription: message_subscription,
            operations: HashMap::new(),
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let input = self.workspace.read(cx).git_panel_input(self.window, cx);
        let changed_client = match (&self.client, &input.client) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if changed_client {
            for operation in self.operations.values_mut() {
                if operation.outcome == GitOutcome::Running {
                    operation.outcome = GitOutcome::Unknown;
                }
            }
            self.client = input.client;
            self.check_operations(cx);
            self.source = None;
            self.watched = None;
            if let Some(status) = &mut self.status {
                Arc::make_mut(status).freshness = Freshness::Stale;
            }
        }
        let changed_source =
            self.visible && self.client.is_some() && self.source.as_ref() != Some(&input.source);
        if changed_source {
            self.source = Some(input.source.clone());
            self.revision += 1;
            self.context_loading = true;
            let call = Call::GitContextWatch {
                id: self.context_id,
                revision: self.revision,
                source: input.source,
                pinned_roots: self.pins.iter().map(WirePath::new).collect(),
            };
            self.workspace.update(cx, |ws, cx| ws.git_control(call, cx));
        }
        let draft_changed = self
            .selected_root
            .as_ref()
            .and_then(|root| self.workspace.read(cx).commit_drafts.get(root))
            .map(String::as_str)
            .unwrap_or("")
            != self.message_snapshot;
        if changed_client || changed_source || draft_changed {
            cx.notify();
        }
    }

    fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.source = None;
        if visible {
            self.sync(cx);
        } else {
            let window = self.window;
            let context_id = self.context_id;
            self.workspace.update(cx, |ws, cx| {
                ws.git_interest(window, None, cx);
                ws.git_control(Call::GitContextUnwatch { id: context_id }, cx);
            });
            self.watched = None;
            if let Some(status) = &mut self.status {
                Arc::make_mut(status).freshness = Freshness::Stale;
            }
        }
        cx.notify();
    }

    pub fn on_context(
        &mut self,
        id: u32,
        revision: u64,
        roots: &[GitRootInfo],
        resolved_pins: &[WirePath],
        cx: &mut Context<Self>,
    ) {
        if !self.visible || id != self.context_id || revision != self.revision {
            return;
        }
        self.context_loading = false;
        normalize_pins(&mut self.pins, &mut self.selected_root, resolved_pins);
        self.selected_root = choose_root(self.selected_root.as_ref(), roots);
        let replaced = self.status.as_ref().is_some_and(|status| {
            roots
                .iter()
                .find(|root| Some(root.root.as_path()) == self.selected_root.as_deref())
                .is_some_and(|root| root.identity != status.identity)
        });
        self.roots = roots.to_vec();
        if replaced {
            self.status = None;
            self.watched = None;
        }
        self.watch_selected(cx);
        self.persist(cx);
        cx.notify();
    }

    fn watch_selected(&mut self, cx: &mut Context<Self>) {
        if !self.visible || self.client.is_none() || self.watched == self.selected_root {
            return;
        }
        self.status = None;
        self.selected = None;
        self.selection.clear();
        self.anchor = None;
        self.watched = self.selected_root.clone();
        let root = self.watched.clone();
        let window = self.window;
        self.workspace
            .update(cx, |ws, cx| ws.git_interest(window, root, cx));
    }

    fn persist(&self, cx: &mut Context<Self>) {
        let saved = GitPanelState {
            pins: self.pins.clone(),
            selected: self.selected_root.clone(),
        };
        self.workspace
            .update(cx, |ws, cx| ws.save_git_panel(self.window, saved, cx));
    }

    pub fn on_status(&mut self, status: &GitStatusInfo, cx: &mut Context<Self>) {
        if !self.visible || self.selected_root.as_deref() != Some(status.root.as_path()) {
            return;
        }
        if self
            .status
            .as_ref()
            .is_some_and(|old| old.identity == status.identity && old.revision > status.revision)
        {
            return;
        }
        if self
            .roots
            .iter()
            .find(|root| root.root == status.root)
            .is_some_and(|root| {
                !root.identity.is_empty()
                    && !status.identity.is_empty()
                    && root.identity != status.identity
            })
        {
            self.refresh(cx);
            return;
        }
        self.status = Some(Arc::new(status.clone()));
        let exists = |(side, path): &(DiffSide, WirePath)| status.entries.iter().any(|entry| {
            entry.path == *path && match side {
                DiffSide::Staged => entry.is_staged(),
                DiffSide::Changes => entry.is_changed(),
            }
        });
        self.selection.retain(exists);
        if self.selected.as_ref().is_some_and(|item| !exists(item)) {
            self.selected = None;
        }
        if self.anchor.as_ref().is_some_and(|item| !exists(item)) {
            self.anchor = None;
        }
        cx.notify();
    }

    pub fn on_operation(&mut self, operation: &GitOperation, cx: &mut Context<Self>) {
        let root = operation.root.0.clone();
        let accept = match self.operations.get(&root) {
            Some(previous) if previous.operation_id == operation.operation_id => {
                matches!(previous.outcome, GitOutcome::Running | GitOutcome::Unknown)
            }
            _ => operation.outcome == GitOutcome::Running,
        };
        if accept {
            if matches!(
                operation.outcome,
                GitOutcome::Failed { .. } | GitOutcome::Cancelled
            ) {
                self.commit_messages.remove(&operation.operation_id);
            }
            if matches!(operation.outcome, GitOutcome::Succeeded { .. }) {
                if let Some(submitted) = self.commit_messages.remove(&operation.operation_id) {
                    let cleared = self.workspace.update(cx, |ws, cx| {
                        if ws.commit_drafts.get(&root) == Some(&submitted) {
                            ws.commit_drafts.remove(&root);
                            cx.notify();
                            let workspace = cx.weak_entity();
                            cx.defer(move |cx| {
                                let _ = workspace.update(cx, |ws, cx| ws.save(cx));
                            });
                            true
                        } else {
                            false
                        }
                    });
                    if cleared && self.message_root.as_ref() == Some(&root) {
                        self.message_root = None;
                    }
                }
            }
            self.operations.insert(root, operation.clone());
            cx.notify();
        }
    }

    fn check_operations(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let pending: Vec<_> = self
            .operations
            .values()
            .filter(|op| op.outcome == GitOutcome::Unknown)
            .cloned()
            .collect();
        for operation in pending {
            let connection = client.clone();
            let reply = client.request(Call::GitOperationOutcome {
                operation_id: operation.operation_id.clone(),
            });
            cx.spawn(async move |this, cx| {
                if let Ok(CallResult::GitOperation(result)) = reply.await {
                    let _ = this.update(cx, |this, cx| {
                        if this
                            .client
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &connection))
                            && this.operations.get(operation.root.as_path()).is_some_and(
                                |current| current.operation_id == operation.operation_id,
                            )
                        {
                            this.on_operation(&result, cx);
                        }
                    });
                }
            })
            .detach();
        }
    }

    fn can_mutate(&self, side: DiffSide) -> bool {
        let Some(status) = &self.status else {
            return false;
        };
        self.client.is_some()
            && !self.context_loading
            && self.selected_root.as_deref() == Some(status.root.as_path())
            && status.freshness == Freshness::Fresh
            && status.in_progress.is_none()
            && !self
                .operations
                .get(status.root.as_path())
                .is_some_and(|op| matches!(op.outcome, GitOutcome::Running | GitOutcome::Unknown))
            && !self.selection.is_empty()
            && self.selection.iter().all(|(selected_side, path)| {
                *selected_side == side
                    && status.entries.iter().any(|entry| {
                        entry.path == *path
                            && !entry.conflicted
                            && match side {
                                DiffSide::Staged => entry.is_staged(),
                                DiffSide::Changes => entry.is_changed(),
                            }
                    })
            })
    }

    fn mutate(&mut self, side: DiffSide, cx: &mut Context<Self>) {
        if !self.can_mutate(side) {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let status = self.status.as_ref().unwrap();
        let mut paths = Vec::new();
        for (_, path) in &self.selection {
            if !paths.contains(path) { paths.push(path.clone()); }
            let entry = status.entries.iter().find(|entry| entry.path == *path).unwrap();
            // A rename is an explicit pair; a copy must not unstage its source.
            let change = match side {
                DiffSide::Staged => entry.index,
                DiffSide::Changes => entry.worktree,
            };
            if change == GitChange::Renamed {
                if let Some(old) = &entry.orig_path {
                    if !paths.contains(old) { paths.push(old.clone()); }
                }
            }
        }
        let operation_id = uuid::Uuid::new_v4().to_string();
        let root = status.root.clone();
        let identity = status.identity.clone();
        let expected = GitStageExpectation::Status {
            revision: status.revision,
        };
        let kind = match side {
            DiffSide::Staged => GitOperationKind::Unstage,
            DiffSide::Changes => GitOperationKind::Stage,
        };
        let call = match side {
            DiffSide::Staged => Call::GitUnstage {
                operation_id: operation_id.clone(),
                root: root.clone(),
                identity,
                paths,
                expected,
            },
            DiffSide::Changes => Call::GitStage {
                operation_id: operation_id.clone(),
                root: root.clone(),
                identity,
                paths,
                expected,
            },
        };
        self.operations.insert(
            root.0.clone(),
            GitOperation {
                operation_id: operation_id.clone(),
                root: root.clone(),
                kind,
                outcome: GitOutcome::Running,
            },
        );
        self.send_mutation(client, call, root, operation_id, cx);
    }

    fn can_commit(&self, cx: &App) -> bool {
        self.client.is_some()
            && !self.context_loading
            && !self.message.read(cx).value().trim().is_empty()
            && self.status.as_ref().is_some_and(|status| {
                status.freshness == Freshness::Fresh
                    && self.selected_root.as_deref() == Some(status.root.as_path())
                    && status.in_progress.is_none()
                    && status.entries.iter().any(|entry| entry.is_staged())
                    && !status.entries.iter().any(|entry| entry.conflicted)
                    && !self
                        .operations
                        .get(status.root.as_path())
                        .is_some_and(|op| {
                            matches!(op.outcome, GitOutcome::Running | GitOutcome::Unknown)
                        })
            })
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let client = self.client.clone().unwrap();
        let status = self.status.as_ref().unwrap();
        let root = status.root.clone();
        let operation_id = uuid::Uuid::new_v4().to_string();
        let message = self.message.read(cx).value().to_string();
        let call = Call::GitCommit {
            operation_id: operation_id.clone(),
            root: root.clone(),
            identity: status.identity.clone(),
            message: message.clone(),
            expected_head: status.head.clone(),
            expected_index: status.index_version.clone(),
        };
        self.commit_messages.insert(operation_id.clone(), message);
        self.operations.insert(
            root.0.clone(),
            GitOperation {
                operation_id: operation_id.clone(),
                root: root.clone(),
                kind: GitOperationKind::Commit,
                outcome: GitOutcome::Running,
            },
        );
        self.send_mutation(client, call, root, operation_id, cx);
    }

    fn send_mutation(
        &mut self,
        client: Arc<Client>,
        call: Call,
        root: WirePath,
        operation_id: String,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let reply = client.request(call);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                if !this
                    .client
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                {
                    return;
                }
                let Some(operation) = this.operations.get_mut(root.as_path()) else {
                    return;
                };
                if operation.operation_id != operation_id
                    || operation.outcome != GitOutcome::Running
                {
                    return;
                }
                operation.outcome = match result {
                    Ok(CallResult::Accepted {
                        operation_id: accepted,
                    }) if accepted == operation_id => return,
                    Ok(CallResult::Error(error)) => GitOutcome::Failed { error },
                    _ => GitOutcome::Unknown,
                };
                if matches!(operation.outcome, GitOutcome::Failed { .. }) {
                    this.commit_messages.remove(&operation_id);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.check_operations(cx);
        let root = self.selected_root.clone();
        let id = self.context_id;
        self.workspace.update(cx, |ws, cx| {
            ws.git_control(Call::GitContextRefresh { id }, cx);
            if let Some(root) = root {
                ws.git_control(
                    Call::GitStatus {
                        root: WirePath::new(root),
                    },
                    cx,
                );
            }
        });
    }

    fn select_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.selected_root = Some(root);
        self.watch_selected(cx);
        self.persist(cx);
        cx.notify();
    }

    fn pin(&mut self, _: &PinRepository, _: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.selected_root.clone() else { return };
        if self.pins.contains(&root) {
            self.unpin(cx);
            return;
        }
        self.pins.push(root);
        self.source = None;
        self.persist(cx);
        self.sync(cx);
    }

    fn unpin(&mut self, cx: &mut Context<Self>) {
        if let Some(selected) = &self.selected_root {
            self.pins.retain(|root| root != selected);
        }
        self.source = None;
        self.persist(cx);
        self.sync(cx);
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = vec![];
        for side in [DiffSide::Staged, DiffSide::Changes] {
            rows.push(Row::Heading(side));
            if self.collapsed[if side == DiffSide::Staged { 0 } else { 1 }] {
                continue;
            }
            if let Some(status) = &self.status {
                rows.extend(
                    status
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, entry)| match side {
                            DiffSide::Staged => entry.is_staged(),
                            DiffSide::Changes => entry.is_changed(),
                        })
                        .map(|(ix, _)| Row::Entry(side, ix)),
                );
            }
        }
        rows
    }

    fn select_item(&mut self, item: (DiffSide, WirePath), toggle: bool, extend: bool) {
        let entries: Vec<_> = self.rows().into_iter().filter_map(|row| match row {
            Row::Entry(side, ix) => self.status.as_ref().map(|status| (side, status.entries[ix].path.clone())),
            _ => None,
        }).collect();
        update_selection(&mut self.selection, &mut self.anchor, &entries, item.clone(), toggle, extend);
        self.selected = Some(item);
    }

    fn select_by(&mut self, delta: isize, extend: bool, focus_only: bool, cx: &mut Context<Self>) {
        let rows = self.rows();
        let Some(status) = &self.status else { return };
        let entries: Vec<_> = rows
            .iter()
            .enumerate()
            .filter_map(|(row, entry)| match entry {
                Row::Entry(side, ix) => Some((row, *side, &status.entries[*ix])),
                _ => None,
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        let at = self.selected.as_ref().and_then(|(side, path)| {
            entries
                .iter()
                .position(|(_, s, e)| side == s && &e.path == path)
        });
        let next = at
            .map(|at| (at as isize + delta).clamp(0, entries.len() as isize - 1) as usize)
            .unwrap_or(0);
        let (row, side, entry) = entries[next];
        if focus_only {
            self.selected = Some((side, entry.path.clone()));
        } else {
            self.select_item((side, entry.path.clone()), false, extend);
        }
        self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        cx.notify();
    }

    fn open(&mut self, file: bool, cx: &mut Context<Self>) {
        let (Some(root), Some((side, path)), Some(status)) =
            (&self.selected_root, &self.selected, &self.status)
        else {
            return;
        };
        let Some(entry) = status.entries.iter().find(|entry| &entry.path == path) else {
            return;
        };
        let address = if file {
            TabAddress::File {
                root: root.clone(),
                path: path.0.clone(),
                mode: ViewMode::Source,
                language: None,
            }
        } else {
            TabAddress::Diff {
                root: root.clone(),
                path: path.0.clone(),
                orig_path: entry.orig_path.as_ref().map(|p| p.0.clone()),
                side: *side,
            }
        };
        let window = self.window;
        self.workspace
            .update(cx, |ws, cx| ws.open_document(window, address, false, cx));
    }

    fn row(&self, row: Row, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        match row {
            Row::Heading(side) => {
                let group = if side == DiffSide::Staged { 0 } else { 1 };
                let count = self.status.as_ref().map_or(0, |s| {
                    s.entries
                        .iter()
                        .filter(|e| {
                            if side == DiffSide::Staged {
                                e.is_staged()
                            } else {
                                e.is_changed()
                            }
                        })
                        .count()
                });
                h_flex()
                    .id(ix)
                    .w_full()
                    .h(px(32.))
                    .px_2()
                    .gap_2()
                    .cursor_pointer()
                    .child(
                        Icon::new(if self.collapsed[group] {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size_4(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if side == DiffSide::Staged {
                                t!("git-staged")
                            } else {
                                t!("git-changes")
                            }),
                    )
                    .child(
                        div()
                            .rounded_full()
                            .px_2()
                            .text_xs()
                            .bg(cx.theme().secondary)
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.collapsed[group] = !this.collapsed[group];
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Row::Entry(side, entry) => {
                let Some(entry) = self
                    .status
                    .as_ref()
                    .and_then(|status| status.entries.get(entry))
                else {
                    return div().into_any_element();
                };
                let path = entry.path.clone();
                let action_path = path.clone();
                let open_path = path.clone();
                let filename = path
                    .as_path()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let folder = path
                    .as_path()
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new(""))
                    .display()
                    .to_string();
                let selected = self.selection.contains(&(side, path.clone()));
                let change = if entry.conflicted {
                    GitChange::Unmerged
                } else {
                    match side {
                        DiffSide::Staged => entry.index,
                        DiffSide::Changes => entry.worktree,
                    }
                };
                control(gpui::Role::ListItem, path.display())
                    .id(ix)
                    .w_full()
                    .group("git-row")
                    .h(px(32.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if self.selected.as_ref() == Some(&(side, path.clone())) {
                        cx.theme().ring
                    } else { gpui::transparent_black() })
                    .when(selected, |row| row.bg(cx.theme().list_active))
                    .when(!selected, |row| {
                        row.hover(|row| row.bg(cx.theme().list_hover))
                    })
                    .child(
                        Icon::new(IconName::File)
                            .size_4()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_sm()
                            .child(filename),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(folder),
                    )
                    .child(
                        Button::new(("open-change", ix))
                            .xsmall()
                            .ghost()
                            .icon(IconName::File)
                            .tooltip(t!("cmd-git-open-file"))
                            .when(!selected, |button| {
                                button
                                    .invisible()
                                    .group_hover("git-row", |style| style.visible())
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.selected = Some((side, open_path.clone()));
                                this.open(true, cx);
                            })),
                    )
                    .child(
                        Button::new(("stage-change", ix))
                            .xsmall()
                            .ghost()
                            .icon(if side == DiffSide::Staged {
                                IconName::Minus
                            } else {
                                IconName::Plus
                            })
                            .tooltip(if side == DiffSide::Staged {
                                t!("cmd-git-unstage")
                            } else {
                                t!("cmd-git-stage")
                            })
                            .when(!selected, |button| {
                                button
                                    .invisible()
                                    .group_hover("git-row", |style| style.visible())
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let item = (side, action_path.clone());
                                if !this.selection.contains(&item) {
                                    this.select_item(item, false, false);
                                }
                                this.mutate(side, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .w(px(14.))
                            .text_color(match change {
                                GitChange::Added | GitChange::Untracked => cx.theme().success,
                                GitChange::Deleted | GitChange::Unmerged => cx.theme().danger,
                                _ => cx.theme().warning,
                            })
                            .child(change_code(change)),
                    )
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        let modifiers = event.modifiers();
                        let toggle = modifiers.control || modifiers.platform;
                        this.select_item((side, path.clone()), toggle, modifiers.shift);
                        if !toggle && !modifiers.shift { this.open(false, cx); }
                        cx.notify();
                    }))
                    .into_any_element()
            }
        }
    }
}

// The positional reply belongs to the exact context revision checked by the
// caller. An older daemon omits it; a repeated reply after deduplication no
// longer matches its length and must not remap an already canonical selection.
fn update_selection(
    selection: &mut Vec<(DiffSide, WirePath)>,
    anchor: &mut Option<(DiffSide, WirePath)>,
    entries: &[(DiffSide, WirePath)],
    item: (DiffSide, WirePath),
    toggle: bool,
    extend: bool,
) {
    if extend {
        if let Some(start) = anchor.as_ref().filter(|a| a.0 == item.0)
            .and_then(|a| entries.iter().position(|entry| entry == a))
            && let Some(end) = entries.iter().position(|entry| entry == &item)
        {
            *selection = entries[start.min(end)..=start.max(end)].iter()
                .filter(|entry| entry.0 == item.0).cloned().collect();
            return;
        }
    }
    if toggle {
        selection.retain(|entry| entry.0 == item.0);
        if let Some(at) = selection.iter().position(|entry| entry == &item) {
            selection.remove(at);
        } else {
            selection.push(item.clone());
        }
    } else {
        *selection = vec![item.clone()];
    }
    *anchor = Some(item);
}

fn normalize_pins(pins: &mut Vec<PathBuf>, selected: &mut Option<PathBuf>, resolved: &[WirePath]) {
    if pins.len() != resolved.len() { return; }
    if let Some(position) = selected.as_ref().and_then(|selected| pins.iter().position(|pin| pin == selected)) {
        *selected = Some(resolved[position].0.clone());
    }
    let mut canonical = Vec::new();
    for path in resolved {
        if !canonical.contains(&path.0) { canonical.push(path.0.clone()); }
    }
    *pins = canonical;
}

fn choose_root(selected: Option<&PathBuf>, roots: &[GitRootInfo]) -> Option<PathBuf> {
    selected
        .filter(|selected| {
            roots
                .iter()
                .any(|root| root.root.as_path() == selected.as_path())
        })
        .cloned()
        .or_else(|| {
            roots
                .iter()
                .find(|root| root.automatic)
                .or(roots.first())
                .map(|root| root.root.0.clone())
        })
}
fn change_code(change: GitChange) -> String {
    match change {
        GitChange::Modified => t!("git-code-modified"),
        GitChange::Added => t!("git-code-added"),
        GitChange::Deleted => t!("git-code-deleted"),
        GitChange::Renamed => t!("git-code-renamed"),
        GitChange::Copied => t!("git-code-copied"),
        GitChange::TypeChanged => t!("git-code-type-changed"),
        GitChange::Untracked => t!("git-code-untracked"),
        GitChange::Unmerged => t!("git-code-conflict"),
        GitChange::Ignored => t!("git-code-ignored"),
        GitChange::Unmodified => t!("git-code-unmodified"),
        GitChange::Unknown => t!("git-code-unknown"),
    }
}
impl EventEmitter<PanelEvent> for GitPanel {}
impl Focusable for GitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for GitPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn zoomable(&self, _: &App) -> bool {
        false
    }
    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| this.set_visible(active, cx));
        });
    }
}
impl Panel for GitPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(t!("panel-git"))
    }
}
impl Render for GitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self
            .selected_root
            .as_ref()
            .and_then(|root| self.workspace.read(cx).commit_drafts.get(root))
            .cloned()
            .unwrap_or_default();
        if self.message_root != self.selected_root || self.message_snapshot != draft {
            self.message_root = self.selected_root.clone();
            self.message_snapshot = draft.clone();
            self.message
                .update(cx, |input, cx| input.set_value(draft, window, cx));
        }
        let root = self
            .roots
            .iter()
            .find(|root| Some(root.root.as_path()) == self.selected_root.as_deref());
        let label = self
            .selected_root
            .as_ref()
            .map(|root| {
                root.file_name()
                    .unwrap_or(root.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_else(|| t!("git-no-repository"));
        let owner = cx.weak_entity();
        let roots = self.roots.clone();
        let selected_root = self.selected_root.clone();
        let repository_path = self
            .selected_root
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        let status = self.status.as_ref();
        let state = if self.client.is_none() {
            t!("git-disconnected")
        } else if self.context_loading {
            t!("git-loading")
        } else if let Some(root) = root.filter(|root| root.state != GitRootState::Ready) {
            match root.state {
                GitRootState::Missing => t!("git-missing"),
                GitRootState::Inaccessible => t!("git-inaccessible"),
                GitRootState::NotRepository => t!("git-not-repository"),
                _ => t!("git-unknown"),
            }
        } else if let Some(status) = status {
            match status.freshness {
                Freshness::Loading => t!("git-loading"),
                Freshness::Fresh if status.entries.is_empty() => t!("git-clean"),
                Freshness::Fresh => t!("git-fresh"),
                Freshness::Stale => t!("git-stale"),
                Freshness::Error | Freshness::Unknown => t!("git-error"),
            }
        } else if self.selected_root.is_some() {
            t!("git-loading")
        } else {
            t!("git-no-repository")
        };
        let rows = self.rows();
        let count = rows.len();
        v_flex()
            .id("git")
            .size_full()
            .key_context("GitPanel")
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(Self::pin))
            .on_action(cx.listener(|this, _: &Commit, _, cx| this.commit(cx)))
            .on_action(cx.listener(|this, _: &Stage, _, cx| this.mutate(DiffSide::Changes, cx)))
            .on_action(cx.listener(|this, _: &Unstage, _, cx| this.mutate(DiffSide::Staged, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select_by(1, false, false, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.select_by(-1, false, false, cx)))
            .on_action(cx.listener(|this, _: &FocusNext, _, cx| this.select_by(1, false, true, cx)))
            .on_action(cx.listener(|this, _: &FocusPrevious, _, cx| this.select_by(-1, false, true, cx)))
            .on_action(cx.listener(|this, _: &ToggleSelection, _, cx| {
                if let Some(item) = this.selected.clone() { this.select_item(item, true, false); }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.select_by(1, true, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendPrevious, _, cx| this.select_by(-1, true, false, cx)))
            .on_action(cx.listener(|this, _: &OpenDiff, _, cx| this.open(false, cx)))
            .on_action(cx.listener(|this, _: &OpenFile, _, cx| this.open(true, cx)))
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .child(
                        Button::new("repository")
                            .small()
                            .ghost()
                            .label(label)
                            .icon(IconName::Folder)
                            .tooltip(repository_path)
                            .child(Icon::new(IconName::ChevronDown).size_3())
                            .dropdown_menu(move |mut menu, _, _| {
                                for root in &roots {
                                    let owner = owner.clone();
                                    let path = root.root.0.clone();
                                    let full_path = root.root.display();
                                    let name = path
                                        .file_name()
                                        .unwrap_or(path.as_os_str())
                                        .to_string_lossy()
                                        .into_owned();
                                    menu = menu.item(
                                        PopupMenuItem::element(move |_, cx| {
                                            v_flex()
                                                .w(px(360.))
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .child(name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .whitespace_normal()
                                                        .child(full_path.clone()),
                                                )
                                        })
                                        .checked(
                                            selected_root.as_deref() == Some(root.root.as_path()),
                                        )
                                        .on_click(
                                            move |_, _, cx| {
                                                let _ = owner.update(cx, |this, cx| {
                                                    this.select_root(path.clone(), cx)
                                                });
                                            },
                                        ),
                                    );
                                }
                                menu
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("refresh")
                            .small()
                            .ghost()
                            .icon(IconName::Redo)
                            .tooltip(t!("cmd-git-refresh"))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .child(
                        Button::new("pin-repository")
                            .small()
                            .ghost()
                            .icon(Icon::default().path("molf-icons/pin.svg"))
                            .disabled(self.selected_root.is_none())
                            .when(root.is_some_and(|r| r.pinned), |button| {
                                button.text_color(cx.theme().primary)
                            })
                            .tooltip(if root.is_some_and(|r| r.pinned) {
                                t!("git-unpin")
                            } else {
                                t!("cmd-git-pin-repository")
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pin(&PinRepository, window, cx)
                            })),
                    ),
            )
            .when_some(status.and_then(|s| s.branch.clone()), |panel, branch| {
                panel.child(
                    div()
                        .px_3()
                        .pb_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(branch),
                )
            })
            .child(
                v_flex()
                    .px_3()
                    .pb_3()
                    .gap_2()
                    .child(Textarea::new(&self.message))
                    .child(
                        Button::new("commit")
                            .primary()
                            .w_full()
                            .icon(IconName::Check)
                            .label(t!("cmd-git-commit"))
                            .disabled(!self.can_commit(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
                    ),
            )
            .when_some(
                self.selected_root
                    .as_ref()
                    .and_then(|root| self.operations.get(root))
                    .map(|op| match &op.outcome {
                        GitOutcome::Running => t!("git-operation-running"),
                        GitOutcome::Succeeded { .. } => t!("git-operation-succeeded"),
                        GitOutcome::Failed { error } => crate::errors::describe(error),
                        GitOutcome::Cancelled => t!("git-operation-cancelled"),
                        GitOutcome::Unknown => t!("git-operation-unknown"),
                    }),
                |panel, message| {
                    panel.child(
                        div()
                            .id("operation-status")
                            .px_3()
                            .pb_2()
                            .text_xs()
                            .whitespace_normal()
                            .max_h(px(100.))
                            .overflow_y_scroll()
                            .child(message),
                    )
                },
            )
            .when(
                self.status
                    .as_ref()
                    .is_none_or(|s| s.freshness != Freshness::Fresh || s.entries.is_empty()),
                |panel| panel.child(div().px_3().text_sm().child(state)),
            )
            .when(
                status.is_some_and(|s| matches!(s.observation, Observation::Polling { .. })),
                |panel| panel.child(div().px_2().text_xs().child(t!("git-polling"))),
            )
            .when_some(
                status
                    .and_then(|s| s.error.as_ref())
                    .map(crate::errors::describe),
                |panel, error| {
                    panel.child(
                        div()
                            .px_2()
                            .text_sm()
                            .text_color(cx.theme().warning)
                            .child(error),
                    )
                },
            )
            .child(
                div().id("git-changes-list").key_context("GitChanges")
                    .track_focus(&self.focus)
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus, cx);
                    }))
                    .flex_1().min_h_0().child(uniform_list(
                    "git-files",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| rows.get(ix).map(|row| this.row(*row, ix, cx)))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_ranges_shrink_toggle_and_stay_in_one_section() {
        let a = (DiffSide::Changes, WirePath::new("a"));
        let b = (DiffSide::Changes, WirePath::new("b"));
        let c = (DiffSide::Changes, WirePath::new("c"));
        let staged = (DiffSide::Staged, WirePath::new("a"));
        let entries = vec![staged.clone(), a.clone(), b.clone(), c.clone()];
        let mut selection = Vec::new();
        let mut anchor = None;
        update_selection(&mut selection, &mut anchor, &entries, a.clone(), false, false);
        update_selection(&mut selection, &mut anchor, &entries, c.clone(), false, true);
        assert_eq!(selection, vec![a.clone(), b.clone(), c.clone()]);
        update_selection(&mut selection, &mut anchor, &entries, b.clone(), false, true);
        assert_eq!(selection, vec![a.clone(), b.clone()]);
        update_selection(&mut selection, &mut anchor, &entries, a.clone(), true, false);
        assert_eq!(selection, vec![b.clone()]);
        update_selection(&mut selection, &mut anchor, &entries, c.clone(), true, false);
        assert_eq!(selection, vec![b, c]);
        update_selection(&mut selection, &mut anchor, &entries, staged.clone(), false, true);
        assert_eq!(selection, vec![staged]);
    }

    fn root(path: &str, state: GitRootState, automatic: bool) -> GitRootInfo {
        GitRootInfo {
            root: WirePath::new(path),
            identity: String::new(),
            branch: None,
            state,
            automatic,
            pinned: !automatic,
        }
    }
    #[test]
    fn aliases_preserve_selection_and_deduplicate_pins() {
        let mut pins = vec![PathBuf::from("/alias"), PathBuf::from("/real"), PathBuf::from("/other")];
        let mut selected = Some(PathBuf::from("/alias"));
        let resolved = vec![WirePath::new("/real"), WirePath::new("/real"), WirePath::new("/other")];
        normalize_pins(&mut pins, &mut selected, &resolved);
        assert_eq!(selected, Some(PathBuf::from("/real")));
        assert_eq!(pins, vec![PathBuf::from("/real"), PathBuf::from("/other")]);
        normalize_pins(&mut pins, &mut selected, &resolved);
        assert_eq!(pins.len(), 2);
        normalize_pins(&mut pins, &mut selected, &[]);
        assert_eq!(selected, Some(PathBuf::from("/real")));
    }

    #[test]
    fn unavailable_selected_pin_is_never_replaced_by_a_ready_repository() {
        let roots = [
            root("/auto", GitRootState::Ready, true),
            root("/missing", GitRootState::Missing, false),
        ];
        assert_eq!(
            choose_root(Some(&PathBuf::from("/missing")), &roots),
            Some("/missing".into())
        );
    }
    #[test]
    fn context_removed_uses_automatic_then_first_pin() {
        let roots = [
            root("/first", GitRootState::Ready, false),
            root("/auto", GitRootState::Ready, true),
        ];
        assert_eq!(
            choose_root(Some(&PathBuf::from("/gone")), &roots),
            Some("/auto".into())
        );
        assert_eq!(choose_root(None, &roots[..1]), Some("/first".into()));
        assert_eq!(choose_root(None, &[]), None);
    }
}
