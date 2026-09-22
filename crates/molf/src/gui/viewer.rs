//! Read-only documents: the daemon owns bytes, versions and syntax ranges.
mod markdown;
mod links;
mod presentation;
mod anchor;

use super::{
    dock_skin::TabInfo,
    state::{TabAddress, TabId, ViewMode, WindowId},
    workspace::Workspace,
};
use crate::t;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Render, SharedString,
    Subscription, Task, Window, div, point, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Sizable as _,
    button::Button,
    h_flex,
    input::{Editor, EditorState, Position},
    menu::{DropdownMenu as _, PopupMenuItem},
    text::{TextView, TextViewState},
    v_flex,
};
use molf_client::Client;
use molf_keymap::actions::viewer::{
    Find, FindNext, FindPrevious, NextChange, PreviousChange, ShowPreview, ShowSource, OpenLink,
};
use molf_proto::{
    Call, CallResult, DiffSide, DiffSideLabel, GitOperation, GitOutcome, GitStageExpectation, DocumentBody, DocumentSource, DocumentState, DocumentStatus,
    WirePath,
};
use presentation::Presentation;
use std::sync::Arc;

pub struct DocumentView {
    workspace: Entity<Workspace>,
    tab: TabId,
    document: u64,
    address: TabAddress,
    editor: Entity<EditorState>,
    preview: Entity<TextViewState>,
    preview_pending: Option<markdown::Prepared>,
    preview_preparation: Option<Task<()>>,
    preview_requested: Option<u64>,
    preview_generation: u64,
    preview_images: bool,
    preview_resident: bool,
    preview_scroll: gpui::ScrollHandle,
    restored_preview_offset: Option<f32>,
    client: Option<Arc<Client>>,
    state: Option<DocumentState>,
    body: Option<Arc<DocumentBody>>,
    body_language: Option<String>,
    presentation: Arc<Presentation>,
    pending: Option<(Arc<Presentation>, Option<anchor::LineMap>)>,
    preparation: Option<Task<()>>,
    connected: bool,
    restored_line: u32,
    wrap: Option<bool>,
    zoom: f32,
    rendered_revision: u64,
    operation: Option<GitOperation>,
    _workspace_subscription: Subscription,
    _subscription: Subscription,
}

