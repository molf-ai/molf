use molf_plugin_runtime::{Lab, Sessions};
use molf_proto::{SessionInfo, plugin::*};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

struct NoSessions;
impl Sessions for NoSessions {
    fn exists(&self, _: u64) -> bool {
        false
    }
    fn open_log(&self, _: &str, _: &Path) -> anyhow::Result<SessionInfo> {
        anyhow::bail!("Session facade is exercised by the native integration probe")
    }
}
fn lab() -> (Lab, tempfile::TempDir, String, String) {
    let temp = tempfile::tempdir().unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let status = Command::new("python3")
        .arg(root.join("scripts/fixtures.py"))
        .arg(temp.path().join("repos"))
        .status()
        .unwrap();
    assert!(status.success());
    let lab = Lab::load(
        &root.join("plugins/dist"),
        &temp.path().join("logs"),
        Arc::new(NoSessions),
    )
    .unwrap();
    let a = temp
        .path()
        .join("repos/aurora")
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let b = temp
        .path()
        .join("repos/borealis")
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    (lab, temp, a, b)
}
fn open(lab: &mut Lab, owner: u64, plugin: &str, root: &str) -> PluginSnapshot {
    lab.request(
        owner,
        PluginRequest::Open {
            plugin: plugin.into(),
            root: root.into(),
        },
    )
    .unwrap()
}
fn action(
    lab: &mut Lab,
    owner: u64,
    view: &PluginSnapshot,
    nonce: u64,
    action: &str,
    value: &str,
) -> PluginSnapshot {
    lab.request(
        owner,
        PluginRequest::Action {
            view: view.view,
            epoch: view.epoch,
            nonce,
            action: action.into(),
            value: value.into(),
            revision: 7,
        },
    )
    .unwrap()
}
fn wait(lab: &mut Lab) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        lab.pump();
        if lab.active_jobs() == 0 {
            lab.pump();
            if lab.active_jobs() == 0 {
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "all operations must reach a terminal state"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    lab.pump();
}
fn git(root: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn real_git_commit_captures_target_and_deduplicates_while_views_change() {
    let (mut lab, _temp, a, b) = lab();
    let first = open(&mut lab, 10, "git", &a);
    let second = open(&mut lab, 10, "git", &b);
    wait(&mut lab);
    assert!(
        lab.request(11, PluginRequest::Poll { view: first.view })
            .is_err()
    );
    action(&mut lab, 10, &first, 1, "stage-all", "");
    wait(&mut lab);
    let started = Instant::now();
    action(&mut lab, 10, &first, 2, "commit", "Captured Aurora");
    let accept = started.elapsed();
    assert!(accept < Duration::from_millis(200));
    action(
        &mut lab,
        10,
        &first,
        2,
        "commit",
        "Duplicate must not execute",
    );
    let started = Instant::now();
    let other = lab
        .request(10, PluginRequest::Poll { view: second.view })
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(200));
    assert_eq!(other.root, b);
    let switched = lab
        .request(
            10,
            PluginRequest::Context {
                view: first.view,
                epoch: 2,
                root: b.clone(),
            },
        )
        .unwrap();
    assert!(
        lab.request(
            10,
            PluginRequest::Action {
                view: first.view,
                epoch: 1,
                nonce: 3,
                action: "stage-all".into(),
                value: String::new(),
                revision: 7
            }
        )
        .is_err()
    );
    wait(&mut lab);
    let result = lab
        .request(
            10,
            PluginRequest::Poll {
                view: switched.view,
            },
        )
        .unwrap();
    assert!(
        result.clear.is_none(),
        "old completion cannot clear the new context"
    );
    assert_eq!(
        git(&a, &["log", "-1", "--format=%s"]).trim(),
        "Captured Aurora"
    );
    assert_eq!(git(&a, &["rev-list", "--count", "HEAD"]).trim(), "2");
    assert_eq!(git(&b, &["rev-list", "--count", "HEAD"]).trim(), "1");
    println!(
        "git_accept_ms={:.3}; two windows share owner 10; commit target and dedup PASS",
        accept.as_secs_f64() * 1000.
    );
}

#[test]
fn completion_carries_submitted_field_revision() {
    let (mut lab, _temp, a, _) = lab();
    let view = open(&mut lab, 10, "git", &a);
    wait(&mut lab);
    action(&mut lab, 10, &view, 1, "stage-all", "");
    wait(&mut lab);
    action(&mut lab, 10, &view, 2, "commit", "Keep a later draft");
    wait(&mut lab);
    let snapshot = lab
        .request(10, PluginRequest::Poll { view: view.view })
        .unwrap();
    assert_eq!(
        snapshot.clear.unwrap().revision,
        7,
        "a GUI at revision 8 must ignore this patch"
    );
}

#[test]
fn jobs_survive_owner_disconnect_cancel_as_groups_and_bound_both_pipes() {
    let (mut lab, temp, a, b) = lab();
    let first = open(&mut lab, 10, "runbook", &a);
    let second = open(&mut lab, 10, "runbook", &b);
    let slow = action(&mut lab, 10, &first, 1, "slow", "");
    let cancel = slow
        .rows
        .iter()
        .flat_map(|r| &r.buttons)
        .find(|b| b.action.starts_with("cancel:"))
        .unwrap()
        .action
        .clone();
    assert!(
        lab.request(
            10,
            PluginRequest::Action {
                view: second.view,
                epoch: 1,
                nonce: 1,
                action: cancel.clone(),
                value: String::new(),
                revision: 0
            }
        )
        .is_err()
    );
    lab.close_owner(10);
    let reopened = open(&mut lab, 20, "runbook", &a);
    assert!(reopened.rows.iter().any(|r| r.text.contains("running")));
    let started = Instant::now();
    action(&mut lab, 20, &reopened, 1, &cancel, "");
    wait(&mut lab);
    println!(
        "cancel_group_ms={:.3}",
        started.elapsed().as_secs_f64() * 1000.
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    action(&mut lab, 20, &reopened, 2, "flood", "");
    wait(&mut lab);
    let snapshot = lab
        .request(
            20,
            PluginRequest::Poll {
                view: reopened.view,
            },
        )
        .unwrap();
    assert!(
        snapshot
            .rows
            .iter()
            .any(|r| r.text.contains("output capped"))
    );
    for entry in std::fs::read_dir(temp.path().join("logs")).unwrap() {
        assert!(entry.unwrap().metadata().unwrap().len() < 65_700);
    }
}

#[test]
fn traps_and_reload_isolate_plugins_and_do_not_replay_running_jobs() {
    let (mut lab, _temp, a, b) = lab();
    let first = open(&mut lab, 10, "runbook", &a);
    let second = open(&mut lab, 10, "git", &b);
    action(&mut lab, 10, &first, 1, "check", "");
    let trapped = action(&mut lab, 10, &first, 2, "spin", "");
    assert!(
        trapped.error.is_some(),
        "fuel ends a guest that never returns"
    );
    assert!(
        lab.request(10, PluginRequest::Poll { view: second.view })
            .unwrap()
            .error
            .is_none()
    );
    let reloaded = lab
        .request(10, PluginRequest::Reload { view: first.view })
        .unwrap();
    assert_eq!(reloaded.generation, 2);
    wait(&mut lab);
    let snapshot = lab
        .request(10, PluginRequest::Poll { view: first.view })
        .unwrap();
    assert_eq!(
        snapshot.rows.len(),
        1,
        "reload must not replay a user operation"
    );
    assert!(snapshot.rows[0].text.contains("succeeded"));
    assert!(snapshot.error.is_none());
}
