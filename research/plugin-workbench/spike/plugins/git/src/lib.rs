//! Source Control for molf — the full panel, on the component contract.
//!
//! Same job as the plugin in `../plugin-contract`, written against the new
//! standard. The difference worth reading for: every conversation with git is a
//! straight line, because host functions are ordinary calls. There is no state
//! machine, no map of "which answer belongs to which request", and no assembling
//! of the reply — the SDK asks for the panel after the event is handled.

mod git;

use std::collections::BTreeSet;

use molf_sdk::{
    input_value, notify, plugin, run, set_input, At, Event, Icon, Plugin, RowSpec, SectionSpec,
    Space, StatusItem, TextRole, Tone, Ui,
};

use git::{Change, Commit, SEP};

/// How much history is shown at once, and by how much "show more" grows it.
const PAGE: usize = 25;
/// The same for the change lists: a hundred files must not push the history
/// off the panel.
const FILES_PAGE: usize = 12;

#[derive(Default)]
struct Scm {
    branch: String,
    changes: Vec<Change>,
    commits: Vec<Commit>,
    /// Files of an expanded commit, fetched the first time it is opened.
    commit_files: Vec<(String, Vec<Change>)>,
    open_commits: BTreeSet<String>,
    /// Paths ticked with a checkbox. Plugin data, not interface state — so the
    /// plugin owns it rather than the host.
    checked: BTreeSet<String>,
    shown_commits: usize,
    shown_staged: usize,
    shown_unstaged: usize,
    error: Option<String>,
}

impl Scm {
    fn refresh(&mut self) {
        self.error = None;

        match run("git", &["rev-parse", "--abbrev-ref", "HEAD"]) {
            Ok(out) => self.branch = out.trim().to_string(),
            Err(e) => {
                self.error = Some(e);
                return;
            }
        }

        // `-c core.quotepath=false` — otherwise git hands back non-ASCII paths
        // as octal escapes and the panel shows \320\261… instead of names.
        match run("git", &["-c", "core.quotepath=false", "status", "--porcelain=v1"]) {
            Ok(out) => {
                self.changes = git::parse_status(&out);
                // Ticks on files that vanished are dropped: otherwise a commit
                // would go out against a path that no longer exists.
                let alive: BTreeSet<String> =
                    self.changes.iter().map(|c| c.path.clone()).collect();
                self.checked.retain(|p| alive.contains(p));
            }
            Err(e) => self.error = Some(e),
        }

        let format = format!("--pretty=format:%H{SEP}%h{SEP}%an{SEP}%ar{SEP}%s");
        match run("git", &["log", "-n", "200", &format]) {
            Ok(out) => self.commits = git::parse_log(&out),
            // An empty repository has no HEAD to log, and that is not an error
            // worth showing.
            Err(_) => self.commits.clear(),
        }
    }

