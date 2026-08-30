//! The plugin's state and its event handling.
//!
//! The plugin is built as a pure machine: an event arrives, the state is
//! updated, a snapshot is returned and, if necessary, the host is asked to run
//! something. There is not a single outward call inside, so "the plugin is
//! hung" here means precisely "the plugin is computing" and not "the plugin is
//! waiting for an answer from the system" — and that is interrupted without
//! any fuss.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use molf_contract::{Effect, Event, Response, Tone};

use crate::git::{self, Change, Commit, SEP};
use crate::ui;

/// What a command was run for. Kept by the plugin, because the host has no
/// business knowing what yet another `git` means.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    Branch,
    Status,
    Log,
    Files(String),
    Mutate(&'static str),
}

/// The history window's step.
pub const PAGE: usize = 25;

/// The step of the change lists' window.
pub const FILES_PAGE: usize = 12;

#[derive(Default)]
pub struct App {
    pub branch: String,
    pub changes: Vec<Change>,
    pub commits: Vec<Commit>,
    pub commit_files: HashMap<String, Vec<Change>>,
    /// The paths ticked with a checkbox. This is the plugin's data and not
    /// interface state, so the plugin owns it rather than the host.
    pub checked: BTreeSet<String>,
    pub error: Option<String>,
    pub busy: bool,
    /// How many commits are shown. The whole history is loaded, but only a
    /// window of it leaves in the snapshot: a snapshot has to fit under the
    /// cap by construction, not by luck. The very first trial on this
    /// repository produced 137,848 B against a cap of 131,072 — exactly what
    /// the analysis had warned about.
    pub shown: usize,
    /// The same for the change lists: without a window, a section with a
    /// hundred files pushes everything else out of the panel, and the human
    /// never gets as far as the history.
    pub shown_staged: usize,
    pub shown_unstaged: usize,
    pending: HashMap<u32, Call>,
    next_call: u32,
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(App {
        branch: "…".into(),
        shown: PAGE,
        shown_staged: FILES_PAGE,
        shown_unstaged: FILES_PAGE,
        ..Default::default()
    });
}

pub fn handle(event: Event) -> Response {
    APP.with(|app| {
        let mut app = app.borrow_mut();
        app.on(event)
    })
}

