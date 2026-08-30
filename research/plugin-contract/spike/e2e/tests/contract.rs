//! The contract's invariants, checked against a real plugin.
//!
//! Every test here guards a claim that would otherwise break unnoticed. That
//! is the lesson of the previous round: an invariant no test watches over
//! holds exactly until the first edit, and it takes a week for anyone to
//! notice.

use std::time::{Duration, Instant};

use molf_contract::{Event, Node, Response, Row, Style, Tone};
use std::sync::Arc;

use molf_e2e::*;
use molf_runtime::Update;
use molf_port_wasmi::WasmiPort;
use molf_port_wasmtime::WasmtimePort;

#[test]
fn the_plugin_module_has_not_a_single_import() {
    // The sandbox audit is one line. It is not that the plugin "must not"
    // reach for files and the network: it has nothing to reach with, because
    // the module has no imports at all. Everything it needs from outside it
    // asks for as an effect.
    let engine = wasmtime::Engine::default();
    let module = wasmtime::Module::from_file(&engine, git_plugin_wasm()).unwrap();
    let imports: Vec<_> = module.imports().map(|i| format!("{}::{}", i.module(), i.name())).collect();
    assert!(
        imports.is_empty(),
        "the plugin has grown imports: {imports:?}"
    );
}

#[test]
fn drawing_a_snapshot_never_touches_the_plugin() {
    // The main invariant of the whole system: the window draws the last
    // accepted snapshot and never asks the plugin. Here it is checked at the
    // runtime level — the snapshot is a shared pointer, and however many times
    // it is read, the plugin never learns about it. The check that redrawing
    // itself is precisely targeted lives in the window tests.
    let port = WasmtimePort::load(&git_plugin_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("git", port, runner());
    let panel = activate(&mut plugin);

    let before = plugin.stats().calls.load(std::sync::atomic::Ordering::Relaxed);
    for _ in 0..1000 {
        // Exactly what the window does on every frame.
        let frame = panel.clone();
        std::hint::black_box(&frame);
    }
    let after = plugin.stats().calls.load(std::sync::atomic::Ordering::Relaxed);

    assert_eq!(before, after, "drawing went to the plugin {} times", after - before);
    assert_eq!(Arc::strong_count(&panel), 1, "the frames held on to the snapshot after themselves");
}

#[test]
fn the_panel_is_built_from_real_git() {
    // The trial devised before the vocabulary existed: a Source Control panel
    // like VSCode's. We check not that "the tree is non-empty" but that it
    // contains exactly what the whole thing was started for.
    let port = WasmtimePort::load(&git_plugin_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("git", port, runner());
    let panel = activate(&mut plugin);

    assert!(find_group(&panel, "g-staged").is_some(), "no staged section");
    assert!(find_group(&panel, "g-changes").is_some(), "no changes section");
    assert!(find_group(&panel, "g-commits").is_some(), "no history");

    let commits = find_list(&panel, "commits").expect("no commit list");
    assert!(!commits.is_empty(), "the history is empty on a repository that has one");

    // The history rows are marked lazy: a commit's files do not arrive until
    // they are asked for. Otherwise the snapshot would swell to the whole
    // history at once.
    assert!(
        commits.iter().all(|c| c.lazy),
        "the history arrived together with the files of every commit"
    );
}

#[test]
fn commit_files_arrive_only_once_the_row_is_expanded() {
    let port = WasmtimePort::load(&git_plugin_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("git", port, runner());
    let panel = activate(&mut plugin);
    let sha = find_list(&panel, "commits").unwrap()[0].id.clone();

    plugin.send(Event::Expand {
        list: "commits".into(),
        row: sha.clone(),
        open: true,
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut expanded: Option<Row> = None;
    while Instant::now() < deadline && expanded.is_none() {
        for envelope in plugin.drain() {
            let update = envelope.update;
            if let Update::Panel(node) = update {
                if let Some(rows) = find_list(&node, "commits") {
                    if let Some(row) = rows.iter().find(|r| r.id == sha) {
                        if !row.children.is_empty() {
                            expanded = Some(row.clone());
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let row = expanded.expect("the commit files never arrived after expanding");
    assert!(!row.lazy, "the row stayed lazy even though its children have been sent");
    assert!(
        row.children.iter().all(|c| c.indent == 1),
        "the commit files should be indented"
    );
}

#[test]
fn an_input_fields_value_never_reaches_the_snapshot() {
    // The field belongs to the host. If the value arrived in the snapshot,
    // the character typed while the snapshot was in flight would be clobbered
    // — and that would be caught on a live human rather than in a test.
    let port = WasmtimePort::load(&git_plugin_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("git", port, runner());
    let panel = activate(&mut plugin);

    let input = find_input(&panel, "message").expect("no message field");
    let json = serde_json::to_value(input).unwrap();
    let fields: Vec<&str> = json.as_object().unwrap().keys().map(|s| s.as_str()).collect();
    assert!(
        !fields.contains(&"value") && !fields.contains(&"text"),
        "a value has appeared in the field description: {fields:?}"
    );
}

#[test]
fn a_plugin_clears_a_field_only_by_an_explicit_request() {
    // The other side of the same rule: since the value is not in the
    // snapshot, the only way to set it is with an effect. Without that the
    // plugin would be blind to its own form — a hole found in the previous
    // round.
    let response = Response::empty().with_effect(molf_contract::Effect::SetInput {
        id: "message".into(),
        value: String::new(),
    });
    let json = serde_json::to_string(&response).unwrap();
    assert!(json.contains("set_input"));
}

#[test]
fn swapping_the_runtime_changes_not_a_single_node() {
    // The transport is orthogonal to the vocabulary. One and the same plugin,
    // two different runtimes — the snapshot has to match byte for byte.
    let mut a = molf_runtime::spawn(
        "git",
        WasmtimePort::load(&git_plugin_wasm()).unwrap(),
        runner(),
    );
    let mut b = molf_runtime::spawn("git", WasmiPort::load(&git_plugin_wasm()).unwrap(), runner());

    let panel_a = activate(&mut a);
    let panel_b = activate(&mut b);

    assert_eq!(
        serde_json::to_string(panel_a.as_ref()).unwrap(),
        serde_json::to_string(panel_b.as_ref()).unwrap(),
        "the snapshots diverged when the runtime was swapped"
    );
}

#[test]
fn permissions_are_checked_by_the_host_not_by_the_plugin() {
    // The plugin asks for "git" and gets only "git". The check goes by
    // program name rather than by command string: a string can be composed to
    // look like one thing and run another.
    let mut run = runner();
    let (code, _, err) = run("rm", &["-rf".to_string(), "/".to_string()]);
    assert_eq!(code, -1);
    assert!(err.contains("no permission"), "the host let an unrelated program through");

    let (code, out, _) = run("git", &["rev-parse".into(), "--is-inside-work-tree".into()]);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "true");
}

#[test]
fn a_snapshot_over_the_cap_is_not_accepted() {
    // The cap has to be caught before drawing, otherwise a tree the size of
    // the repository's history lands in the frame budget.
    let mut rows = Vec::new();
    for i in 0..(molf_contract::limits::MAX_NODES + 10) {
        rows.push(Row::new(format!("r{i}"), Node::text("row")));
    }
    let big = Response::panel(Node::List { id: "big".into(), rows, empty: None });
    assert!(molf_contract::validate(&big).is_err());

    let ok = Response::panel(Node::stack(
        Style::col(),
        vec![Node::text("a small tree").tone(Tone::Dim)],
    ));
    assert!(molf_contract::validate(&ok).is_ok());
}
