//! Updates that belong to a panel or a viewer rather than to the map: git,
//! documents, directories, the daemon's settings. Each goes to whoever asked
//! for it, by the id it carries — a late answer about one thing is never
//! painted into another (G8, V3).

use gpui::Context;
use molf_proto::Update;

use super::workspace::Workspace;

pub fn deliver(workspace: &mut Workspace, update: Update, cx: &mut Context<Workspace>) {
    let git_panels = |workspace: &Workspace| -> Vec<_> {
        workspace.windows.values().filter_map(|r| r.git_panel.clone()).filter_map(|p| p.upgrade()).collect()
    };
    match update {
        Update::DirectoryChanged { root, path } => {
            let panels: Vec<_> = workspace.windows.values().filter_map(|r| r.files_panel.clone()).filter_map(|p| p.upgrade()).collect();
            // Reloading requests the client from Workspace after this delivery releases it.
            cx.defer(move |cx| {
                for panel in panels {
                    panel.update(cx, |panel, cx| panel.directory_changed(root.as_path(), path.as_path(), cx));
                }
            });
        }
        Update::Document(state) => {
            // A document that was closed in the meantime has nobody here.
            if let Some(view) = workspace.documents.get(&state.document).and_then(|v| v.upgrade()) {
                view.update(cx, |view, cx| view.apply(state, cx));
            }
        }
        Update::GitContext { id, revision, roots, resolved_pins } => {
            let panels = git_panels(workspace);
            cx.defer(move |cx| { for panel in panels { panel.update(cx, |panel, cx| panel.on_context(id, revision, &roots, &resolved_pins, cx)); } });
        }
        Update::GitStatus(status) => {
            let panels = git_panels(workspace);
            cx.defer(move |cx| { for panel in panels { panel.update(cx, |panel, cx| panel.on_status(&status, cx)); } });
        }
        Update::GitOperation(operation) => {
            let panels = git_panels(workspace);
            cx.defer(move |cx| { for panel in panels { panel.update(cx, |panel, cx| panel.on_operation(&operation, cx)); } });
        }
        Update::DaemonSettings(snapshot) => workspace.daemon_settings_changed(snapshot, cx),
        _ => {}
    }
}
