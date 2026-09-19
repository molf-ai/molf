//! The read-only viewer: a file, a diff, Markdown (V1–V10). One tab kind for
//! all three, fed by the daemon's document service.

use gpui::{App, Context, Entity, FocusHandle, Focusable, Render, SharedString, Window, div, prelude::*};
use molf_proto::{Call, DocumentState};

use super::{
    dock_skin::TabInfo,
    state::{TabAddress, TabId, WindowId},
    workspace::Workspace,
};

pub struct DocumentView {
    workspace: Entity<Workspace>,
    #[allow(dead_code)]
    window: WindowId,
    #[allow(dead_code)]
    tab: TabId,
    /// The id the daemon knows this document under, on this connection.
    document: u64,
    address: TabAddress,
    focus: FocusHandle,
    state: Option<DocumentState>,
}

impl DocumentView {
    pub fn new(workspace: Entity<Workspace>, window: WindowId, tab: TabId, document: u64, address: TabAddress, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { workspace, window, tab, document, address, focus: cx.focus_handle(), state: None }
    }

    pub fn address(&self) -> &TabAddress {
        &self.address
    }

    pub fn describe(&self, _: &App) -> TabInfo {
        let label = match &self.address {
            TabAddress::File { path, .. } | TabAddress::Diff { path, .. } => {
                path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }
            _ => String::new(),
        };
        TabInfo { label: SharedString::from(label), tooltip: None, color: None, agent: None, bell: false, dimmed: false }
    }

    /// An update of this document from the daemon (V3).
    pub fn apply(&mut self, state: DocumentState, cx: &mut Context<Self>) {
        self.state = Some(state);
        cx.notify();
    }

    pub fn connection_changed(&mut self, _connected: bool, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Tells the daemon nobody is looking any more; returns the document id.
    pub fn close(&mut self, cx: &mut Context<Self>) -> u64 {
        if let Some(client) = self.workspace.read(cx).client(cx) {
            let _ = client.request(Call::DocumentClose { document: self.document });
        }
        self.document
    }
}

impl Focusable for DocumentView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DocumentView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().id("viewer").size_full().key_context("Viewer").track_focus(&self.focus)
    }
}
