//! Two example plugins share only this tiny task adapter and UI vocabulary.
use futures::{channel::oneshot, executor::LocalPool, task::LocalSpawnExt};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
wit_bindgen::generate!({ path: "../wit", world: "plugin" });
use molf::plugin_lab::{host, types::*};

type Inbox = Rc<RefCell<BTreeMap<u64, oneshot::Sender<Completion>>>>;
#[derive(Default)]
struct Model {
    pool: LocalPool,
    inbox: Inbox,
    data: Rc<RefCell<BTreeMap<String, Repo>>>,
}
#[derive(Default)]
struct Repo {
    #[cfg(feature = "git")]
    status: Vec<u8>,
    notice: String,
    busy: bool,
}

async fn run(
    inbox: &Inbox,
    program: &str,
    args: Vec<String>,
    label: &str,
) -> Result<Vec<u8>, String> {
    let id = host::start(&Command {
        program: program.into(),
        args,
        label: label.into(),
        timeout_ms: 30_000,
    })?;
    let (tx, rx) = oneshot::channel();
    inbox.borrow_mut().insert(id, tx);
    let output = rx
        .await
        .map_err(|_| "Operation was interrupted".to_string())?;
    if output.cancelled {
        return Err("Cancelled".into());
    }
    if output.truncated {
        return Err("Output exceeded the capture limit; inspect the bounded log".into());
    }
    if output.code != 0 {
        return Err(format!(
            "Exit {}: {}",
            output.code,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(output.stdout)
}

fn button(action: impl Into<String>, label: impl Into<String>, enabled: bool) -> Button {
    Button {
        action: action.into(),
        label: label.into(),
        enabled,
    }
}

impl Model {
    fn dispatch(&mut self, a: Action) {
        if let Some(id) = a.name.strip_prefix("log:").and_then(|id| id.parse().ok()) {
            if let Err(error) = host::reveal_job(id) {
                self.data
                    .borrow_mut()
                    .entry(a.context.root)
                    .or_default()
                    .notice = error;
            }
            return;
        }
        if a.name == "crash" {
            panic!("Requested fixture crash");
        }
        if a.name == "spin" {
            loop {
                std::hint::spin_loop();
            }
        }
        let data = self.data.clone();
        let inbox = self.inbox.clone();
        #[cfg(feature = "git")]
        {
            let mut repos = data.borrow_mut();
            let repo = repos.entry(a.context.root.clone()).or_default();
            if repo.busy {
                return;
            }
            repo.busy = true;
        }
        self.pool
            .spawner()
            .spawn_local(async move {
                let root = a.context.root.clone();
                #[cfg(feature = "git")]
                let result = async {
                    if a.name == "commit" {
                        if a.value.trim().is_empty() {
                            return Err("Enter a commit message".to_string());
                        }
                        run(
                            &inbox,
                            "git",
                            vec!["commit".into(), "-m".into(), a.value],
                            "Commit",
                        )
                        .await?;
                        // This is a conditional edit of the submitted field, not a reset.
                        host::clear_input(a.revision);
                    } else if a.name == "stage-all" {
                        run(
                            &inbox,
                            "git",
                            vec!["add".into(), "--all".into(), "--".into(), ".".into()],
                            "Stage all",
                        )
                        .await?;
                    } else if let Some(path) = a.name.strip_prefix("stage:") {
                        run(
                            &inbox,
                            "git",
                            vec!["add".into(), "--".into(), path.into()],
                            "Stage file",
                        )
                        .await?;
                    } else if let Some(path) = a.name.strip_prefix("unstage:") {
                        run(
                            &inbox,
                            "git",
                            vec![
                                "restore".into(),
                                "--staged".into(),
                                "--".into(),
                                path.into(),
                            ],
                            "Unstage file",
                        )
                        .await?;
                    } else if a.name != "refresh" {
                        return Err("Unknown action".to_string());
                    }
                    let status = run(
                        &inbox,
                        "git",
                        vec![
                            "status".into(),
                            "--porcelain=v1".into(),
                            "-z".into(),
                            "--branch".into(),
                        ],
                        "Read Git status",
                    )
                    .await?;
                    data.borrow_mut().entry(root.clone()).or_default().status = status;
                    Ok(())
                }
                .await;
                #[cfg(feature = "runbook")]
                let result = async {
                    if a.name == "refresh" {
                        return Ok(());
                    }
                    if !["check", "fail", "flood", "slow"].contains(&a.name.as_str()) {
                        return Err("Unknown recipe".to_string());
                    }
                    let label = match a.name.as_str() {
                        "check" => "Check",
                        "fail" => "Failing build",
                        "slow" => "Slow check",
                        _ => "Output flood",
                    };
                    run(&inbox, "sh", vec!["./checks.sh".into(), a.name], label).await?;
                    Ok(())
                }
                .await;
                let mut repos = data.borrow_mut();
                let repo = repos.entry(root).or_default();
                repo.busy = false;
                repo.notice = match result {
                    Ok(()) => "Completed".into(),
                    Err(error) => error,
                };
            })
            .expect("local executor");
        self.pool.run_until_stalled();
    }

    fn render(&self, context: Context, jobs: Vec<Job>) -> Panel {
        let data = self.data.borrow();
        let repo = data.get(&context.root);
        let mut rows = Vec::new();
        #[cfg(feature = "git")]
        {
            if let Some(repo) = repo {
                let mut records = repo.status.split(|b| *b == 0).filter(|r| !r.is_empty());
                while let Some(record) = records.next() {
                    let text = String::from_utf8_lossy(record).into_owned();
                    if record.starts_with(b"##") {
                        rows.push(Row {
                            text,
                            detail: String::new(),
                            buttons: vec![],
                        });
                        continue;
                    }
                    if record.len() < 4 {
                        continue;
                    }
                    let path = String::from_utf8_lossy(&record[3..]).into_owned();
                    let renamed = [record[0], record[1]]
                        .iter()
                        .any(|c| *c == b'R' || *c == b'C');
                    let detail = if renamed {
                        records
                            .next()
                            .map(|old| format!("From {}", String::from_utf8_lossy(old)))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    // Lossy path rendering is safe only while that path cannot be submitted.
                    let valid = std::str::from_utf8(&record[3..]).is_ok() && !repo.busy;
                    let mut buttons = Vec::new();
                    if record[0] != b' ' && record[0] != b'?' {
                        buttons.push(button(format!("unstage:{path}"), "Unstage", valid));
                    }
                    if record[1] != b' ' {
                        buttons.push(button(format!("stage:{path}"), "Stage", valid));
                    }
                    rows.push(Row {
                        text,
                        detail,
                        buttons,
                    });
                }
            }
        }
        for job in jobs.into_iter().rev().take(12) {
            let mut buttons = vec![button(format!("log:{}", job.id), "Open live log", true)];
            if job.state == "running" {
                buttons.push(button(format!("cancel:{}", job.id), "Cancel", true));
            }
            rows.push(Row {
                text: format!("#{} · {} · {}", job.id, job.label, job.state),
                detail: job.tail,
                buttons,
            });
        }
        #[cfg(feature = "git")]
        let (title, input, buttons) = (
            "Source control · WASM",
            Some("Commit message".into()),
            vec![
                button("refresh", "Refresh", true),
                button("stage-all", "Stage all", repo.is_none_or(|r| !r.busy)),
                button("commit", "Commit", repo.is_none_or(|r| !r.busy)),
            ],
        );
        #[cfg(feature = "runbook")]
        let (title, input, buttons) = (
            "Runbook · WASM",
            None,
            vec![
                button("check", "Check", true),
                button("fail", "Failing build", true),
                button("slow", "Slow check", true),
                button("flood", "Output flood", true),
            ],
        );
        Panel {
            title: title.into(),
            subtitle: repo
                .map(|r| r.notice.clone())
                .unwrap_or_else(|| "Ready".into()),
            input,
            buttons,
            rows,
        }
    }
}

thread_local! { static MODEL: RefCell<Model> = RefCell::new(Model::default()); }
struct Component;
impl Guest for Component {
    fn dispatch(action: Action) {
        MODEL.with_borrow_mut(|m| m.dispatch(action));
    }
    fn completed(completion: Completion) {
        MODEL.with_borrow_mut(|m| {
            if let Some(tx) = m.inbox.borrow_mut().remove(&completion.operation) {
                let _ = tx.send(completion);
            }
            m.pool.run_until_stalled();
        });
    }
    fn render(context: Context, jobs: Vec<Job>) -> Panel {
        MODEL.with_borrow(|m| m.render(context, jobs))
    }
}
export!(Component);
