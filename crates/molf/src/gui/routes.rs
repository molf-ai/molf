//! Updates that belong to a panel or a viewer rather than to the map: git,
//! documents, directories, the daemon's settings. Each goes to whoever asked
//! for it, by the id it carries — a late answer about one thing is never
//! painted into another (G8, V3).

use gpui::Context;
use molf_proto::Update;

use super::workspace::Workspace;

pub fn deliver(workspace: &mut Workspace, update: Update, cx: &mut Context<Workspace>) {
    match update {
        Update::DirectoryChanged { root, path } => {
            let panels: Vec<_> = workspace.windows.values().filter_map(|r| r.files_panel.clone()).filter_map(|p| p.upgrade()).collect();
            for panel in panels {
                panel.update(cx, |panel, cx| panel.directory_changed(root.as_path(), path.as_path(), cx));
            }
        }
        _ => {}
    }
}
