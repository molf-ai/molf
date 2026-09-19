use crate::t;
use futures::{StreamExt, channel::mpsc as async_channel};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, IconName, Root, Sizable, TitleBar,
    button::{Button, ButtonVariants},
    dock::{
        BasePanel, DockArea, DockAreaState, DockEvent, DockLayout, DockPlacement, DockSkin,
        InsertTarget, Panel, PanelEvent, PanelId, PanelInfo, PanelState, TabGroup, panel_handle,
        register_panel,
    },
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use molf_files_spike::{
    model::{Listing, Requests},
    state::{SavedDocument, SavedWorkspace, Writer},
    wire::*,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::mpsc,
};

mod file_actions {
    gpui::actions!(files, [Next, Previous, Open, Expand, Collapse, Refresh]);
}
#[derive(Clone, Copy)]
enum Navigation {
    Next,
    Previous,
    Open,
    Expand,
    Collapse,
}
const PAGE_SIZE: usize = 256;
struct Connection {
    send: mpsc::Sender<Request>,
    child: Child,
}
impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn connect() -> (Connection, async_channel::UnboundedReceiver<Response>) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--daemon")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("file daemon");
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (send, receive) = mpsc::channel::<Request>();
    let (events, output) = async_channel::unbounded();
    std::thread::spawn(move || {
        for request in receive {
            if serde_json::to_writer(&mut stdin, &request).is_err()
                || stdin.write_all(b"\n").is_err()
                || stdin.flush().is_err()
            {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Ok(response) = serde_json::from_str(&line)
                && events.unbounded_send(response).is_err()
            {
                break;
            }
        }
    });
    (Connection { send, child }, output)
}
fn fault(f: &Fault) -> String {
    match f {
        Fault::Missing => t!("missing"),
        Fault::Denied => t!("permission-denied"),
        Fault::OutsideRoot => t!("outside-root"),
        Fault::Unsupported => t!("unsupported"),
        Fault::InvalidEncoding => t!("invalid-encoding"),
        Fault::Binary => t!("binary"),
        Fault::Changed => t!("changed"),
        Fault::Io => t!("io-error"),
    }
}
struct Branch {
    owner: u64,
    listing: Listing,
    loading: bool,
    dirty: bool,
    offset: usize,
    error: Option<Fault>,
}
#[derive(Clone)]
struct Row {
    path: PathBytes,
    label: String,
    depth: usize,
    directory: bool,
    symlink: bool,
    accessible: bool,
    more: bool,
}
struct Workbench {
    connection: Connection,
    requests: Requests,
    root: PathBytes,
    root_input: Entity<InputState>,
    next_owner: u64,
    branches: BTreeMap<PathBytes, Branch>,
    expanded: BTreeSet<PathBytes>,
    rows: Vec<Row>,
    selected: usize,
    files_visible: bool,
    docs: BTreeMap<u64, Entity<DocumentPanel>>,
    dock: Entity<DockArea>,
    terminal: Entity<TerminalPanel>,
    _skin: Rc<DockSkin>,
    writer: Option<Writer>,
    last_saved: Vec<u8>,
    restore_failed: bool,
}
impl Workbench {
    fn new(requested_root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state_path = std::env::var_os("MOLF_STATE_FILE").map(PathBuf::from);
        let loaded = state_path
            .as_ref()
            .map(|p| molf_files_spike::state::load(p))
            .unwrap_or(Ok(None));
        let restore_failed = loaded.is_err();
        if let Err(e) = &loaded {
            eprintln!("state restore failed; original file retained: {e}");
        }
        let saved = loaded.ok().flatten();
        let root = requested_root
            .or_else(|| saved.as_ref().map(|s| s.root.path()))
            .unwrap_or_else(|| std::env::current_dir().unwrap());
        let writer = if restore_failed {
            None
        } else {
            state_path.map(Writer::new)
        };
        let (connection, mut events) = connect();
        let (dock, skin) = DockSkin::dock_area("files-lab", Some(1), window, cx);
        let terminal =
            cx.new(|cx| TerminalPanel::new(connection.send.clone(), PathBytes::new(&root), cx));
        let root_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(root.to_string_lossy().into_owned(), window, cx);
            state
        });
        let mut this = Self {
            connection,
            requests: Requests::default(),
            root: PathBytes::new(root),
            root_input,
            next_owner: 0,
            branches: BTreeMap::new(),
            expanded: BTreeSet::new(),
            rows: Vec::new(),
            selected: 0,
            files_visible: true,
            docs: BTreeMap::new(),
            dock,
            terminal: terminal.clone(),
            _skin: skin,
            writer,
            last_saved: Vec::new(),
            restore_failed,
        };
        let workspace = cx.entity();
        let files = cx.new(|cx| FilesPanel::new(workspace.downgrade(), cx));
        this.dock.update(cx, |dock, cx| {
            dock.set_center(DockLayout::tabs(), window, cx);
            dock.set_dock(
                DockPlacement::Left,
                DockLayout::tabs().panel_view(panel_handle(files), cx),
                window,
                cx,
            );
            dock.set_dock_size(DockPlacement::Left, px(300.), window, cx);
            dock.set_dock(
                DockPlacement::Bottom,
                DockLayout::tabs().panel_view(panel_handle(terminal.clone()), cx),
                window,
                cx,
            );
            dock.set_dock_size(DockPlacement::Bottom, px(220.), window, cx);
        });
        if let Some(saved) = saved {
            this.files_visible = saved.files_visible;
            this.next_owner = saved.documents.iter().map(|d| d.id).max().unwrap_or(0);
            for document in saved.documents {
                let id = document.id;
                let panel = cx.new(|cx| {
                    DocumentPanel::new(
                        id,
                        document.root,
                        document.path,
                        workspace.downgrade(),
                        window,
                        cx,
                    )
                });
                panel.update(cx, |panel, _| panel.restore_scroll = Some(document.scroll));
                cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                this.docs.insert(id, panel);
            }
            let terminal_restore = terminal.clone();
            register_panel(cx, "Terminal", move |_, _, _| {
                panel_handle(terminal_restore.clone())
            });
            let restored: BTreeMap<_, _> = this
                .docs
                .iter()
                .map(|(id, p)| (*id, p.downgrade()))
                .collect();
            let fallback_ws = workspace.downgrade();
            register_panel(cx, "Document", move |context, window, cx| {
                let id = match context.info() {
                    PanelInfo::Panel(value) => value.get("id").and_then(|v| v.as_u64()),
                    _ => None,
                };
                if let Some(panel) = id
                    .and_then(|id| restored.get(&id))
                    .and_then(|p| p.upgrade())
                {
                    panel_handle(panel)
                } else {
                    panel_handle(cx.new(|cx| {
                        DocumentPanel::new(
                            0,
                            PathBytes::default(),
                            PathBytes::default(),
                            fallback_ws.clone(),
                            window,
                            cx,
                        )
                    }))
                }
            });
            let ws = workspace.downgrade();
            register_panel(cx, "Files", move |_, _, cx| {
                panel_handle(cx.new(|cx| FilesPanel::new(ws.clone(), cx)))
            });
            let layout = serde_json::from_value::<DockAreaState>(saved.dock);
            let restored = layout.ok().is_some_and(|layout| {
                this.dock
                    .update(cx, |dock, cx| dock.load(layout, window, cx).is_ok())
            });
            if !restored {
                for panel in this.docs.values() {
                    this.dock.update(cx, |dock, cx| {
                        dock.add_panel_view(
                            panel_handle(panel.clone()),
                            DockPlacement::Center,
                            None,
                            window,
                            cx,
                        )
                    });
                }
            }
            for path in saved.expanded {
                if !path.0.is_empty() {
                    this.expand(path);
                }
            }
            for owner in this.docs.keys().copied().collect::<Vec<_>>() {
                this.read(owner, cx);
            }
        }
        let _ = this.connection.send.send(Request {
            id: 0,
            generation: 0,
            root: this.root.clone(),
            operation: Operation::TerminalStart,
        });
        this.expand(PathBytes::default());
        cx.subscribe_in(&this.dock, window, |_, _, event: &DockEvent, _, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                cx.notify();
            }
        })
        .detach();
        cx.spawn_in(window, async move |weak, cx| {
            while let Some(response) = events.next().await {
                if weak
                    .update_in(cx, |this, window, cx| this.receive(response, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        this
    }
    fn owner(&mut self) -> u64 {
        self.next_owner += 1;
        self.next_owner
    }
    fn send(&mut self, owner: u64, root: PathBytes, operation: Operation) {
        let id = self.requests.issue(owner);
        let _ = self.connection.send.send(Request {
            id,
            generation: self.requests.generation,
            root,
            operation,
        });
    }
    fn watch(&self, owner: u64, root: PathBytes, path: PathBytes) {
        let _ = self.connection.send.send(Request {
            id: 0,
            generation: 0,
            root,
            operation: Operation::Watch { path, owner },
        });
    }
    fn unwatch(&self, owner: u64) {
        let _ = self.connection.send.send(Request {
            id: 0,
            generation: 0,
            root: self.root.clone(),
            operation: Operation::Unwatch { owner },
        });
    }
    fn expand(&mut self, path: PathBytes) {
        self.expanded.insert(path.clone());
        if !self.branches.contains_key(&path) {
            let owner = self.owner();
            self.branches.insert(
                path.clone(),
                Branch {
                    owner,
                    listing: Listing::default(),
                    loading: false,
                    dirty: false,
                    offset: 0,
                    error: None,
                },
            );
        }
        if self.files_visible {
            self.list(path, 0);
        }
    }
    fn list(&mut self, path: PathBytes, offset: usize) {
        let Some(branch) = self.branches.get_mut(&path) else {
            return;
        };
        if branch.loading {
            branch.dirty = true;
            return;
        }
        branch.loading = true;
        branch.offset = offset;
        let owner = branch.owner;
        let revision = if offset == 0 {
            None
        } else {
            branch.listing.revision
        };
        self.send(
            owner,
            self.root.clone(),
            Operation::List {
                path,
                offset,
                revision,
                page_size: PAGE_SIZE,
            },
        );
    }
    fn rebuild(&mut self) {
        fn walk(
            path: &PathBytes,
            depth: usize,
            branches: &BTreeMap<PathBytes, Branch>,
            expanded: &BTreeSet<PathBytes>,
            rows: &mut Vec<Row>,
        ) {
            let Some(branch) = branches.get(path) else {
                return;
            };
            for entry in &branch.listing.entries {
                rows.push(Row {
                    path: entry.path.clone(),
                    label: entry.name.clone(),
                    depth,
                    directory: entry.directory,
                    symlink: entry.symlink,
                    accessible: entry.accessible,
                    more: false,
                });
                if entry.directory && expanded.contains(&entry.path) {
                    walk(&entry.path, depth + 1, branches, expanded, rows);
                }
            }
            if branch.listing.next.is_some() {
                rows.push(Row {
                    path: path.clone(),
                    label: t!("load-more"),
                    depth,
                    directory: false,
                    symlink: false,
                    accessible: true,
                    more: true,
                });
            }
        }
        let selected = self.rows.get(self.selected).map(|r| r.path.clone());
        self.rows.clear();
        walk(
            &PathBytes::default(),
            0,
            &self.branches,
            &self.expanded,
            &mut self.rows,
        );
        if let Some(path) = selected
            && let Some(i) = self.rows.iter().position(|r| r.path == path)
        {
            self.selected = i;
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }
    fn activate(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        if !row.accessible {
            if let Some(branch) = self.branches.get_mut(&PathBytes::default()) {
                branch.error = Some(Fault::OutsideRoot);
            }
            cx.notify();
            return;
        }
        if row.more {
            if let Some(offset) = self.branches.get(&row.path).and_then(|b| b.listing.next) {
                self.list(row.path, offset);
            }
        } else if row.directory {
            if self.expanded.remove(&row.path) {
                let descendants: Vec<_> = self
                    .branches
                    .keys()
                    .filter(|p| p.path().starts_with(row.path.path()))
                    .cloned()
                    .collect();
                for path in descendants {
                    if let Some(branch) = self.branches.remove(&path) {
                        self.unwatch(branch.owner);
                        self.requests.close(branch.owner);
                    }
                    self.expanded.remove(&path);
                }
            } else {
                self.expand(row.path);
            }
        } else {
            self.open(row.path, false, window, cx);
        }
        self.rebuild();
        cx.notify();
    }
    fn open(
        &mut self,
        path: PathBytes,
        duplicate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !duplicate {
            for panel in self.docs.values() {
                let doc = panel.read(cx);
                if doc.root == self.root && doc.path == path {
                    let group = doc.group.clone();
                    let id = PanelId::from(panel.entity_id());
                    let focus = doc.text.focus_handle(cx);
                    if let Some(group) = group {
                        let _ = group.update(cx, |group, cx| {
                            if let Some(ix) =
                                group.panels().iter().position(|p| p.panel_id(cx) == id)
                            {
                                group.select_tab(ix, window, cx);
                            }
                        });
                    }
                    window.focus(&focus, cx);
                    return;
                }
            }
        }
        let anchor = if duplicate {
            self.docs
                .values()
                .find(|p| p.read(cx).root == self.root && p.read(cx).path == path)
                .map(|p| PanelId::from(p.entity_id()))
        } else {
            None
        };
        let owner = self.owner();
        let workspace = cx.weak_entity();
        let root = self.root.clone();
        let panel = cx.new(|cx| DocumentPanel::new(owner, root, path, workspace, window, cx));
        cx.observe(&panel, |_, _, cx| cx.notify()).detach();
        self.docs.insert(owner, panel.clone());
        self.dock.update(cx, |dock, cx| {
            let id = PanelId::from(panel.entity_id());
            dock.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
            if let Some(node) = anchor.and_then(|a| {
                dock.layout(DockPlacement::Center)
                    .and_then(|tree| tree.find_panel_node(a))
            }) {
                dock.move_panel(
                    id,
                    InsertTarget::Split {
                        node,
                        placement: gpui_component::Placement::Right,
                        size: None,
                    },
                    window,
                    cx,
                );
            }
        });
        self.read(owner, cx);
    }
    fn read(&mut self, owner: u64, cx: &mut Context<Self>) {
        let Some(panel) = self.docs.get(&owner).cloned() else {
            return;
        };
        let request = panel.update(cx, |doc, cx| {
            if doc.loading {
                doc.dirty = true;
                return None;
            }
            doc.loading = true;
            cx.notify();
            Some((doc.root.clone(), doc.path.clone()))
        });
        if let Some((root, path)) = request {
            self.send(owner, root, Operation::Read { path });
        }
    }
    fn receive(&mut self, response: Response, window: &mut Window, cx: &mut Context<Self>) {
        match response {
            Response::TerminalFrame {
                rows,
                fg,
                bg,
                cursor,
            } => self.terminal.update(cx, |term, cx| {
                term.rows = rows;
                term.fg = fg;
                term.bg = bg;
                term.cursor = cursor;
                cx.notify();
            }),
            Response::Invalidated { owners, .. } => {
                for owner in owners {
                    let branch = self
                        .branches
                        .iter()
                        .find(|(_, b)| b.owner == owner)
                        .map(|(p, _)| p.clone());
                    if let Some(path) = branch {
                        if self.files_visible {
                            self.list(path, 0);
                        }
                    } else {
                        self.read(owner, cx);
                    }
                }
            }
            Response::Reply {
                id,
                generation,
                payload,
            } => {
                let Some(owner) = self.requests.accept(id, generation) else {
                    return;
                };
                let path = self
                    .branches
                    .iter()
                    .find(|(_, b)| b.owner == owner)
                    .map(|(p, _)| p.clone());
                if let Some(path) = path {
                    let branch = self.branches.get_mut(&path).unwrap();
                    branch.loading = false;
                    match payload {
                        Payload::Page(page) => {
                            branch.error = branch.listing.apply(branch.offset, page).err();
                        }
                        Payload::Error(error) => branch.error = Some(error),
                        _ => {}
                    }
                    let dirty = std::mem::take(&mut branch.dirty);
                    if self.files_visible {
                        self.watch(owner, self.root.clone(), path.clone());
                    }
                    if dirty {
                        self.list(path, 0);
                    }
                    self.rebuild();
                } else if let Some(panel) = self.docs.get(&owner).cloned() {
                    let (root, parent, dirty) = panel.update(cx, |doc, cx| {
                        doc.loading = false;
                        match payload {
                            Payload::Document(data) => {
                                if doc.revision != Some(data.revision) {
                                    doc.text.update(cx, |text, cx| {
                                        let offset = doc
                                            .restore_scroll
                                            .take()
                                            .map(|p| point(px(p[0]), px(p[1])))
                                            .unwrap_or_else(|| text.scroll_offset());
                                        text.set_value(data.text, window, cx);
                                        text.set_scroll_offset(offset, cx);
                                    });
                                    doc.revision = Some(data.revision);
                                }
                                doc.error = None;
                            }
                            Payload::Error(error) => doc.error = Some(error),
                            _ => {}
                        }
                        cx.notify();
                        (
                            doc.root.clone(),
                            PathBytes::new(doc.path.path().parent().unwrap_or(Path::new(""))),
                            std::mem::take(&mut doc.dirty),
                        )
                    });
                    self.watch(owner, root, parent);
                    if dirty {
                        self.read(owner, cx);
                    }
                }
            }
        }
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        for path in self.expanded.clone() {
            if self.files_visible {
                self.list(path, 0);
            }
        }
        for owner in self.docs.keys().copied().collect::<Vec<_>>() {
            self.read(owner, cx);
        }
    }
    fn change_root(&mut self, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.root_input.read(cx).value().as_str());
        // Root resolution is performed by the daemon; typing a path does not read it in the GUI.
        for branch in self.branches.values() {
            self.unwatch(branch.owner);
            self.requests.close(branch.owner);
        }
        self.root = PathBytes::new(path);
        self.branches.clear();
        self.expanded.clear();
        self.rows.clear();
        self.selected = 0;
        self.expand(PathBytes::default());
        cx.notify();
    }
}
impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(writer) = &self.writer {
            let documents = self
                .docs
                .iter()
                .map(|(id, panel)| {
                    let doc = panel.read(cx);
                    let offset = doc.text.read(cx).scroll_offset();
                    SavedDocument {
                        id: *id,
                        root: doc.root.clone(),
                        path: doc.path.clone(),
                        scroll: [offset.x.into(), offset.y.into()],
                    }
                })
                .collect();
            let saved = SavedWorkspace {
                version: 1,
                root: self.root.clone(),
                expanded: self.expanded.iter().cloned().collect(),
                documents,
                dock: serde_json::to_value(self.dock.read(cx).dump(cx)).unwrap(),
                files_visible: self.files_visible,
            };
            let bytes = serde_json::to_vec(&saved).unwrap();
            if bytes != self.last_saved {
                self.last_saved = bytes.clone();
                writer.submit(bytes);
            }
        }
        if let Some(path) = std::env::var_os("MOLF_PROBE_STATE") {
            let docs:Vec<_>=self.docs.iter().map(|(id,panel)|{let doc=panel.read(cx);serde_json::json!({"id":id,"path":doc.path.label(),"text":doc.text.read(cx).value().chars().take(256).collect::<String>(),"loading":doc.loading,"error":doc.error,"revision":doc.revision})}).collect();
            let state = serde_json::json!({"root":self.root.label(),"rows":self.rows.iter().map(|r|&r.label).collect::<Vec<_>>(),"documents":docs,"terminal":self.terminal.read(cx).rows.iter().map(|row|row.iter().map(|s|s.0.as_str()).collect::<String>()).collect::<Vec<_>>(),"files_visible":self.files_visible,"loading":self.branches.values().any(|b|b.loading)});
            let path = PathBuf::from(path);
            let tmp = path.with_extension("tmp");
            if let Ok(bytes) = serde_json::to_vec(&state)
                && std::fs::write(&tmp, bytes).is_ok()
            {
                let _ = std::fs::rename(tmp, path);
            }
        }
        v_flex()
            .size_full()
            .font_family(crate::fonts::UI_FAMILY)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().child(t!("app-title")))
            .when(self.restore_failed, |el| el.child(t!("state-unavailable")))
            .child(
                h_flex()
                    .p_2()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.root_input).aria_label(t!("folder-path"))),
                    )
                    .child(
                        Button::new("open-folder")
                            .label(t!("open-folder"))
                            .on_click(cx.listener(|this, _, _, cx| this.change_root(cx))),
                    )
                    .child(
                        Button::new("refresh")
                            .label(t!("refresh"))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .child(
                        Button::new("toggle-files")
                            .label(t!("hide-files"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.files_visible = !this.files_visible;
                                this.dock.update(cx, |dock, cx| {
                                    dock.toggle_dock(DockPlacement::Left, window, cx)
                                });
                                if this.files_visible {
                                    this.refresh(cx);
                                } else {
                                    for branch in this.branches.values() {
                                        this.unwatch(branch.owner);
                                        this.requests.close(branch.owner);
                                    }
                                    for branch in this.branches.values_mut() {
                                        branch.loading = false;
                                        branch.dirty = false;
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.dock.clone()))
            .when(self.docs.is_empty(), |el| {
                el.child(div().p_2().child(t!("no-document")))
            })
    }
}
struct FilesPanel {
    workspace: WeakEntity<Workbench>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}
impl FilesPanel {
    fn new(workspace: WeakEntity<Workbench>, cx: &mut Context<Self>) -> Self {
        if let Some(ws) = workspace.upgrade() {
            cx.observe(&ws, |_, _, cx| cx.notify()).detach();
        }
        Self {
            workspace,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        }
    }
    fn navigate(&mut self, direction: Navigation, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        ws.update(cx, |ws, cx| {
            let selected = ws.rows.get(ws.selected).cloned();
            match direction {
                Navigation::Next => {
                    ws.selected = (ws.selected + 1).min(ws.rows.len().saturating_sub(1))
                }
                Navigation::Previous => ws.selected = ws.selected.saturating_sub(1),
                Navigation::Open => {
                    if let Some(row) = selected {
                        ws.activate(row, window, cx);
                    }
                }
                Navigation::Expand => {
                    if let Some(row) = selected {
                        if row.directory && !ws.expanded.contains(&row.path) {
                            ws.activate(row, window, cx);
                        } else if row.directory
                            && ws
                                .rows
                                .get(ws.selected + 1)
                                .is_some_and(|child| child.depth > row.depth)
                        {
                            ws.selected += 1;
                        }
                    }
                }
                Navigation::Collapse => {
                    if let Some(row) = selected {
                        if row.directory && ws.expanded.contains(&row.path) {
                            ws.activate(row, window, cx);
                        } else if let Some(parent) = row.path.path().parent()
                            && let Some(index) = ws
                                .rows
                                .iter()
                                .position(|r| r.path.path() == parent && r.directory)
                        {
                            ws.selected = index;
                        }
                    }
                }
            }
            self.scroll
                .scroll_to_item(ws.selected, ScrollStrategy::Nearest);
            cx.notify();
        });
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
        "Files"
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn dump(&self, _: &App) -> PanelState {
        PanelState::new("Files")
    }
}
impl Panel for FilesPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        t!("files-title")
    }
}
impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ws) = self.workspace.upgrade() else {
            return div().into_any_element();
        };
        let focus = self.focus.clone();
        let state = ws.read(cx);
        let count = state.rows.len();
        let status = state
            .branches
            .get(&PathBytes::default())
            .map(|b| {
                if b.loading {
                    t!("loading")
                } else if let Some(e) = &b.error {
                    fault(e)
                } else if count == 0 {
                    t!("empty")
                } else {
                    t!("ready")
                }
            })
            .unwrap_or_else(|| t!("loading"));
        v_flex()
            .size_full()
            .id("files")
            .track_focus(&self.focus)
            .key_context("Files")
            .on_action(cx.listener(|this, _: &file_actions::Next, window, cx| {
                this.navigate(Navigation::Next, window, cx)
            }))
            .on_action(cx.listener(|this, _: &file_actions::Previous, window, cx| {
                this.navigate(Navigation::Previous, window, cx)
            }))
            .on_action(cx.listener(|this, _: &file_actions::Open, window, cx| {
                this.navigate(Navigation::Open, window, cx)
            }))
            .on_action(cx.listener(|this, _: &file_actions::Expand, window, cx| {
                this.navigate(Navigation::Expand, window, cx)
            }))
            .on_action(cx.listener(|this, _: &file_actions::Collapse, window, cx| {
                this.navigate(Navigation::Collapse, window, cx)
            }))
            .on_action(cx.listener(|this, _: &file_actions::Refresh, _, cx| {
                let _ = this.workspace.update(cx, |ws, cx| ws.refresh(cx));
            }))
            .child(div().p_2().text_sm().child(status))
            .child(
                uniform_list(
                    "files-list",
                    count,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        let state = ws.read(cx);
                        let rows: Vec<_> = range
                            .filter_map(|i| state.rows.get(i).cloned().map(|r| (i, r)))
                            .collect();
                        let selected = state.selected;
                        let expanded = state.expanded.clone();
                        rows.into_iter()
                            .map(|(i, row)| {
                                let ws = ws.clone();
                                let action = row.clone();
                                let focus = focus.clone();
                                let icon = if row.directory {
                                    if expanded.contains(&row.path) {
                                        IconName::FolderOpen
                                    } else {
                                        IconName::Folder
                                    }
                                } else if row.symlink {
                                    IconName::ExternalLink
                                } else {
                                    IconName::File
                                };
                                h_flex()
                                    .id(i)
                                    .w_full()
                                    .h(px(26.))
                                    .pl(px(12. + row.depth as f32 * 16.))
                                    .gap_2()
                                    .cursor_pointer()
                                    .when(i == selected, |el| el.bg(cx.theme().accent))
                                    .child(Icon::new(icon).small())
                                    .child(row.label.clone())
                                    .role(Role::TreeItem)
                                    .aria_label(row.label.clone())
                                    .on_click(move |_, window, cx| {
                                        window.focus(&focus, cx);
                                        ws.update(cx, |ws, cx| {
                                            ws.selected = i;
                                            ws.activate(action.clone(), window, cx);
                                        });
                                    })
                                    .into_any_element()
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }
}
struct DocumentPanel {
    owner: u64,
    root: PathBytes,
    path: PathBytes,
    group: Option<WeakEntity<TabGroup>>,
    workspace: WeakEntity<Workbench>,
    text: Entity<TextareaState>,
    revision: Option<u64>,
    error: Option<Fault>,
    loading: bool,
    dirty: bool,
    restore_scroll: Option<[f32; 2]>,
}
impl DocumentPanel {
    fn new(
        owner: u64,
        root: PathBytes,
        path: PathBytes,
        workspace: WeakEntity<Workbench>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .searchable(true)
                .soft_wrap(false)
        });
        // Scroll changes must reach the metadata writer even while the PTY is idle.
        cx.observe(&text, |_, _, cx| cx.notify()).detach();
        Self {
            owner,
            root,
            path,
            group: None,
            workspace,
            text,
            revision: None,
            error: None,
            loading: false,
            dirty: false,
            restore_scroll: None,
        }
    }
}
impl EventEmitter<PanelEvent> for DocumentPanel {}
impl Focusable for DocumentPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.focus_handle(cx)
    }
}
impl BasePanel for DocumentPanel {
    fn panel_name(&self) -> &'static str {
        "Document"
    }
    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, _: &mut Context<Self>) {
        self.group = Some(group);
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new("Document");
        state.info = PanelInfo::panel(serde_json::json!({"id":self.owner}));
        state
    }
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let owner = self.owner;
        let ws = self.workspace.clone();
        cx.defer(move |cx| {
            let _ = ws.update(cx, |ws, _| {
                ws.docs.remove(&owner);
                ws.requests.close(owner);
                ws.unwatch(owner);
            });
        });
    }
}
impl Panel for DocumentPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.path
            .path()
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.label())
    }
    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        let ws = self.workspace.clone();
        let owner = self.owner;
        Some(vec![
            Button::new("another-view")
                .label(t!("open-split"))
                .small()
                .ghost()
                .on_click(move |_, window, cx| {
                    let _ = ws.update(cx, |ws, cx| {
                        if let Some(panel) = ws.docs.get(&owner) {
                            let doc = panel.read(cx);
                            let root = doc.root.clone();
                            let path = doc.path.clone();
                            let previous = std::mem::replace(&mut ws.root, root);
                            ws.open(path, true, window, cx);
                            ws.root = previous;
                        }
                    });
                }),
        ])
    }
}
impl Render for DocumentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = if self.loading {
            t!("loading")
        } else if let Some(error) = &self.error {
            fault(error)
        } else {
            t!("ready")
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .p_2()
                    .gap_2()
                    .child(status)
                    .when(self.error.is_some() && self.revision.is_some(), |el| {
                        el.child(t!("stale"))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .font_family(crate::fonts::MONO_FAMILY)
                    .child(
                        Textarea::new(&self.text)
                            .readonly(true)
                            .aria_label(t!("file-content"))
                            .h_full(),
                    ),
            )
            .text_color(cx.theme().foreground)
    }
}
pub fn run() {
    let root = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_platform::application()
        .with_assets(gpui_component_assets::Assets)
        .run(move |cx: &mut App| {
            crate::fonts::register(cx);
            gpui_component::init(cx);
            cx.bind_keys([
                KeyBinding::new("down", file_actions::Next, Some("Files")),
                KeyBinding::new("up", file_actions::Previous, Some("Files")),
                KeyBinding::new("enter", file_actions::Open, Some("Files")),
                KeyBinding::new("right", file_actions::Expand, Some("Files")),
                KeyBinding::new("left", file_actions::Collapse, Some("Files")),
                KeyBinding::new("f5", file_actions::Refresh, Some("Files")),
            ]);
            crate::i18n::follow_system_language();
            let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(|cx| Workbench::new(root, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("window");
            cx.activate(true);
            if let Ok(ms) = std::env::var("MOLF_QUIT_MS")
                && let Ok(ms) = ms.parse::<u64>()
            {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(ms))
                        .await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
}

struct TerminalPanel {
    send: mpsc::Sender<Request>,
    root: PathBytes,
    focus: FocusHandle,
    rows: TerminalRows,
    fg: u32,
    bg: u32,
    cursor: Option<(u16, u16)>,
    grid: Rc<std::cell::Cell<(u16, u16)>>,
}
impl TerminalPanel {
    fn new(send: mpsc::Sender<Request>, root: PathBytes, cx: &mut Context<Self>) -> Self {
        Self {
            send,
            root,
            focus: cx.focus_handle(),
            rows: vec![],
            fg: 0xeeeeee,
            bg: 0x202026,
            cursor: None,
            grid: Rc::new(std::cell::Cell::new((0, 0))),
        }
    }
    fn dispatch(&self, operation: Operation) {
        let _ = self.send.send(Request {
            id: 0,
            generation: 0,
            root: self.root.clone(),
            operation,
        });
    }
    fn key(&self, key: &Keystroke, action: u32) {
        let modifiers = u16::from(key.modifiers.shift)
            | u16::from(key.modifiers.control) << 1
            | u16::from(key.modifiers.alt) << 2
            | u16::from(key.modifiers.platform) << 3;
        let text = key.key_char.clone().unwrap_or_else(|| {
            if key.key.len() == 1 {
                key.key.clone()
            } else {
                String::new()
            }
        });
        self.dispatch(Operation::TerminalKey {
            key: key.key.clone(),
            text,
            modifiers,
            action,
        });
    }
}
impl EventEmitter<PanelEvent> for TerminalPanel {}
impl Focusable for TerminalPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for TerminalPanel {
    fn panel_name(&self) -> &'static str {
        "Terminal"
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
}
impl Panel for TerminalPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        t!("terminal-title")
    }
}
impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = font(crate::fonts::MONO_FAMILY);
        let font_size = px(13.);
        let line_height = px(17.);
        let font_id = window.text_system().resolve_font(&font);
        let cell_width = window
            .text_system()
            .ch_width(font_id, font_size)
            .unwrap_or(px(8.));
        let rows = self.rows.clone();
        let fg = self.fg;
        let bg = self.bg;
        let cursor = self.cursor;
        let grid = self.grid.clone();
        let send = self.send.clone();
        let root = self.root.clone();
        div()
            .id("terminal")
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context("Terminal")
            .bg(rgb(bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.key(&event.keystroke, if event.is_held { 2 } else { 1 });
                cx.stop_propagation();
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                this.key(&event.keystroke, 0);
                cx.stop_propagation();
            }))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, _| {
                let delta = event.delta.pixel_delta(px(17.));
                this.dispatch(Operation::TerminalScroll {
                    rows: -(f32::from(delta.y) / 17.) as i32,
                });
            }))
            .child(
                canvas(
                    move |bounds, window, _| {
                        let cols = (f32::from(bounds.size.width) / f32::from(cell_width))
                            .floor()
                            .max(2.) as u16;
                        let height = (f32::from(bounds.size.height) / 17.).floor().max(1.) as u16;
                        if grid.replace((cols, height)) != (cols, height) {
                            let _ = send.send(Request {
                                id: 0,
                                generation: 0,
                                root: root.clone(),
                                operation: Operation::TerminalResize { cols, rows: height },
                            });
                        }
                        rows.iter()
                            .take(height as usize)
                            .map(|row| {
                                let text: String = row.iter().map(|span| span.0.as_str()).collect();
                                let runs: Vec<_> = row
                                    .iter()
                                    .map(|span| TextRun {
                                        len: span.0.len(),
                                        font: font.clone(),
                                        color: rgb(span.1.unwrap_or(fg)).into(),
                                        background_color: span.2.map(|c| rgb(c).into()),
                                        underline: None,
                                        strikethrough: None,
                                    })
                                    .collect();
                                window.text_system().shape_line(
                                    text.into(),
                                    font_size,
                                    &runs,
                                    Some(cell_width),
                                )
                            })
                            .collect::<Vec<_>>()
                    },
                    move |bounds, lines, window, cx| {
                        for (i, line) in lines.into_iter().enumerate() {
                            let origin = bounds.origin + point(px(0.), line_height * i as f32);
                            let _ =
                                line.paint(origin, line_height, TextAlign::Left, None, window, cx);
                        }
                        if let Some((x, y)) = cursor {
                            window.paint_quad(fill(
                                Bounds::new(
                                    bounds.origin
                                        + point(
                                            cell_width * x as f32,
                                            line_height * y as f32 + px(15.),
                                        ),
                                    size(cell_width, px(2.)),
                                ),
                                rgb(fg),
                            ));
                        }
                    },
                )
                .size_full(),
            )
    }
}
