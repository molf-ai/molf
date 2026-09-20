//! Regression checks for F3/F6: a session has one visible tab, and selecting
//! it through Projects changes both the dock and the keyboard destination.

use super::{PLAIN_SHELL, Scenario};
use crate::scenario::{Stage, ordinals};
use serde_json::Value;
use std::time::Duration;

pub const SCENARIO: Scenario = Scenario {
    name: "ownership",
    source: "owner feedback F3/F6",
    checks: "session activation, tear-off and return without duplicate panels",
    spec: "windowing.md W21–W22, projects.md P14",
    plan: &[
        "detach the only terminal; the old window closes and the new one owns its tab",
        "create two free terminals; select the first through Projects and send input",
        "detach it; each tab occurs once in the persisted dock layout",
        "return it; only one window remains and both sessions still run",
        "hide and reopen a tab through Projects; keyboard input follows it",
        "hide all tabs; create a free terminal by the default shortcut in the empty window",
    ],
    run: Some(run),
    needs_app: true,
};

const SOON: Duration = Duration::from_secs(10);

fn layout(stage: &Stage) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(stage.dirs().state.join("windows.json")).ok()?).ok()
}

fn panels(value: &Value, out: &mut Vec<u64>) {
    match value {
        Value::Object(fields) => {
            if fields.get("panel_name").and_then(Value::as_str) == Some("Tab") {
                if let Some(id) = value.pointer("/info/panel/tab").and_then(Value::as_u64) {
                    out.push(id);
                }
            }
            for child in fields.values() {
                panels(child, out);
            }
        }
        Value::Array(values) => {
            for child in values {
                panels(child, out);
            }
        }
        _ => {}
    }
}

pub(super) fn consistent(stage: &Stage, count: usize, tabs: &[u64]) -> bool {
    let Some(state) = layout(stage) else {
        return false;
    };
    let Some(windows) = state["windows"].as_array() else {
        return false;
    };
    if windows.len() != count {
        return false;
    }
    let mut all = Vec::new();
    for window in windows {
        let mut actual = Vec::new();
        panels(&window["dock"], &mut actual);
        let Some(tabs) = window["tabs"].as_array() else {
            return false;
        };
        let mut expected: Vec<_> = tabs.iter().filter_map(|tab| tab["id"].as_u64()).collect();
        actual.sort_unstable();
        expected.sort_unstable();
        if actual != expected {
            return false;
        }
        all.extend(actual);
    }
    all.sort_unstable();
    all == tabs
}

fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("ownership-app", &["--cwd", "/tmp"]);
    let first = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&first);
    stage.settle(1000);
    stage.key("ctrl-shift-n");
    stage.wait_until(
        "detaching the only tab replaces its window",
        SOON,
        |stage| {
            let windows = stage.windows_of(app);
            windows.len() == 1 && windows[0] != first && consistent(stage, 1, &[1])
        },
    );
    let first = stage.window_of(app, SOON);
    stage.focus(&first);
    stage.key("ctrl-shift-t");
    stage.wait_until("two sessions exist", SOON, |stage| {
        stage.sessions().len() == 2
    });
    let before = stage.sessions();
    stage.key("ctrl-shift-b");
    stage.key("Up");
    stage.key("Return");
    stage.type_line("printf 'selected-%s\\n' first");
    stage.wait_for_screen(
        "Projects activates the first terminal",
        1,
        "selected-first",
        SOON,
    );
    stage.wait_until("activation preserves tab order", SOON, |stage| {
        layout(stage).is_some_and(|state| {
            let mut order = Vec::new();
            panels(&state["windows"][0]["dock"], &mut order);
            order == [1, 2] && state["windows"][0]["active"].as_u64() == Some(1)
        })
    });
    stage.key("ctrl-shift-n");
    stage.wait_until("tear-off opens a second window", SOON, |stage| {
        stage.windows_of(app).len() == 2
    });
    stage.wait_until(
        "each tab belongs to exactly one dock after tear-off",
        SOON,
        |stage| consistent(stage, 2, &[1, 2]),
    );
    stage.shot("detached");
    if let Some(detached) = stage
        .windows_of(app)
        .into_iter()
        .find(|window| *window != first)
    {
        stage.focus(&detached);
        stage.key("ctrl-shift-n");
        stage.wait_until("return closes the empty window", SOON, |stage| {
            stage.windows_of(app).len() == 1
        });
        stage.wait_until("both tabs are back in one dock", SOON, |stage| {
            consistent(stage, 1, &[1, 2])
        });
    }
    stage.focus(&first);
    stage.key("ctrl-shift-w");
    stage.wait_until(
        "Close tab removes its panel but keeps the session",
        SOON,
        |stage| consistent(stage, 1, &[2]),
    );
    stage.key("ctrl-shift-b");
    stage.key("Up");
    stage.key("Return");
    stage.wait_until("Projects reopens the hidden tab", SOON, |stage| {
        consistent(stage, 1, &[1, 2])
    });
    stage.type_line("printf 'reopened-%s\\n' first");
    stage.wait_for_screen("the reopened tab receives input", 1, "reopened-first", SOON);
    let after = stage.sessions();
    stage.expect(
        "moves preserve the sessions",
        ordinals(&before) == ordinals(&after),
    );
    stage.key("ctrl-shift-w");
    stage.wait_until("the first tab is hidden again", SOON, |stage| {
        consistent(stage, 1, &[2])
    });
    stage.key("ctrl-shift-w");
    stage.wait_until("the last window stays open without tabs", SOON, |stage| {
        consistent(stage, 1, &[]) && stage.windows_of(app).len() == 1
    });
    stage.key("Escape");
    stage.key("ctrl-shift-t");
    stage.wait_until(
        "the default shortcut creates a free terminal in an empty window",
        SOON,
        |stage| consistent(stage, 1, &[3]) && stage.sessions().len() == 3,
    );
    stage.type_line("sleep 30");
    stage.settle(300);
    stage.key("ctrl-c");
    stage.type_line("printf 'survived-%s\\n' interrupt");
    stage.wait_for_screen(
        "Ctrl+C leaves the shell alive",
        3,
        "survived-interrupt",
        SOON,
    );
    stage.key("ctrl-d");
    stage.wait_until(
        "Ctrl+D removes both the tab and the session",
        SOON,
        |stage| consistent(stage, 1, &[]) && stage.sessions().len() == 2,
    );
    stage.key("Escape");
    stage.key("ctrl-shift-t");
    stage.wait_until("a new terminal opens after shell exit", SOON, |stage| {
        consistent(stage, 1, &[4])
    });
    stage.type_line("exit");
    stage.wait_until("exit also removes the tab and session", SOON, |stage| {
        consistent(stage, 1, &[]) && stage.sessions().len() == 2
    });
    stage.shot("returned");
}
