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
        "# Preview title\n\n[Next document](zznext.md)\n\nA **bold** word and *emphasis*.\n\n- First item\n- Second item\n\n```rust\nfn demo() {{}}\n```\n\n![remote](http://127.0.0.1:{port}/image.png)\n\n<img src=\"http://127.0.0.1:{port}/hidden.png\">\n\n<script>do_not_execute()</script>\n"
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
    if let Some(geometry) = stage.geometry(&window) {
        stage.click((geometry.x + 700, geometry.y + 600), 1);
        stage.settle(250);
        stage.click((geometry.x + 330, geometry.y + 187), 1);
    }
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
    stage.key("ctrl-shift-w");
    stage.settle(500);
    stage.key("ctrl-shift-w");
    stage.settle(500);
    stage.type_line("printf 'markdown-%s\\n' closed");
    stage.wait_for_screen("close returns input to shell", 1, "markdown-closed", SOON);
}