    fn mutate(&mut self, args: &[&str], done: &str) {
        match run("git", args) {
            Ok(_) => {
                self.refresh();
                if !done.is_empty() {
                    notify(done, Tone::Success);
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn commit(&mut self, message: String) {
        if message.is_empty() {
            notify("Commit message is empty", Tone::Warning);
            return;
        }
        let mut args: Vec<String> = vec!["commit".into(), "-m".into(), message];
        if !self.checked.is_empty() {
            // Explicitly listed paths are committed regardless of the index —
            // that is what "tick the boxes and commit" means.
            args.push("--".into());
            args.extend(self.checked.iter().cloned());
        }
        let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
        match run("git", &borrowed) {
            Ok(_) => {
                self.checked.clear();
                // The field belongs to the host, and this is the only way to
                // clear it.
                set_input("message", "");
                self.refresh();
                notify("Commit created", Tone::Success);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Load the files of a commit the first time it is opened.
    fn open_commit(&mut self, sha: String) {
        if self.commit_files.iter().any(|(s, _)| *s == sha) {
            return;
        }
        match run(
            "git",
            &["-c", "core.quotepath=false", "show", "--name-status", "--format=", &sha],
        ) {
            Ok(out) => self.commit_files.push((sha, git::parse_show(&out))),
            Err(e) => self.error = Some(e),
        }
    }

    fn files_of(&self, sha: &str) -> &[Change] {
        self.commit_files
            .iter()
            .find(|(s, _)| s == sha)
            .map(|(_, f)| f.as_slice())
            .unwrap_or(&[])
    }

    fn staged(&self) -> Vec<&Change> {
        self.changes.iter().filter(|c| c.staged).collect()
    }

    fn unstaged(&self) -> Vec<&Change> {
        self.changes.iter().filter(|c| !c.staged).collect()
    }
}

fn tone_of(code: char) -> Tone {
    match code {
        'A' | '?' => Tone::Success,
        'D' => Tone::Danger,
        'U' => Tone::Warning,
        _ => Tone::Accent,
    }
}

fn icon_of(code: char) -> Icon {
    match code {
        'A' | '?' => Icon::Plus,
        'D' => Icon::Trash,
        'U' => Icon::Alert,
        _ => Icon::Dot,
    }
}

/// A file line: the name readable, the directory dimmed, the state on the
/// right — the shape everyone knows from Source Control panels.
fn file_line(ui: &mut Ui, change: &Change) -> At {
    let (dir, name) = match change.path.rfind('/') {
        Some(i) => (&change.path[..=i], &change.path[i + 1..]),
        None => ("", change.path.as_str()),
    };
    let mark = ui.glyph(icon_of(change.code), tone_of(change.code));
    let title = ui.text(name);
    let path = ui.caption(dir);
    let state = ui.styled_text(change.label(), TextRole::Caption, tone_of(change.code));
    let right = ui.spread(Space::Xs, [path, state]);
    ui.line(Space::Xs, [mark, title, right])
}

/// The "show more" button, shown when the list did not fit its window. The
/// window is not decoration: a snapshot has to fit under the message cap by
/// construction, and the first trial without one produced 137 848 B against a
/// cap of 131 072.
fn more(ui: &mut Ui, id: &str, total: usize, shown: usize) -> Option<At> {
    if total <= shown {
        return None;
    }
    Some(ui.button(id, format!("More: {} of {}", total - shown, total)))
}

impl Plugin for Scm {
    fn new() -> Self {
        Self {
            branch: "…".into(),
            shown_commits: PAGE,
            shown_staged: FILES_PAGE,
            shown_unstaged: FILES_PAGE,
            ..Default::default()
        }
    }

    fn on(&mut self, event: Event) {
        match event {
            Event::Activate => self.refresh(),

            Event::Action(a) => match a.id.as_str() {
                "refresh" => self.refresh(),
                "commit" => {
                    let message = input_value(&a.inputs, "message");
                    self.commit(message);
                }
                "more-commits" => self.shown_commits += PAGE,
                "more-staged" => self.shown_staged += FILES_PAGE * 4,
                "more-unstaged" => self.shown_unstaged += FILES_PAGE * 4,
                other => self.error = Some(format!("unknown action \"{other}\"")),
            },

            Event::RowAction(r) => {
                let path = strip(&r.row);
                match r.action.as_str() {
                    "stage" => self.mutate(&["add", "--", &path], ""),
                    "unstage" => self.mutate(&["reset", "-q", "HEAD", "--", &path], ""),
                    // An irreversible action. The plugin does not draw the
                    // confirmation itself — that is the host's presentation, so
                    // "dangerous" looks the same everywhere and cannot be faked.
                    "discard" => self.mutate(&["restore", "--", &path], "Changes discarded"),
                    "stage-all" => self.mutate(&["add", "-A"], ""),
                    "unstage-all" => self.mutate(&["reset", "-q", "HEAD"], ""),
                    other => self.error = Some(format!("unknown row action \"{other}\"")),
                }
            }

            Event::Toggle(t) => {
                let path = strip(&t.row);
                if t.checked {
                    self.checked.insert(path);
                } else {
                    self.checked.remove(&path);
                }
            }

            Event::Expand(e) => {
                // The list id comes from the section the row lives in — the
                // host addresses rows by where they are, and the plugin named
                // that section itself.
                if e.list_id == "g-history" {
                    if e.open {
                        self.open_commit(e.row.clone());
                        self.open_commits.insert(e.row);
                    } else {
                        self.open_commits.remove(&e.row);
                    }
                }
            }

            // A moved selection interests the plugin only by the fact that it
            // happened: drawing the highlight is the host's job.
            Event::Select(_) => {}
        }
    }

    fn view(&self, ui: &mut Ui) -> At {
        let mut sections = Vec::new();

        // Header: branch and refresh.
        let icon = ui.glyph(Icon::Branch, Tone::Accent);
        let name = ui.toned(&self.branch, Tone::Accent);
        let refresh = ui.icon_button("refresh", Icon::Refresh);
        let right = ui.spread(Space::Xs, [refresh]);
        sections.push(ui.header(Space::Xs, [icon, name, right]));

        if let Some(err) = &self.error {
            let mark = ui.glyph(Icon::Alert, Tone::Danger);
            let text = ui.toned(err, Tone::Danger);
            sections.push(ui.line(Space::Xs, [mark, text]));
        }

        // Commit box.
        let field = ui.field("message", "Message");
        let button = ui.button("commit", "Commit");
        sections.push(ui.column(Space::Xs, [field, button]));

        // Staged.
        let staged = self.staged();
        if !staged.is_empty() {
            let rows = self.file_rows(ui, &staged, "staged", self.shown_staged, "unstage");
            let spec = SectionSpec::new("g-staged", "Staged")
                .badge(staged.len())
                .action("unstage-all", Icon::Minus, "Unstage everything");
            let section = ui.section(spec, rows);
            sections.push(section);
        }

        // Working tree.
        let unstaged = self.unstaged();
        if !unstaged.is_empty() {
            let rows = self.file_rows(ui, &unstaged, "changes", self.shown_unstaged, "stage");
            let spec = SectionSpec::new("g-changes", "Changes")
                .badge(unstaged.len())
                .action("stage-all", Icon::Plus, "Stage everything");
            let section = ui.section(spec, rows);
            sections.push(section);
        }

        // History, with a commit's files under it when it is open.
        if !self.commits.is_empty() {
            let mut rows = Vec::new();
            for commit in self.commits.iter().take(self.shown_commits) {
                let open = self.open_commits.contains(&commit.sha);
                let subject_icon = ui.glyph(Icon::Commit, Tone::Dim);
                let subject = ui.text(&commit.subject);
                let head = ui.line(Space::Xs, [subject_icon, subject]);

                let short = ui.mono(&commit.short);
                let author = ui.caption(&commit.author);
                let when = ui.caption(&commit.when);
                let meta = ui.line(Space::Xs, [short, author, when]);

                let mut kids = vec![ui.column(Space::Hair, [head, meta])];
                if open {
                    for file in self.files_of(&commit.sha) {
                        // A file of a commit is a row of its own, not part of
                        // the commit's content: it wants its own id, its own
                        // selection and, later, its own actions.
                        let line = file_line(ui, file);
                        let id = format!("c:{}:{}", commit.short, file.path);
                        kids.push(ui.row(id, [line]));
                    }
                }
                rows.push(ui.row_full(RowSpec::new(&commit.sha).expandable(open), kids));
            }
            if let Some(button) = more(ui, "more-commits", self.commits.len(), self.shown_commits) {
                rows.push(button);
            }
            let spec = SectionSpec::new("g-history", "History").badge(self.commits.len());
            let section = ui.section(spec, rows);
            sections.push(section);
        }

        ui.column(Space::None, sections)
    }

    fn status(&self) -> Option<StatusItem> {
        Some(StatusItem {
            text: format!("{}  ±{}", self.branch, self.changes.len()),
            glyph: Some(Icon::Branch),
            tone: if self.error.is_some() { Tone::Danger } else { Tone::Normal },
            action: Some("refresh".into()),
        })
    }
}

impl Scm {
    /// Rows of one change list: a checkbox, the file line, and the actions that
    /// make sense for this side of the index.
    fn file_rows(
        &self,
        ui: &mut Ui,
        changes: &[&Change],
        list: &str,
        shown: usize,
        primary: &str,
    ) -> Vec<At> {
        let mut rows = Vec::new();
        for change in changes.iter().take(shown) {
            let line = file_line(ui, change);
            let prefix = if change.staged { 's' } else { 'u' };
            let mut spec = RowSpec::new(format!("{prefix}:{}", change.path))
                .checkbox(self.checked.contains(&change.path));
            spec = match primary {
                "stage" => spec
                    .action("stage", Icon::Plus, "Stage")
                    .action("discard", Icon::Undo, "Discard changes"),
                _ => spec.action("unstage", Icon::Minus, "Unstage"),
            };
            rows.push(ui.row_full(spec, [line]));
        }
        let id = format!("more-{list}");
        if let Some(button) = more(ui, &id, changes.len(), shown) {
            rows.push(button);
        }
        rows
    }
}

/// Strip the list prefix off a row id: `u:src/main.rs` → `src/main.rs`.
fn strip(row: &str) -> String {
    match row.split_once(':') {
        Some((p, rest)) if p.len() == 1 => rest.to_string(),
        _ => row.to_string(),
    }
}

plugin!(Scm);