impl DocumentView {
    pub fn new(
        workspace: Entity<Workspace>,
        _: WindowId,
        tab: TabId,
        document: u64,
        address: TabAddress,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .folding(false)
                .soft_wrap(false)
        });
        let preview = cx.new(|cx| TextViewState::markdown("", cx));
        let presentation = Arc::new(Presentation::default());
        editor.update(cx, |editor, cx| {
            editor.set_readonly(true, cx);
            editor.set_highlighter_factory(presentation::factory(presentation.clone()), cx);
        });
        let ws = workspace.downgrade();
        let subscription = cx.observe(&editor, move |_, _, cx| {
            let ws = ws.clone();
            // Saving reads this view. The input callback must have released
            // it before the workspace snapshots the current reading position.
            cx.defer(move |cx| {
                let _ = ws.update(cx, |ws, cx| ws.save(cx));
            });
        });
        {
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| this.open(cx));
            });
        }
        let workspace_subscription = cx.observe(&workspace, |this, workspace, cx| {
            let operation = match &this.address {
                TabAddress::Diff { root, .. } => workspace.read(cx).git_operations.get(root).cloned(),
                _ => None,
            };
            if this.operation != operation { this.operation = operation; cx.notify(); }
        });
        Self {
            workspace,
            tab,
            document,
            address,
            editor,
            preview,
            preview_pending: None,
            preview_preparation: None,
            preview_requested: None,
            preview_generation: 0,
            preview_images: false,
            preview_resident: false,
            preview_scroll: gpui::ScrollHandle::new(),
            restored_preview_offset: None,
            client: None,
            state: None,
            body: None,
            body_language: None,
            presentation,
            pending: None,
            preparation: None,
            connected: false,
            restored_line: 0,
            wrap: None,
            zoom: 1.,
            rendered_revision: 0,
            operation: None,
            _workspace_subscription: workspace_subscription,
            _subscription: subscription,
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.operation = match &self.address {
            TabAddress::Diff { root, .. } => self.workspace.read(cx).git_operations.get(root).cloned(),
            _ => None,
        };
        let Some(client) = self.workspace.read(cx).client(cx) else {
            return;
        };
        if let Some(old) = self.client.take() {
            let _ = old.request(Call::DocumentClose {
                document: self.document,
            });
        }
        let old = self.document;
        let view = cx.weak_entity();
        self.document = self.workspace.update(cx, |ws, _| {
            ws.documents.remove(&old);
            let id = ws.next_document_id();
            ws.documents.insert(id, view);
            id
        });
        self.preparation = None;
        self.pending = None;
        self.state = None;
        self.connected = true;
        let (source, language) = match &self.address {
            TabAddress::File {
                root,
                path,
                language,
                ..
            } => (
                DocumentSource::File {
                    root: WirePath::new(root),
                    path: WirePath::new(path),
                },
                language.clone(),
            ),
            TabAddress::Diff {
                root,
                path,
                orig_path,
                side,
            } => (
                DocumentSource::Diff {
                    root: WirePath::new(root),
                    path: WirePath::new(path),
                    orig_path: orig_path.as_ref().map(WirePath::new),
                    side: *side,
                },
                None,
            ),
            _ => return,
        };
        let id = self.document;
        let reply = client.request(Call::DocumentOpen {
            document: id,
            source,
            language,
        });
        self.client = Some(client);
        cx.spawn(async move |this, cx| {
            if let Ok(CallResult::Error(error)) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    if this.document == id {
                        this.state = Some(DocumentState {
                            document: id,
                            status: DocumentStatus::Error,
                            error: Some(error),
                            ..Default::default()
                        });
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub fn describe(&self, _: &App) -> TabInfo {
        let path = match &self.address {
            TabAddress::File { path, .. } | TabAddress::Diff { path, .. } => Some(path),
            _ => None,
        };
        TabInfo {
            label: SharedString::from(
                path.and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            tooltip: path.map(|p| SharedString::from(p.display().to_string())),
            color: None,
            agent: None,
            bell: false,
            dimmed: false,
        }
    }
    pub fn top_line(&self, cx: &App) -> u32 {
        self.editor
            .read(cx)
            .visible_row_range()
            .map(|r| r.start as u32)
            .unwrap_or(self.restored_line)
    }
    pub fn preview_offset(&self) -> f32 {
        self.restored_preview_offset.unwrap_or_else(|| -f32::from(self.preview_scroll.offset().y))
    }
    pub fn restore_preview_offset(&mut self, offset: Option<f32>) {
        self.restored_preview_offset = offset.filter(|offset| offset.is_finite() && *offset >= 0.);
    }

    pub fn restore_line(&mut self, line: u32) {
        self.restored_line = line;
    }

    pub fn apply(&mut self, mut state: DocumentState, cx: &mut Context<Self>) {
        if state.document != self.document
            || self
                .state
                .as_ref()
                .is_some_and(|current| state.revision < current.revision)
        {
            return;
        }
        if let Some(body) = state.body.take() {
            // Missing/error updates omit language; the retained body still
            // needs its original presentation instead of switching modes.
            self.body_language = state.language.clone();
            self.cancel_preview();
            self.pending = None;
            self.rendered_revision = 0;
            let body = Arc::new(body);
            self.body = Some(body.clone());
            let id = self.document;
            let revision = state.revision;
            let previous = self.presentation.clone();
            self.preparation = Some(cx.spawn(async move |this, cx| {
                let prepared = cx
                    .background_executor()
                    .spawn(async move {
                        let prepared = Arc::new(presentation::prepare(&body));
                        let lines = (!previous.text.is_empty() && previous.text != prepared.text)
                            .then(|| anchor::LineMap::between(&previous.text, &prepared.text));
                        (prepared, lines)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.document == id
                        && this.state.as_ref().is_some_and(|s| s.revision == revision)
                    {
                        this.pending = Some(prepared);
                        cx.notify();
                    }
                });
            }));
        }
        self.state = Some(state);
        cx.notify();
    }

    pub fn connection_changed(&mut self, connected: bool, cx: &mut Context<Self>) {
        self.connected = connected;
        if connected {
            {
                let view = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |this, cx| this.open(cx));
                });
            }
        }
        cx.notify();
    }
    pub fn close(&mut self, _: &mut Context<Self>) -> u64 {
        self.preparation = None;
        self.cancel_preview();
        if let Some(client) = self.client.take() {
            let _ = client.request(Call::DocumentClose {
                document: self.document,
            });
        }
        self.document
    }
    fn can_mutate(&self, side: DiffSide) -> bool {
        self.connected
            && matches!(&self.address, TabAddress::Diff { side: current, .. } if *current == side)
            && self.state.as_ref().is_some_and(|state| state.status == DocumentStatus::Ready
                && state.revision == self.rendered_revision && state.mutation.is_some())
            && !self.operation.as_ref().is_some_and(|op| matches!(op.outcome, GitOutcome::Running | GitOutcome::Unknown))
    }

    fn mutate(&mut self, side: DiffSide, cx: &mut Context<Self>) {
        if !self.can_mutate(side) { return; }
        let TabAddress::Diff { root, .. } = &self.address else { return };
        let state = self.state.as_ref().unwrap();
        let mutation = state.mutation.as_ref().unwrap();
        let operation_id = uuid::Uuid::new_v4().to_string();
        let expected = GitStageExpectation::Document { document: self.document, revision: self.rendered_revision };
        let call = match side {
            DiffSide::Changes => Call::GitStage { operation_id, root: WirePath::new(root),
                identity: mutation.identity.clone(), paths: mutation.paths.clone(), expected },
            DiffSide::Staged => Call::GitUnstage { operation_id, root: WirePath::new(root),
                identity: mutation.identity.clone(), paths: mutation.paths.clone(), expected },
        };
        self.workspace.update(cx, |ws, cx| ws.git_mutate(call, cx));
        self.operation = self.workspace.read(cx).git_operations.get(root).cloned();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.workspace.update(cx, |ws, cx| ws.git_check_operations(cx));
        if let Some(client) = &self.client {
            let _ = client.request(Call::DocumentRefresh {
                document: self.document,
            });
        }
        cx.notify();
    }
    fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.mode(ViewMode::Source, window, cx);
        self.editor
            .update(cx, |editor, cx| editor.open_search(false, cx));
    }
    fn change(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.editor.read(cx).cursor_position().line as usize;
        let lines = &self.presentation.changes;
        let line = if forward {
            lines.iter().find(|line| **line > at).or(lines.first())
        } else {
            lines.iter().rev().find(|line| **line < at).or(lines.last())
        };
        if let Some(line) = line {
            let line = *line as u32;
            self.editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(line, 0), window, cx)
            });
        }
    }
    fn cancel_preview(&mut self) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview_preparation = None;
        self.preview_pending = None;
        self.preview_requested = None;
    }

    fn prepare_preview(&mut self, cx: &mut Context<Self>) {
        let revision = self.rendered_revision;
        if revision == 0 || self.preview_requested == Some(revision) { return; }
        self.preview_requested = Some(revision);
        let generation = self.preview_generation;
        let presentation = self.presentation.clone();
        self.preview_preparation = Some(cx.spawn(async move |this, cx| {
            let prepared = cx.background_executor().spawn(async move {
                markdown::prepare(&presentation.text)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.is_preview() && this.preview_generation == generation
                    && this.preview_requested == Some(revision)
                {
                    this.preview_pending = Some(prepared);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn is_preview(&self) -> bool {
        matches!(
            &self.address,
            TabAddress::File {
                mode: ViewMode::Preview,
                ..
            }
        ) && self.body_language.as_deref() == Some("markdown")
    }

    fn mode(&mut self, mode: ViewMode, window: &mut Window, cx: &mut Context<Self>) {
        if let TabAddress::File { mode: current, .. } = &mut self.address {
            *current = mode;
            let address = self.address.clone();
            let tab = self.tab;
            let workspace = self.workspace.clone();
            cx.defer(move |cx| {
                workspace.update(cx, |ws, cx| {
                    if let Some(tab) = ws.tabs.get_mut(&tab) {
                        tab.address = address;
                    }
                    ws.save(cx);
                })
            });
            window.focus(&self.editor.focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn follow_link(&mut self, url: &str, revision: u64, cx: &mut Context<Self>) {
        if self.rendered_revision != revision
            || !self.state.as_ref().is_some_and(|state| state.revision == revision && state.status == DocumentStatus::Ready)
        {
            self.workspace.update(cx, |_, cx| cx.emit(super::workspace::Notice(t!("viewer-links-changed"))));
            return;
        }
        let TabAddress::File { root, path, .. } = &self.address else {
            return;
        };
        match markdown::link(path, url) {
            markdown::Link::External(url) => cx.open_url(&url),
            markdown::Link::File(path) => {
                let mode = if path
                    .extension()
                    .is_some_and(|ext| ext == "md" || ext == "markdown")
                {
                    ViewMode::Preview
                } else {
                    ViewMode::Source
                };
                let address = TabAddress::File {
                    root: root.clone(),
                    path,
                    mode,
                    language: None,
                };
                let tab = self.tab;
                self.workspace.update(cx, |ws, cx| {
                    if let Some(window) = ws.tabs.get(&tab).and_then(|tab| tab.window) {
                        ws.open_document(window, address, false, cx);
                    }
                });
            }
            markdown::Link::Fragment(_) | markdown::Link::Unsupported => {
                self.workspace.update(cx, |_, cx| {
                    cx.emit(super::workspace::Notice(t!("viewer-link-unsupported")))
                });
            }
        }
    }

    fn language(&mut self, language: Option<String>, cx: &mut Context<Self>) {
        if let TabAddress::File {
            language: current, ..
        } = &mut self.address
        {
            *current = language;
            let address = self.address.clone();
            let tab = self.tab;
            let workspace = self.workspace.clone();
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                workspace.update(cx, |ws, cx| {
                    if let Some(tab) = ws.tabs.get_mut(&tab) {
                        tab.address = address;
                    }
                    ws.save(cx);
                });
                let _ = view.update(cx, |this, cx| this.open(cx));
            });
        }
    }
}

impl Focusable for DocumentView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

fn status(status: DocumentStatus) -> String {
    match status {
        DocumentStatus::Loading => t!("viewer-loading"),
        DocumentStatus::Ready => t!("viewer-ready"),
        DocumentStatus::Stale => t!("viewer-stale"),
        DocumentStatus::Missing => t!("viewer-missing"),
        DocumentStatus::Unsupported => t!("viewer-unsupported"),
        DocumentStatus::TooLarge => t!("viewer-too-large"),
        DocumentStatus::Error | DocumentStatus::Unknown => t!("viewer-error"),
    }
}
fn side(label: DiffSideLabel, version: &str) -> String {
    match label {
        DiffSideLabel::Head => t!("viewer-side-head", version = version),
        DiffSideLabel::Index => t!("viewer-side-index", version = version),
        DiffSideLabel::Worktree => t!("viewer-side-worktree", version = version),
    }
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.workspace.read(cx).settings.settings().viewer.clone();
        if self.wrap != Some(settings.wrap) {
            self.wrap = Some(settings.wrap);
            self.editor.update(cx, |editor, cx| {
                editor.set_soft_wrap(settings.wrap, window, cx)
            });
        }
        if let Some((presentation, lines)) = self.pending.take() {
            self.rendered_revision = self.state.as_ref().map_or(0, |state| state.revision);
            let changed = presentation.text != self.presentation.text;
            let offset = self.editor.read(cx).scroll_offset();
            let line_height = self
                .editor
                .read(cx)
                .line_height()
                .unwrap_or(px(settings.font_size * self.zoom * 1.5));
            let restored = self.restored_line;
            self.restored_line = 0;
            let anchored = if !settings.wrap {
                lines.as_ref().map(|lines| {
                    let row = (-f32::from(offset.y) / f32::from(line_height)).max(0.).floor() as usize;
                    let shift = lines.rebase(row) as f32 - row as f32;
                    point(offset.x, offset.y - line_height * shift)
                })
            } else { None };
            let prepared = presentation.clone();
            self.editor.update(cx, |editor, cx| {
                if changed {
                    editor.set_value(SharedString::from(prepared.text.clone()), window, cx);
                    // Replacing the body clears the old selection; it must
                    // never copy different bytes under the same highlight.
                    editor.set_scroll_offset(
                        if restored > 0 {
                            point(offset.x, -line_height * restored as f32)
                        } else {
                            anchored.unwrap_or(offset)
                        },
                        cx,
                    );
                }
                editor.set_highlighter_factory(presentation::factory(prepared), cx);
            });
            self.presentation = presentation;
        }
        let preview_mode = self.is_preview();
        if preview_mode {
            self.prepare_preview(cx);
            if let Some(prepared) = self.preview_pending.take() {
                self.preview_images = prepared.images;
                self.preview_resident = true;
                self.preview.update(cx, |preview, cx| {
                    preview.clear_selection(cx);
                    preview.set_text(&prepared.text, cx);
                });
            }
        } else if self.preview_requested.is_some() || self.preview_resident {
            self.restored_preview_offset = Some(self.preview_offset());
            self.cancel_preview();
            // Drop the widget's parse task and tree, not just its visible
            // element. Source should not retain a second document model.
            self.preview = cx.new(|cx| TextViewState::markdown("", cx));
            self.preview_images = false;
            self.preview_resident = false;
        }
        let state = self.state.as_ref();
        let current = state.map(|s| s.status).unwrap_or(DocumentStatus::Loading);
        let info = if self.connected {
            status(current)
        } else {
            t!("viewer-disconnected")
        };
        let language = self.body_language.clone()
            .unwrap_or_else(|| t!("viewer-language-plain"));
        let error = state
            .and_then(|s| s.error.as_ref())
            .map(crate::errors::describe);
        let sides = match self.body.as_deref() {
            Some(DocumentBody::Diff { old, new, .. }) => {
                Some((side(old.label, &old.version), side(new.label, &new.version)))
            }
            _ => None,
        };
        let owner = cx.weak_entity();
        let mut languages = vec![(None, t!("viewer-language-auto"))];
        languages.extend(
            [
                ("text", t!("viewer-language-plain")),
                ("rust", t!("viewer-language-rust")),
                ("json", t!("viewer-language-json")),
                ("jsonc", t!("viewer-language-jsonc")),
                ("toml", t!("viewer-language-toml")),
                ("markdown", t!("viewer-language-markdown")),
                ("shell", t!("viewer-language-shell")),
            ]
            .map(|(id, label)| (Some(id.to_string()), label)),
        );
        let markdown = self.body_language.as_deref() == Some("markdown");
        let toolbar = h_flex()
            .gap_2()
            .p_2()
            .flex_wrap()
            .child(div().flex_1().text_sm().child(info))
            .when(markdown, |bar| {
                bar.child(
                    Button::new("source")
                        .small()
                        .label(t!("viewer-source"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.mode(ViewMode::Source, window, cx)
                        })),
                )
                .child(
                    Button::new("preview")
                        .small()
                        .label(t!("viewer-preview"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.mode(ViewMode::Preview, window, cx)
                        })),
                )
            })
            .when_some(match &self.address { TabAddress::Diff { side, .. } => Some(*side), _ => None }, |bar, side| {
                bar.child(Button::new("mutate-diff").small()
                    .label(if side == DiffSide::Changes { t!("cmd-git-stage") } else { t!("cmd-git-unstage") })
                    .disabled(!self.can_mutate(side))
                    .on_click(cx.listener(move |this, _, _, cx| this.mutate(side, cx))))
            })
            .child(
                Button::new("refresh")
                    .small()
                    .label(t!("viewer-refresh"))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(
                Button::new("find")
                    .small()
                    .label(t!("cmd-viewer-find"))
                    .on_click(cx.listener(|this, _, window, cx| this.find(&Find, window, cx))),
            )
            .child(
                Button::new("language")
                    .small()
                    .label(language)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (id, label) in &languages {
                            let owner = owner.clone();
                            let id = id.clone();
                            menu = menu.item(PopupMenuItem::new(label.clone()).on_click(
                                move |_, _, cx| {
                                    let _ =
                                        owner.update(cx, |this, cx| this.language(id.clone(), cx));
                                },
                            ));
                        }
                        menu
                    }),
            )
            .child(
                Button::new("zoom-out")
                    .small()
                    .label(t!("viewer-zoom-out"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = (this.zoom / 1.1).max(0.4);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("zoom-in")
                    .small()
                    .label(t!("viewer-zoom-in"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = (this.zoom * 1.1).min(4.);
                        cx.notify();
                    })),
            );
        v_flex()
            .id("viewer")
            .size_full()
            .key_context(if preview_mode {
                "Viewer TextView"
            } else {
                "Viewer"
            })
            .when(preview_mode, |view| {
                view.track_focus(&self.editor.focus_handle(cx))
            })
            .on_action(cx.listener(|this, _: &OpenLink, window, cx| {
                if this.body_language.as_deref() == Some("markdown") {
                    links::open(cx.weak_entity(), this.presentation.clone(), this.rendered_revision, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowSource, window, cx| {
                this.mode(ViewMode::Source, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowPreview, window, cx| {
                this.mode(ViewMode::Preview, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &gpui_component::input::SelectAll, _, cx| {
                    if this.is_preview() {
                        this.preview
                            .update(cx, |preview, cx| preview.select_all(cx));
                        cx.notify();
                    } else {
                        cx.propagate();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &gpui_component::input::Copy, _, cx| {
                if this.is_preview() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        this.preview.read(cx).selected_text(),
                    ));
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(|this, _: &FindNext, _, cx| {
                this.editor.update(cx, |editor, cx| {
                    editor.next_search_match(cx);
                });
            }))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| {
                this.editor.update(cx, |editor, cx| {
                    editor.previous_search_match(cx);
                });
            }))
            .on_action(
                cx.listener(|this, _: &NextChange, window, cx| this.change(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousChange, window, cx| this.change(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &molf_keymap::actions::git::Stage, _, cx| this.mutate(DiffSide::Changes, cx)))
            .on_action(cx.listener(|this, _: &molf_keymap::actions::git::Unstage, _, cx| this.mutate(DiffSide::Staged, cx)))
            .child(toolbar)
            .when_some(self.operation.as_ref(), |view, operation| {
                let message = match &operation.outcome {
                    GitOutcome::Running => t!("git-operation-running"),
                    GitOutcome::Succeeded { .. } => t!("git-operation-succeeded"),
                    GitOutcome::Failed { error } => crate::errors::describe(error),
                    GitOutcome::Cancelled => t!("git-operation-cancelled"),
                    GitOutcome::Unknown => t!("git-operation-unknown"),
                };
                view.child(div().id("diff-operation").px_2().text_xs().max_h(px(100.)).overflow_y_scroll().child(message))
            })
            .when_some(sides, |view, (old, new)| {
                view.child(h_flex().px_2().gap_4().text_xs().child(old).child(new))
            })
            .when_some(error, |view, error| {
                view.child(
                    div()
                        .px_2()
                        .text_sm()
                        .text_color(cx.theme().warning)
                        .child(error),
                )
            })
            .when(preview_mode && self.preview_images, |view| {
                view.child(
                    div()
                        .px_2()
                        .text_sm()
                        .child(t!("viewer-images-unavailable")),
                )
            })
            .child(div().flex_1().min_h_0().child(if preview_mode {
                let owner = cx.weak_entity();
                let revision = self.rendered_revision;
                let restore = self.restored_preview_offset.is_some();
                let scroll = self.preview_scroll.clone();
                let restore_owner = owner.clone();
                div().id("markdown-scroll").size_full().overflow_y_scroll()
                    .track_scroll(&self.preview_scroll)
                    .on_prepaint(move |_, window, _| {
                        // TextView parses asynchronously. An empty first layout
                        // clamps offsets to zero, so wait for scrollable content.
                        if restore && scroll.max_offset().y > px(0.) {
                            let owner = restore_owner.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    if let Some(offset) = this.restored_preview_offset.take() {
                                        this.preview_scroll.set_offset(point(px(0.), px(-offset)));
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    })
                    .on_scroll_wheel(cx.listener(|this, _, window, _| {
                        this.restored_preview_offset = None;
                        let workspace = this.workspace.downgrade();
                        window.on_next_frame(move |_, cx| {
                            let _ = workspace.update(cx, |ws, cx| ws.save(cx));
                        });
                    }))
                    .child(TextView::new(&self.preview)
                    .selectable(true)
                    .scrollable(false)
                    .text_size(px(settings.font_size * self.zoom))
                    .on_link_click(move |url, _, _, cx| {
                        let _ = owner.update(cx, |this, cx| this.follow_link(url, revision, cx));
                    }))
                    .into_any_element()
            } else {
                Editor::new(&self.editor)
                    .h_full()
                    .readonly(true)
                    .bordered(false)
                    .font_family(settings.font_family)
                    .text_size(px(settings.font_size * self.zoom))
                    .into_any_element()
            }))
            .child(
                div()
                    .p_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!(
                        "viewer-metadata",
                        bytes = state.map(|s| s.size).unwrap_or(0),
                        revision = state.map(|s| s.revision).unwrap_or(0)
                    )),
            )
    }
}
