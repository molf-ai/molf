//! S11: changing the daemon's shell affects future PTYs only.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::{Stage, Window};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "settings-shell", source: "spec S11", checks: "shell changes affect new sessions without replacing existing PTYs",
    spec: "settings.md acceptance", plan: &["edit the daemon shell through Settings", "keep the original shell and start the new program in a new tab", "restore the original shell setting and verify both existing sessions survive"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn edit(stage: &mut Stage, window: &Window, shell: &str) {
    stage.key("ctrl-,");
    stage.settle(400);
    stage.type_text("terminal.shell");
    stage.settle(250);
    if let Some(frame) = stage.geometry(window) {
        stage.click((frame.x + frame.width - 210, frame.y + 230), 1);
        stage.key("ctrl-a"); stage.type_text(shell); stage.key("enter");
        stage.wait_until("shell setting is saved by the daemon", SOON, |stage| {
            fs::read(stage.dirs().config.join("daemon.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).is_some_and(|v| v["terminal"]["shell"] == shell)
        });
        stage.key("ctrl-w");
    }
}
fn run(stage: &mut Stage) {
    let wrapper = stage.out().join("fixture shell");
    stage.expect("write shell fixture", fs::write(&wrapper, "#!/bin/sh\nexport MOLF_TEST_SHELL=fixture\nexec /bin/sh\n").is_ok());
    stage.expect("make shell fixture executable", fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).is_ok());
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("settings-shell-app", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.wait_for_screen("initial shell ready", 1, "$", SOON);
    stage.type_line("shell_token=original");
    let initial = stage.session_infos();
    edit(stage, &window, wrapper.to_str().unwrap());
    stage.type_line("printf 'old-%s-%s\\n' \"$shell_token\" \"${MOLF_TEST_SHELL:-plain}\"");
    stage.wait_for_screen("editing shell does not replace the running process", 1, "old-original-plain", SOON);
    stage.key("ctrl-shift-t");
    stage.wait_until("new terminal exists", SOON, |stage| stage.session_infos().len() == 2);
    stage.type_line("shell_token=new; printf 'new-%s\\n' \"$MOLF_TEST_SHELL\"");
    stage.wait_for_screen("new terminal executes the selected shell path with spaces", 2, "new-fixture", SOON);
    stage.shot("new-shell");
    let before_restore = stage.session_infos();
    edit(stage, &window, "/bin/sh");
    stage.type_line("printf 'kept-%s-%s\\n' \"$shell_token\" \"$MOLF_TEST_SHELL\"");
    stage.wait_for_screen("restoring the setting leaves the second shell running", 2, "kept-new-fixture", SOON);
    stage.key("ctrl-shift-t");
    stage.wait_until("third terminal exists", SOON, |stage| stage.session_infos().len() == 3);
    stage.type_line("printf 'third-%s\\n' \"${MOLF_TEST_SHELL:-plain}\"");
    stage.wait_for_screen("future terminal uses the restored shell", 3, "third-plain", SOON);
    let after = stage.session_infos();
    stage.expect("configuration edits preserve both original incarnations", initial.len() == 1 && before_restore.len() == 2 && after.len() == 3 && before_restore.iter().all(|old| after.iter().any(|s| s.id == old.id && s.incarnation == old.incarnation && s.lifecycle.is_running())) && after.iter().any(|s| s.id == initial[0].id && s.incarnation == initial[0].incarnation));
    stage.shot("restored-shell-setting");
    stage.key("ctrl-shift-q"); stage.wait_exit(app, SOON);
}