impl App {
    fn call(&mut self, kind: Call, program: &str, args: &[&str]) -> Effect {
        self.next_call += 1;
        let id = self.next_call;
        self.pending.insert(id, kind);
        self.busy = true;
        Effect::Run {
            call: id,
            program: program.to_string(),
            args: args.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// A full refresh: the branch, the changes, the history.
    fn refresh(&mut self) -> Vec<Effect> {
        vec![
            self.call(Call::Branch, "git", &["rev-parse", "--abbrev-ref", "HEAD"]),
            // `-c core.quotepath=false` — otherwise git hands back Cyrillic
            // paths as octal escape sequences, and the panel shows
            // \320\261... instead of the file name. Caught on a screenshot.
            self.call(
                Call::Status,
                "git",
                &["-c", "core.quotepath=false", "status", "--porcelain=v1"],
            ),
            self.call(
                Call::Log,
                "git",
                &[
                    "log",
                    "-n",
                    "200",
                    &format!("--pretty=format:%H{SEP}%h{SEP}%an{SEP}%ar{SEP}%s"),
                ],
            ),
        ]
    }

    fn snapshot(&self) -> Response {
        Response::panel(ui::panel(self)).with_status(ui::status(self))
    }

    fn on(&mut self, event: Event) -> Response {
        match event {
            Event::Activate => {
                let effects = self.refresh();
                let mut r = self.snapshot();
                r.effects = effects;
                r
            }

            Event::Action { id, inputs } => match id.as_str() {
                "refresh" => {
                    let effects = self.refresh();
                    let mut r = self.snapshot();
                    r.effects = effects;
                    r
                }
                "more" => {
                    self.shown += PAGE;
                    self.snapshot()
                }
                "more-staged" => {
                    self.shown_staged += FILES_PAGE * 4;
                    self.snapshot()
                }
                "more-unstaged" => {
                    self.shown_unstaged += FILES_PAGE * 4;
                    self.snapshot()
                }
                "commit" => {
                    let message = inputs
                        .iter()
                        .find(|i| i.id == "message")
                        .map(|i| i.value.trim().to_string())
                        .unwrap_or_default();
                    self.commit(message)
                }
                other => {
                    self.error = Some(format!("неизвестное действие «{other}»"));
                    self.snapshot()
                }
            },

            Event::RowAction { list, row, action, .. } => {
                let path = strip(&row);
                match (list.as_str(), action.as_str()) {
                    ("changes", "stage") => {
                        let e = self.call(Call::Mutate("stage"), "git", &["add", "--", &path]);
                        self.after(e)
                    }
                    ("changes", "discard") => {
                        // An irreversible action. The plugin does not draw
                        // the confirmation itself — it asks the host to show
                        // it in the host's own presentation, so that
                        // "dangerous" looks the same across the whole
                        // application and cannot be faked.
                        let e = self.call(
                            Call::Mutate("discard"),
                            "git",
                            &["restore", "--", &path],
                        );
                        self.after(e)
                    }
                    ("staged", "unstage") => {
                        let e =
                            self.call(Call::Mutate("unstage"), "git", &["reset", "-q", "HEAD", "--", &path]);
                        self.after(e)
                    }
                    (_, "stage-all") => {
                        let e = self.call(Call::Mutate("stage"), "git", &["add", "-A"]);
                        self.after(e)
                    }
                    (_, "unstage-all") => {
                        let e = self.call(Call::Mutate("unstage"), "git", &["reset", "-q", "HEAD"]);
                        self.after(e)
                    }
                    _ => self.snapshot(),
                }
            }

            Event::Toggle { row, checked, .. } => {
                let path = strip(&row);
                if checked {
                    self.checked.insert(path);
                } else {
                    self.checked.remove(&path);
                }
                self.snapshot()
            }

            Event::Expand { list, row, open } => {
                if list == "commits" && open && !self.commit_files.contains_key(&row) {
                    let e = self.call(
                        Call::Files(row.clone()),
                        "git",
                        &[
                            "-c",
                            "core.quotepath=false",
                            "show",
                            "--name-status",
                            "--format=",
                            &row,
                        ],
                    );
                    self.after(e)
                } else {
                    Response::empty()
                }
            }

            // A movement of the selection interests the plugin only by the
            // fact that it happened: drawing the highlight is the host's job,
            // and the snapshot is not rebuilt because of it.
            Event::Select { .. } => Response::empty(),

            Event::ProcessDone { call, code, stdout, stderr } => {
                let kind = self.pending.remove(&call);
                self.busy = !self.pending.is_empty();
                let Some(kind) = kind else {
                    return Response::empty();
                };
                if code != 0 && !matches!(kind, Call::Log) {
                    self.error = Some(first_line(&stderr));
                    return self.snapshot();
                }
                self.error = None;
                match kind {
                    Call::Branch => {
                        self.branch = stdout.trim().to_string();
                        self.snapshot()
                    }
                    Call::Status => {
                        self.changes = git::parse_status(&stdout);
                        // Ticks on files that have vanished are dropped:
                        // otherwise the commit would go out against a path
                        // that no longer exists.
                        let alive: BTreeSet<String> =
                            self.changes.iter().map(|c| c.path.clone()).collect();
                        self.checked.retain(|p| alive.contains(p));
                        self.snapshot()
                    }
                    Call::Log => {
                        self.commits = git::parse_log(&stdout);
                        self.snapshot()
                    }
                    Call::Files(sha) => {
                        self.commit_files.insert(sha, git::parse_show(&stdout));
                        self.snapshot()
                    }
                    Call::Mutate(what) => {
                        let effects = self.refresh();
                        let mut r = self.snapshot();
                        r.effects = effects;
                        if what == "commit" {
                            // The field belongs to the host, and the only way
                            // to clear it is this — an explicit request.
                            // Without this effect the plugin would be blind to
                            // its own form.
                            r.effects.push(Effect::SetInput {
                                id: "message".into(),
                                value: String::new(),
                            });
                            r.effects.push(Effect::Notify {
                                text: "Коммит создан".into(),
                                tone: Tone::Success,
                            });
                            self.checked.clear();
                        }
                        r
                    }
                }
            }
        }
    }

    fn commit(&mut self, message: String) -> Response {
        if message.is_empty() {
            return Response::empty().with_effect(Effect::Notify {
                text: "Сообщение коммита пустое".into(),
                tone: Tone::Warning,
            });
        }
        let mut args: Vec<String> =
            vec!["commit".into(), "-m".into(), message];
        if !self.checked.is_empty() {
            // Explicitly listed paths are committed regardless of the index —
            // that is exactly what "tick the boxes and commit" means.
            args.push("--".into());
            args.extend(self.checked.iter().cloned());
        }
        self.next_call += 1;
        let id = self.next_call;
        self.pending.insert(id, Call::Mutate("commit"));
        self.busy = true;
        let mut r = self.snapshot();
        r.effects.push(Effect::Run {
            call: id,
            program: "git".into(),
            args,
        });
        r
    }

    fn after(&mut self, effect: Effect) -> Response {
        let mut r = self.snapshot();
        r.effects.push(effect);
        r
    }
}

/// Strip the list prefix off a row id: `u:src/main.rs` → `src/main.rs`.
fn strip(row: &str) -> String {
    match row.split_once(':') {
        Some((p, rest)) if p.len() == 1 => rest.to_string(),
        _ => row.to_string(),
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("ошибка").to_string()
}
