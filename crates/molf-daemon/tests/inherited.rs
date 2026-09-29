mod common;
use common::*;
use molf_proto::Call;

#[test]
fn the_agent_run_that_started_the_daemon_does_not_reach_its_terminals() {
    // SAFETY: the only test in this binary, and no daemon thread runs yet.
    unsafe {
        std::env::set_var("CLAUDECODE", "1");
        std::env::set_var("CLAUDE_CODE_CHILD_SESSION", "1");
        std::env::set_var("CLAUDE_CODE_SESSION_ID", "59274c3a-52b2-46ce-b2b4-d67fd734b3ce");
        std::env::set_var("CLAUDE_CODE_USE_BEDROCK", "kept");
        std::env::set_var("CLAUDE_CONFIG_DIR", "/Users/someone/.claude-personal");
    }
    let daemon = start();
    let peer = connect(&daemon);
    let script = r#"printf 'child=%s code=%s id=%s bedrock=%s account=%s.\n' "${CLAUDE_CODE_CHILD_SESSION-none}" "${CLAUDECODE-none}" "${CLAUDE_CODE_SESSION_ID-none}" "${CLAUDE_CODE_USE_BEDROCK-none}" "${CLAUDE_CONFIG_DIR-none}"; exec sleep 30"#;
    let session = peer.spawn_program(&folder(daemon._temp.path(), "work"), Some("/bin/sh"), &["-c", script]);
    let mut replica = peer.attach(session.id);
    let clean = "child=none code=none id=none bedrock=kept account=none.";
    assert!(peer.wait_for_text(session.id, &mut replica, clean), "{}", text_of(&replica));
    peer.ok(Call::Shutdown);
}
