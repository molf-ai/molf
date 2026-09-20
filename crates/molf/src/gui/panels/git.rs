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
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, PathPromptOptions, Render,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*,
    px, uniform_list,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _, Disableable as _,
    button::Button,
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use molf_client::Client;
use molf_keymap::actions::git::*;
use molf_proto::{
    Call, CallResult, GitOperation, GitOperationKind, GitOutcome, GitStageExpectation, DiffSide, Freshness, GitChange, GitContextSource, GitRootInfo, GitRootState,
    GitStatusInfo, Observation, WirePath,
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
    operations: HashMap<PathBuf, GitOperation>,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl GitPanel {
    pub fn new(
        window: WindowId,
        workspace: Entity<Workspace>,
        _: &mut Window,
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
        if self.visible && self.client.is_some() && self.source.as_ref() != Some(&input.source) {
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
        if changed_client {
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
        cx: &mut Context<Self>,
    ) {
        if !self.visible || id != self.context_id || revision != self.revision {
            return;
        }
        self.context_loading = false;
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
        if let Some(selected) = &self.selected {
            if !status.entries.iter().any(|entry| {
                entry.path == selected.1
                    && match selected.0 {
                        DiffSide::Staged => entry.is_staged(),
                        DiffSide::Changes => entry.is_changed(),
                    }
            }) {
                self.selected = None;
            }
        }
        cx.notify();
    }

    pub fn on_operation(&mut self, operation: &GitOperation, cx: &mut Context<Self>) {
        let root = operation.root.0.clone();
        let accept = match self.operations.get(&root) {
            Some(previous) if previous.operation_id == operation.operation_id => true,
            _ => operation.outcome == GitOutcome::Running,
        };
        if accept {
            self.operations.insert(root, operation.clone());
            cx.notify();
        }
    }

    fn check_operations(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else { return };
        let pending: Vec<_> = self.operations.values()
            .filter(|op| op.outcome == GitOutcome::Unknown).cloned().collect();
        for operation in pending {
            let reply = client.request(Call::GitOperationOutcome { operation_id: operation.operation_id.clone() });
            cx.spawn(async move |this, cx| {
                if let Ok(CallResult::GitOperation(result)) = reply.await {
                    let _ = this.update(cx, |this, cx| this.on_operation(&result, cx));
                }
            }).detach();
        }
    }

    fn can_mutate(&self, side: DiffSide) -> bool {
        let Some(status) = &self.status else { return false };
        self.client.is_some() && !self.context_loading
            && self.selected_root.as_deref() == Some(status.root.as_path())
            && status.freshness == Freshness::Fresh && status.in_progress.is_none()
            && !self.operations.get(status.root.as_path()).is_some_and(|op|
                matches!(op.outcome, GitOutcome::Running | GitOutcome::Unknown))
            && self.selected.as_ref().is_some_and(|(selected_side, path)| *selected_side == side
                && status.entries.iter().any(|entry| entry.path == *path && !entry.conflicted
                    && match side { DiffSide::Staged => entry.is_staged(), DiffSide::Changes => entry.is_changed() }))
    }

    fn mutate(&mut self, side: DiffSide, cx: &mut Context<Self>) {
        if !self.can_mutate(side) { return }
        let Some(client) = self.client.clone() else { return };
        let status = self.status.as_ref().unwrap();
        let path = &self.selected.as_ref().unwrap().1;
        let entry = status.entries.iter().find(|entry| entry.path == *path).unwrap();
        let mut paths = vec![path.clone()];
        // A rename is an explicit pair; a copy must not unstage its source.
        let change = match side { DiffSide::Staged => entry.index, DiffSide::Changes => entry.worktree };
        if change == GitChange::Renamed {
            if let Some(old) = &entry.orig_path { paths.push(old.clone()); }
        }
        let operation_id = uuid::Uuid::new_v4().to_string();
        let root = status.root.clone();
        let identity = status.identity.clone();
        let expected = GitStageExpectation::Status { revision: status.revision };
        let kind = match side { DiffSide::Staged => GitOperationKind::Unstage, DiffSide::Changes => GitOperationKind::Stage };
        let call = match side {
            DiffSide::Staged => Call::GitUnstage { operation_id: operation_id.clone(), root: root.clone(), identity, paths, expected },
            DiffSide::Changes => Call::GitStage { operation_id: operation_id.clone(), root: root.clone(), identity, paths, expected },
        };
        self.operations.insert(root.0.clone(), GitOperation {
            operation_id: operation_id.clone(), root: root.clone(), kind, outcome: GitOutcome::Running,
        });
        cx.notify();
        let reply = client.request(call);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                let Some(operation) = this.operations.get_mut(root.as_path()) else { return };
                if operation.operation_id != operation_id || operation.outcome != GitOutcome::Running { return }
                operation.outcome = match result {
                    Ok(CallResult::Accepted { operation_id: accepted }) if accepted == operation_id => return,
                    Ok(CallResult::Error(error)) => GitOutcome::Failed { error },
                    _ => GitOutcome::Unknown,
                };
                cx.notify();
            });
        }).detach();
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
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    if !this.pins.contains(&path) {
                        this.pins.push(path.clone());
                    }
                    this.selected_root = Some(path);
                    this.source = None;
                    this.persist(cx);
                    this.sync(cx);
                });
            }
        })
        .detach();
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

    fn select_by(&mut self, delta: isize, cx: &mut Context<Self>) {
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
        self.selected = Some((side, entry.path.clone()));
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
            Row::Heading(side) => div()
                .px_2()
                .h(px(32.))
                .flex()
                .items_center()
                .text_sm()
                .child(match side {
                    DiffSide::Staged => t!("git-staged"),
                    DiffSide::Changes => t!("git-changes"),
                })
                .into_any_element(),
            Row::Entry(side, entry) => {
                let Some(entry) = self
                    .status
                    .as_ref()
                    .and_then(|status| status.entries.get(entry))
                else {
                    return div().into_any_element();
                };
                let path = entry.path.clone();
                let selected = self.selected.as_ref() == Some(&(side, path.clone()));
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
                    .h(px(32.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .when(selected, |row| row.bg(cx.theme().list_active))
                    .when(!selected, |row| {
                        row.hover(|row| row.bg(cx.theme().list_hover))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_sm()
                            .child(path.display()),
                    )
                    .when_some(entry.orig_path.as_ref(), |row, old| {
                        row.child(div().text_xs().child(old.display()))
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(change_label(change)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.selected = Some((side, path.clone()));
                        this.open(false, cx);
                    }))
                    .into_any_element()
            }
        }
    }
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
fn change_label(change: GitChange) -> String {
    match change {
        GitChange::Modified => t!("git-modified"),
        GitChange::Added => t!("git-added"),
        GitChange::Deleted => t!("git-deleted"),
        GitChange::Renamed => t!("git-renamed"),
        GitChange::Copied => t!("git-copied"),
        GitChange::TypeChanged => t!("git-type-changed"),
        GitChange::Untracked => t!("git-untracked"),
        GitChange::Unmerged => t!("git-conflict"),
        GitChange::Ignored => t!("git-ignored"),
        GitChange::Unmodified => t!("git-unmodified"),
        GitChange::Unknown => t!("git-unknown"),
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self
            .roots
            .iter()
            .find(|root| Some(root.root.as_path()) == self.selected_root.as_deref());
        let label = self
            .selected_root
            .as_ref()
            .map(|root| root.display().to_string())
            .unwrap_or_else(|| t!("git-no-repository"));
        let owner = cx.weak_entity();
        let roots = self.roots.clone();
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
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(Self::pin))
            .on_action(cx.listener(|this, _: &Stage, _, cx| this.mutate(DiffSide::Changes, cx)))
            .on_action(cx.listener(|this, _: &Unstage, _, cx| this.mutate(DiffSide::Staged, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select_by(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.select_by(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenDiff, _, cx| this.open(false, cx)))
            .on_action(cx.listener(|this, _: &OpenFile, _, cx| this.open(true, cx)))
            .child(
                Button::new("repository")
                    .small()
                    .label(label)
                    .dropdown_menu(move |mut menu, _, _| {
                        for root in &roots {
                            let owner = owner.clone();
                            let path = root.root.0.clone();
                            menu = menu.item(PopupMenuItem::new(root.root.display()).on_click(
                                move |_, _, cx| {
                                    let _ = owner
                                        .update(cx, |this, cx| this.select_root(path.clone(), cx));
                                },
                            ));
                        }
                        menu
                    }),
            )
            .child(
                h_flex()
                    .p_2()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("refresh")
                            .small()
                            .label(t!("cmd-git-refresh"))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .child(
                        Button::new("pin")
                            .small()
                            .label(t!("cmd-git-pin-repository"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pin(&PinRepository, window, cx)
                            })),
                    )
                    .when(root.is_some_and(|root| root.pinned), |bar| {
                        bar.child(
                            Button::new("unpin")
                                .small()
                                .label(t!("git-unpin"))
                                .on_click(cx.listener(|this, _, _, cx| this.unpin(cx))),
                        )
                    }),
            )
            .child(h_flex().p_2().gap_2()
                .child(Button::new("stage").small().label(t!("cmd-git-stage"))
                    .disabled(!self.can_mutate(DiffSide::Changes))
                    .on_click(cx.listener(|this, _, _, cx| this.mutate(DiffSide::Changes, cx))))
                .child(Button::new("unstage").small().label(t!("cmd-git-unstage"))
                    .disabled(!self.can_mutate(DiffSide::Staged))
                    .on_click(cx.listener(|this, _, _, cx| this.mutate(DiffSide::Staged, cx)))))
            .when_some(self.selected_root.as_ref().and_then(|root| self.operations.get(root)).map(|op| match &op.outcome {
                GitOutcome::Running => t!("git-operation-running"),
                GitOutcome::Succeeded { .. } => t!("git-operation-succeeded"),
                GitOutcome::Failed { error } => crate::errors::describe(error),
                GitOutcome::Cancelled => t!("git-operation-cancelled"),
                GitOutcome::Unknown => t!("git-operation-unknown"),
            }), |panel, message| panel.child(div().px_2().text_sm().child(message)))
            .child(div().px_2().text_sm().child(state))
            .when_some(status.and_then(|s| s.branch.clone()), |panel, branch| {
                panel.child(div().px_2().text_sm().child(branch))
            })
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
                uniform_list(
                    "git-files",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| rows.get(ix).map(|row| this.row(*row, ix, cx)))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1(),
            )
            .child(
                Button::new("open-file")
                    .small()
                    .label(t!("cmd-git-open-file"))
                    .on_click(cx.listener(|this, _, _, cx| this.open(true, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
