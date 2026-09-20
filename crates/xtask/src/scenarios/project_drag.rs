//! Project row moves and CLI sessions preserve process, cwd and unique ownership.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use molf_client::{Client, Event};
use molf_proto::{Call, CallResult, WirePath};
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "project-drag", source: "spec P30/P34", checks: "row filing, window transfers and hidden CLI sessions",
    spec: "projects.md P30/P34 and acceptance 3", plan: &["file a free session by dropping its row", "move it between projects", "cancel a move and unfile it without changing cwd or shell", "tear off the row and return it without duplicate tabs", "open a hidden CLI session from Projects and exit its shell"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn input(stage: &mut Stage, marker: &str) {
    // Pointer down focuses the list; Escape must still return to the terminal.
    stage.key("escape");
    stage.type_line(&format!("printf '{marker}-%s\\n' \"$project_drag_token\""));
    stage.wait_for_screen("row drop preserves shell state and keyboard input", 1, &format!("{marker}-original"), SOON);
}
fn run(stage: &mut Stage) {
    let one = stage.out().join("One");
    let two = stage.out().join("Two");
    for root in [&one, &two] {
        stage.expect("create project fixture", fs::create_dir_all(root).is_ok());
        super::git_ui::git(stage, root, &["init", "-q"]);
    }
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("project-drag-app", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.wait_for_screen("shell ready", 1, "$", SOON);
    stage.type_line("project_drag_token=original");
    // Only fixture creation bypasses the GUI. All home changes below are drops.
    let (framed, hello) = molf_client::connect(&stage.dirs().runtime.join("daemon.sock"), molf_proto::Encoding::MessagePack, "project-drag-fixture", &[]).unwrap();
    let client = Client::start(framed, hello, Box::new(|_: Event| {})).unwrap();
    for root in [&one, &two] {
        stage.expect("register fixture project", matches!(client.call_blocking(Call::CreateProject { root: WirePath::new(root.clone()) }, SOON), CallResult::Ok));
    }
    stage.key("ctrl-shift-b");
    stage.key("escape");
    stage.settle(400);
    let before = stage.session_infos();
    let Some(frame) = stage.geometry(&window) else { return; };
    stage.click((frame.x + 420, frame.y + 200), 1);
    let x = frame.x + 110;
    stage.shot("free-row");
    stage.drag((x, frame.y + 184), (x, frame.y + 90));
    stage.wait_until("row drop files the free session under One", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.home.as_ref().is_some_and(|p| p.as_path() == one)));
    input(stage, "filed");
    stage.shot("under-one");
    stage.drag((x, frame.y + 127), (x, frame.y + 160));
    stage.wait_until("row drop moves the session from One to Two", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.home.as_ref().is_some_and(|p| p.as_path() == two)));
    input(stage, "moved");
    stage.shot("under-two");
    stage.drag_begin((x, frame.y + 157));
    stage.drag_to((x, frame.y + 90));
    stage.key("escape");
    stage.drag_end();
    stage.settle(300);
    let kept = stage.session_infos().first().is_some_and(|s| s.home.as_ref().is_some_and(|p| p.as_path() == two));
    stage.expect("Escape cancels the row move", kept);
    stage.drag((x, frame.y + 157), (x, frame.y + 201));
    stage.wait_until("No project unfiles the dropped session", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.home.is_none()));
    input(stage, "unfiled");
    let after = stage.session_infos();
    stage.expect("home changes preserve identity, incarnation and cwd", before.len() == 1 && after.len() == 1 && before[0].id == after[0].id && before[0].incarnation == after[0].incarnation && before[0].cwd == after[0].cwd && after[0].lifecycle.is_running());
    stage.shot("free-again");
    stage.key("ctrl-shift-t");
    stage.wait_until("second shell keeps the source window alive", SOON, |stage| stage.session_infos().len() == 2);
    stage.drag((x, frame.y + 184), (80, 30));
    stage.wait_until("dragging a session row outside creates another window", SOON, |stage| stage.windows_of(app).len() == 2 && super::ownership::consistent(stage, 2, &[1, 2]));
    stage.shot("row-detached");
    if let Some(detached) = stage.windows_of(app).into_iter().find(|w| *w != window) {
        stage.focus(&detached);
        stage.type_line("printf 'detached-%s\\n' \"$project_drag_token\"");
        stage.wait_for_screen("detached row keeps the original shell and focus", 1, "detached-original", SOON);
        stage.key("ctrl-shift-b");
        stage.settle(300);
        if let Some(bounds) = stage.geometry(&detached) {
            stage.drag((bounds.x + 110, bounds.y + 184), (frame.x + frame.width - 10, frame.y + 250));
            stage.wait_until("returning the row closes its empty detached window", SOON, |stage| stage.windows_of(app).len() == 1);
        }
    }
    stage.focus(&window);
    stage.wait_until("returned tabs occur exactly once in the remaining window", SOON, |stage| super::ownership::consistent(stage, 1, &[1, 2]));
    stage.type_line("printf 'returned-%s\\n' \"$project_drag_token\"");
    stage.wait_for_screen("returned row keeps shell state and keyboard ownership", 1, "returned-original", SOON);
    let returned = stage.session_infos();
    stage.expect("row window moves preserve original session identity and cwd", returned.len() == 2 && returned.iter().any(|s| s.id == before[0].id && s.incarnation == before[0].incarnation && s.cwd == before[0].cwd && s.home.is_none() && s.lifecycle.is_running()));
    stage.shot("row-returned");
    let spawned = stage.cli(&["spawn", "--cwd", "/tmp"]);
    stage.expect("CLI spawn succeeds", spawned.code == Some(0));
    stage.wait_until("CLI session stays hidden while both shown tabs remain", SOON, |stage| stage.session_infos().len() == 3 && super::ownership::consistent(stage, 1, &[1, 2]));
    stage.settle(300);
    stage.shot("cli-hidden");
    stage.click((x, frame.y + 264), 1);
    stage.wait_until("clicking the CLI session row creates its first tab", SOON, |stage| super::ownership::consistent(stage, 1, &[1, 2, 3]));
    stage.type_line("printf 'cli-%s\\n' opened");
    stage.wait_for_screen("CLI session accepts keyboard input after opening", 3, "cli-opened", SOON);
    stage.type_line("exit");
    stage.wait_until("CLI shell exit removes only its session and tab", SOON, |stage| stage.session_infos().len() == 2 && super::ownership::consistent(stage, 1, &[1, 2]));
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
}
