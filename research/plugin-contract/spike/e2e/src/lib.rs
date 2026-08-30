//! Shared pieces for the end-to-end tests: where the plugin lives and how to
//! bring it up.
//!
//! The tests run against a **real** plugin, a real runtime and real git —
//! otherwise they would be checking our own assumptions rather than the
//! system.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use std::sync::Arc;

use molf_contract::{Event, Node};
use molf_runtime::{PluginHandle, Update, make_runner};

pub fn spike_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

pub fn git_plugin_wasm() -> PathBuf {
    spike_dir().join("plugins/git/plugin.wasm")
}

pub fn hang_wasm() -> PathBuf {
    spike_dir().join("fixtures/hang/hang.wasm")
}

/// The repository the tests run against — this very one.
pub fn repo() -> PathBuf {
    spike_dir()
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .unwrap()
        .to_path_buf()
}

pub fn runner() -> impl FnMut(&str, &[String]) -> (i32, String, String) + Send + 'static {
    make_runner(vec!["git".to_string()], repo())
}

/// Wait until the plugin sends a panel snapshot.
pub fn wait_for_panel(plugin: &mut PluginHandle, timeout: Duration) -> Option<Arc<Node>> {
    let started = Instant::now();
    let mut last: Option<Arc<Node>> = None;
    while started.elapsed() < timeout {
        for envelope in plugin.drain() {
            if let Update::Panel(node) = envelope.update {
                last = Some(node);
            }
        }
        // The panel arrives several times: empty at first, then with the data
        // from each of the three commands. We wait for the one that already
        // has the history in it.
        if last.as_deref().map(has_commits).unwrap_or(false) {
            return last;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    last
}

pub fn has_commits(node: &Node) -> bool {
    find_list(node, "commits")
        .map(|rows| !rows.is_empty())
        .unwrap_or(false)
}

/// Find a list by its id and return its rows.
pub fn find_list<'a>(node: &'a Node, id: &str) -> Option<&'a Vec<molf_contract::Row>> {
    match node {
        Node::List { id: list_id, rows, .. } if list_id == id => Some(rows),
        Node::Stack { children, .. } | Node::Group { children, .. } => {
            children.iter().find_map(|c| find_list(c, id))
        }
        _ => None,
    }
}

/// Find a section by its id.
pub fn find_group<'a>(node: &'a Node, id: &str) -> Option<&'a Node> {
    match node {
        Node::Group { id: gid, .. } if gid == id => Some(node),
        Node::Stack { children, .. } | Node::Group { children, .. } => {
            children.iter().find_map(|c| find_group(c, id))
        }
        _ => None,
    }
}

/// Whether an input field with this id exists anywhere in the tree.
pub fn find_input<'a>(node: &'a Node, id: &str) -> Option<&'a Node> {
    match node {
        Node::Input { id: iid, .. } if iid == id => Some(node),
        Node::Stack { children, .. } | Node::Group { children, .. } => {
            children.iter().find_map(|c| find_input(c, id))
        }
        _ => None,
    }
}

pub fn count_nodes(node: &Node) -> usize {
    1 + match node {
        Node::Stack { children, .. } | Node::Group { children, .. } => {
            children.iter().map(count_nodes).sum()
        }
        Node::List { rows, .. } => rows.iter().map(count_rows).sum(),
        _ => 0,
    }
}

fn count_rows(row: &molf_contract::Row) -> usize {
    count_nodes(&row.content) + row.children.iter().map(count_rows).sum::<usize>()
}

/// Wake the plugin up and wait for a finished panel.
pub fn activate(plugin: &mut PluginHandle) -> Arc<Node> {
    plugin.send(Event::Activate);
    wait_for_panel(plugin, Duration::from_secs(15)).expect("the plugin sent no panel")
}
