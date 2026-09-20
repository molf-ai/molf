//! V3/V4/V5: read-only text arrives over the real daemon connection.
use super::{PLAIN_SHELL, Scenario};
use crate::scenario::Stage;
use std::{fs, time::Duration};

pub const SCENARIO: Scenario = Scenario {
    name: "viewer-ui",
    source: "spec V3–V6",
    checks: "file opening, read-only selection/copy, atomic-save, missing and recovery",
    spec: "viewing.md",
    plan: &[
        "open a source file through Files and copy its text",
        "typing cannot edit it or reach the hidden terminal",
        "atomic replacement updates the body; deletion keeps the last text",
        "recreation recovers; binary bytes produce an honest state",
    ],
    run: Some(run),
    needs_app: true,
};
const SOON: Duration = Duration::from_secs(7);
fn copy(stage: &mut Stage) {
    stage.key("ctrl-a");
    stage.key("ctrl-c");
}
fn run(stage: &mut Stage) {
    stage.set_env("RUST_BACKTRACE", "1");
    let fixture = stage.out().join("fixture");
    stage.expect("create plain folder", fs::create_dir_all(&fixture).is_ok());
    let path = fixture.join("main.rs");
    let source = "// viewer fixture — UTF-8\nfn main() {\n    println!(\"original-marker\");\n}\n";
    stage.expect("write source", fs::write(&path, source).is_ok());
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("viewer-app", &["--cwd", fixture.to_str().unwrap()]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.settle(700);
    stage.key("ctrl-shift-p");
    stage.type_text("workspace::FocusFiles");
    stage.key("enter");
    stage.settle(500);
    stage.key("down");
    stage.key("enter");
    stage.settle(700);
    stage.shot("source");
    copy(stage);
    stage.wait_until("copied source matches the daemon file", SOON, |stage| {
        stage.clipboard().as_deref() == Some(source)
    });
    stage.type_text("DO_NOT_WRITE");
    stage.expect(
        "typing leaves the file unchanged",
        fs::read_to_string(&path).is_ok_and(|text| text == source),
    );
    copy(stage);
    stage.wait_until(
        "typing leaves the displayed source unchanged",
        SOON,
        |stage| stage.clipboard().as_deref() == Some(source),
    );
    stage.key("ctrl-shift-f");
    stage.type_text("original-marker");
    stage.shot("search");
    stage.key("escape");
    let updated = source.replace("original-marker", "replacement-marker");
    stage.expect(
        "write replacement",
        fs::write(fixture.join("saved.tmp"), &updated).is_ok(),
    );
    stage.expect(
        "atomic save",
        fs::rename(fixture.join("saved.tmp"), &path).is_ok(),
    );
    stage.settle(700);
    copy(stage);
    stage.wait_until("atomic save updates the open file", SOON, |stage| {
        stage.clipboard().as_deref() == Some(updated.as_str())
    });
    stage.shot("updated");
    stage.expect("delete open source", fs::remove_file(&path).is_ok());
    stage.settle(700);
    stage.shot("missing");
    copy(stage);
    stage.wait_until("missing retains the last good body", SOON, |stage| {
        stage.clipboard().as_deref() == Some(updated.as_str())
    });
    stage.expect("recreate source", fs::write(&path, source).is_ok());
    stage.settle(700);
    copy(stage);
    stage.wait_until("recreation recovers the open document", SOON, |stage| {
        stage.clipboard().as_deref() == Some(source)
    });
    stage.expect(
        "write binary bytes",
        fs::write(&path, [0u8, 1, 255, 0]).is_ok(),
    );
    stage.settle(700);
    stage.shot("unsupported");
    stage.key("ctrl-w");
    stage.expect("restore fixture", fs::write(&path, source).is_ok());
    stage.settle(700);
    stage.type_text("discardword");
    stage.key("ctrl-w");
    stage.type_line("printf 'viewer-%s\\n' closed");
    stage.shot("closed");
    stage.wait_for_screen(
        "closing returns focus to the terminal",
        1,
        "viewer-closed",
        SOON,
    );
    stage.expect(
        "document bytes are absent from persistent state",
        stage.files_mentioning("original-marker").is_empty(),
    );
}
