//! V8: native preview, explicit links and no implicit resource requests.
use super::{PLAIN_SHELL, Scenario};
use crate::scenario::Stage;
use std::{fs, net::TcpListener, time::Duration};

pub const SCENARIO: Scenario = Scenario {
    name: "markdown-ui",
    source: "spec V8",
    checks: "native source/preview, literal HTML, safe images and relative links",
    spec: "viewing.md",
    plan: &[
        "open Markdown and switch to native preview",
        "copy rendered text and verify images made no network request",
        "switch back to exact source and update the live preview",
    ],
    run: Some(run),
    needs_app: true,
};
const SOON: Duration = Duration::from_secs(7);
fn command(stage: &mut Stage, name: &str) {
    stage.key("ctrl-shift-p");
    stage.type_text(name);
    stage.key("enter");
    stage.settle(600);
}
fn run(stage: &mut Stage) {
    stage.set_env("RUST_BACKTRACE", "1");
    let fixture = stage.out().join("fixture");
    stage.expect("create folder", fs::create_dir_all(&fixture).is_ok());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let source = format!(
        "# Preview title\n\n[Next document][next]\n\n[next]: zznext.md \"Open next document\"\n\nA **bold** word and *emphasis*.\n\n- First item\n- Second item\n\n```rust\nfn demo() {{}}\n```\n\n![remote](http://127.0.0.1:{port}/image.png)\n\n<img src=\"http://127.0.0.1:{port}/hidden.png\">\n\n<script>do_not_execute()</script>\n"
    );
    let path = fixture.join("README.md");
    stage.expect("write Markdown", fs::write(&path, &source).is_ok());
    stage.expect(
        "write linked document",
        fs::write(
            fixture.join("zznext.md"),
            "# Linked document\n\nRelative navigation succeeded.\n",
        )
        .is_ok(),
    );
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("markdown-app", &["--cwd", fixture.to_str().unwrap()]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.settle(700);
    command(stage, "workspace::FocusFiles");
    stage.key("down");
    stage.key("enter");
    stage.settle(700);
    command(stage, "viewer::ShowPreview");
    stage.shot("preview");
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until(
        "copy contains rendered text and literal HTML",
        SOON,
        |stage| {
            stage.clipboard().is_some_and(|s| {
                s.contains("Preview title")
                    && s.contains("A bold word")
                    && s.contains("<script>do_not_execute()</script>")
            })
        },
    );
    stage.expect(
        "preview never requests remote images",
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
    );
    command(stage, "viewer::ShowSource");
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("source remains exact", SOON, |stage| {
        stage.clipboard().as_deref() == Some(source.as_str())
    });
    command(stage, "viewer::ShowPreview");
    let changed = source.replace("Preview title", "Updated title");
    stage.expect("save Markdown", fs::write(&path, &changed).is_ok());
    stage.settle(900);
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("preview follows the new revision", SOON, |stage| {
        stage
            .clipboard()
            .is_some_and(|s| s.contains("Updated title"))
    });
    stage.shot("updated");
    stage.expect(
        "reload never requests remote images",
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
    );
    stage.wait_until("preview mode is persisted", SOON, |stage| {
        !stage.files_mentioning("\"mode\": \"preview\"").is_empty()
    });
    command(stage, "viewer::OpenLink");
    stage.type_text("Next document");
    stage.expect("remove document while its link picker is open", fs::remove_file(&path).is_ok());
    stage.settle(900);
    stage.key("enter");
    stage.settle(400);
    stage.expect("missing document cannot activate a retained link", super::ownership::consistent(stage, 1, &[1, 2]));
    stage.shot("missing-link-source");
    stage.key("ctrl-a"); stage.key("ctrl-c");
    stage.wait_until("missing preserves rendered Markdown instead of switching to Source", SOON, |stage| {
        stage.clipboard().is_some_and(|text| text.contains("A bold word") && !text.contains("A **bold** word"))
    });
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + 650, frame.y + 550), 1);
        stage.settle(200);
        stage.click((frame.x + 320, frame.y + 187), 1);
    }
    stage.settle(500);
    stage.expect("clicking a link in a missing preview does not open a tab", super::ownership::consistent(stage, 1, &[1, 2]));
    stage.shot("missing-preview-click");
    stage.expect("restore the Markdown document", fs::write(&path, &changed).is_ok());
    stage.settle(900);
    stage.shot("restored-before-click");
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + 650, frame.y + 550), 1);
        stage.settle(200);
        stage.click((frame.x + 320, frame.y + 187), 1);
    }
    stage.settle(600);
    stage.shot("after-restored-click");
    stage.key("ctrl-a"); stage.key("ctrl-c");
    stage.wait_until("the same pointer target opens the restored document link", SOON, |stage| {
        stage.clipboard().is_some_and(|text| text.contains("Relative navigation succeeded."))
    });
    if !stage.clipboard().is_some_and(|text| text.contains("Relative navigation succeeded.")) { return; }
    stage.key("ctrl-w");
    stage.settle(400);
    command(stage, "viewer::OpenLink");
    stage.type_text("Next document");
    stage.expect("edit document while its link picker is open", fs::write(&path, format!("{changed}\nNew revision.\n")).is_ok());
    stage.settle(900);
    stage.key("enter");
    stage.settle(400);
    stage.expect("stale link selection does not open another tab", super::ownership::consistent(stage, 1, &[1, 2]));
    stage.shot("stale-link-picker");
    command(stage, "viewer::OpenLink");
    stage.type_text("no matching link");
    stage.key("enter");
    stage.shot("empty-links");
    stage.key("ctrl-a");
    stage.type_text("Next document");
    stage.shot("link-picker");
    stage.key("enter");
    stage.settle(700);
    stage.shot("linked");
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until(
        "relative link opens Markdown at the document root",
        SOON,
        |stage| {
            stage
                .clipboard()
                .is_some_and(|s| s.contains("Relative navigation succeeded."))
        },
    );
    stage.key("ctrl-w");
    command(stage, "viewer::ShowSource");
    command(stage, "viewer::OpenLink");
    stage.type_text("zznext.md");
    stage.key("escape");
    stage.key("escape");
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("cancelled link search returns focus to exact Markdown source", SOON, |stage| {
        stage.clipboard().as_deref() == Some(format!("{changed}\nNew revision.\n").as_str())
    });
    command(stage, "viewer::OpenLink");
    stage.type_text("zznext.md");
    stage.shot("source-link-search");
    stage.key("enter");
    stage.settle(500);
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("reference link selected by URL opens from Source", SOON, |stage| {
        stage.clipboard().is_some_and(|text| text.contains("Relative navigation succeeded."))
    });
    let long = (0..150).map(|line| format!("Paragraph {line}: reading position survives relaunch.\n\n")).collect::<String>();
    stage.expect("write a long preview", fs::write(fixture.join("zznext.md"), long).is_ok());
    stage.settle(900);
    if let Some(frame) = stage.geometry(&window) {
        stage.wheel((frame.x + 650, frame.y + 450), 12);
    }
    stage.wait_until("preview scroll is saved independently of source", SOON, |stage| preview_offset(stage) > 300.);
    stage.settle(300);
    let saved_offset = preview_offset(stage);
    stage.shot("scrolled-preview");
    command(stage, "viewer::ShowSource");
    stage.key("ctrl-a"); stage.key("ctrl-c");
    stage.wait_until("source remains available after dropping preview", SOON, |stage| {
        stage.clipboard().is_some_and(|text| text.starts_with("Paragraph 0:") && text.contains("Paragraph 149:"))
    });
    command(stage, "viewer::ShowPreview");
    stage.settle(900);
    stage.shot("rebuilt-preview-position");
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
    let restored = stage.launch("restored-preview", &[]);
    let restored_window = stage.window_of(restored, Duration::from_secs(30));
    stage.focus(&restored_window);
    stage.settle(1200);
    stage.shot("restored-preview-position");
    if let Some(frame) = stage.geometry(&restored_window) {
        stage.wheel((frame.x + 650, frame.y + 450), -1);
    }
    stage.wait_until("restored viewport scrolls from the saved position", SOON, |stage| {
        let offset = preview_offset(stage);
        offset > 0. && offset < saved_offset && saved_offset - offset < 150.
    });
    stage.key("ctrl-shift-w");
    stage.settle(500);
    stage.key("ctrl-shift-w");
    stage.settle(500);
    stage.type_line("printf 'markdown-%s\\n' closed");
    stage.wait_for_screen("close returns input to shell", 1, "markdown-closed", SOON);
}

fn preview_offset(stage: &Stage) -> f64 {
    let state: serde_json::Value = fs::read(stage.dirs().state.join("windows.json")).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    state["windows"][0]["tabs"].as_array().and_then(|tabs| tabs.iter()
        .find(|tab| tab["path"].as_str() == Some("zznext.md")))
        .and_then(|tab| tab["preview_offset"].as_f64()).unwrap_or(0.)
}
