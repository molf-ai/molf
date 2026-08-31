//! A scripted session, run against the real window.
//!
//! It lives **outside** the delivery path: it sends the events a human would
//! send and then reads what came back, so it measures and checks the pipeline
//! rather than itself. A self-check built into the path it measures only works
//! while that path is slow.
//!
//! What it proves is narrow but exactly what a screenshot cannot: that a click
//! reaches the plugin, that the plugin's answer reaches the panel, and that the
//! answer says what it should.

use std::time::Duration;

use gpui::{App, Entity};

use crate::plugin::{ActionEvent, Event, ExpandEvent, ToggleEvent};
use crate::plugin_model::PluginModel;
use crate::ui::{Node, Row};

/// Walk the panel and hand every row to the caller.
fn rows(node: &Node, out: &mut Vec<(String, Row)>, list: &str) {
    match node {
        Node::Stack { children, .. } | Node::Group { children, .. } => {
            let list = match node {
                Node::Group { id, .. } => id.as_str(),
                _ => list,
            };
            for child in children {
                rows(child, out, list);
            }
        }
        Node::List { id, rows: list_rows, .. } => {
            for row in list_rows {
                out.push((id.clone(), row.clone()));
                for child in &row.children {
                    out.push((id.clone(), child.clone()));
                }
            }
        }
        _ => {}
    }
    let _ = list;
}

fn collect(model: &PluginModel) -> Vec<(String, Row)> {
    let mut out = Vec::new();
    if let Some(panel) = model.snapshot() {
        rows(panel, &mut out, "panel");
    }
    out
}

/// Does any row look like a file of the working tree?
fn first_file(rows: &[(String, Row)]) -> Option<(String, String)> {
    rows.iter()
        .find(|(_, r)| r.id.starts_with("u:") || r.id.starts_with("s:"))
        .map(|(list, r)| (list.clone(), r.id.clone()))
}

fn first_commit(rows: &[(String, Row)]) -> Option<(String, String)> {
    rows.iter()
        .find(|(_, r)| r.lazy || r.id.len() == 40)
        .map(|(list, r)| (list.clone(), r.id.clone()))
}

pub fn start(model: Entity<PluginModel>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let settle = Duration::from_millis(400);
        cx.background_executor().timer(Duration::from_millis(900)).await;

        let mut passed = 0usize;
        let mut failed = 0usize;
        let mut check = |name: &str, ok: bool, detail: String| {
            if ok {
                passed += 1;
                println!("  ✓ {name}");
            } else {
                failed += 1;
                println!("  ✗ {name}: {detail}");
            }
        };

        // 1. The panel arrived at all.
        let start_rows = model.read_with(cx, |m, _| collect(m));
        check(
            "панель пришла и в ней есть строки",
            !start_rows.is_empty(),
            format!("строк {}", start_rows.len()),
        );

        // 2. A checkbox: the plugin owns the state, so the tick must come back
        //    in the next snapshot.
        if let Some((list, row)) = first_file(&start_rows) {
            let _ = model.update(cx, |m, _| {
                m.emit(Event::Toggle(ToggleEvent {
                    list_id: list.clone(),
                    row: row.clone(),
                    checked: true,
                }))
            });
            cx.background_executor().timer(settle).await;
            let after = model.read_with(cx, |m, _| collect(m));
            let ticked = after
                .iter()
                .find(|(_, r)| r.id == row)
                .map(|(_, r)| r.checked == Some(true))
                .unwrap_or(false);
            check("флажок вернулся отмеченным", ticked, format!("строка {row}"));
        } else {
            check("нашлась строка файла", false, "в панели нет строк файлов".into());
        }

        // 3. Expanding a commit: its files are fetched on demand, so children
        //    must appear where there were none.
        if let Some((list, sha)) = first_commit(&start_rows) {
            let before = model
                .read_with(cx, |m, _| collect(m))
                .iter()
                .filter(|(_, r)| r.id == sha)
                .map(|(_, r)| r.children.len())
                .next()
                .unwrap_or(0);
            let _ = model.update(cx, |m, _| {
                m.emit(Event::Expand(ExpandEvent {
                    list_id: list.clone(),
                    row: sha.clone(),
                    open: true,
                }))
            });
            cx.background_executor().timer(Duration::from_millis(900)).await;
            let after = model.read_with(cx, |m, _| collect(m));
            let opened = after.iter().any(|(_, r)| r.id == sha && !r.children.is_empty());
            check(
                "раскрытый коммит показал свои файлы",
                opened,
                format!("детей было {before}, стало {}", after.len()),
            );
        } else {
            check("нашёлся коммит", false, "в панели нет истории".into());
        }

        // 4. An unknown action must not take the panel down.
        let _ = model.update(cx, |m, _| {
            m.emit(Event::Action(ActionEvent { id: "no-such-action".into(), inputs: vec![] }))
        });
        cx.background_executor().timer(settle).await;
        let alive = model.read_with(cx, |m, _| !collect(m).is_empty());
        check("неизвестное действие не роняет панель", alive, "панель опустела".into());

        // 5. And the round trip is still measured, because that is what the
        //    probe was for in the first place.
        let _ = model.update(cx, |m, _| {
            m.emit(Event::Action(ActionEvent { id: "refresh".into(), inputs: vec![] }))
        });
        cx.background_executor().timer(settle).await;
        let _ = model.update(cx, |m, _| {
            if let Some(trip) = m.metrics().last() {
                println!("  круг: {}", trip.describe());
            }
        });

        println!("проверок пройдено {passed}, провалено {failed}");
        cx.update(|cx| cx.quit());
    })
    .detach();
}
