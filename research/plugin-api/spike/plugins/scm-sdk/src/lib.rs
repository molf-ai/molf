//! The same Source Control panel, written against the SDK.
//!
//! Compare with `plugins/scm`: no arena, no indices, no assembling of the
//! answer — and the host calls read top to bottom, because they are calls.

use molf_sdk::{plugin, run, At, Event, Icon, Plugin, Space, Tone, Ui};

#[derive(Default)]
struct Scm {
    branch: String,
    changes: Vec<Change>,
    error: Option<String>,
}

struct Change {
    code: char,
    path: String,
}

impl Scm {
    /// One straight line of work: ask, wait, parse. No state machine, no
    /// "which call was this the answer to".
    fn reload(&mut self) {
        self.error = None;
        match run("git", &["rev-parse", "--abbrev-ref", "HEAD"]) {
            Ok(out) => self.branch = out.trim().to_string(),
            Err(e) => return self.error = Some(e),
        }
        // `core.quotepath=false` — otherwise git escapes non-ASCII paths and
        // the panel shows octal instead of file names.
        match run("git", &["-c", "core.quotepath=false", "status", "--porcelain=v1"]) {
            Ok(out) => {
                self.changes = out
                    .lines()
                    .filter(|line| line.len() > 3)
                    .map(|line| Change {
                        code: line.chars().next().unwrap_or(' '),
                        path: line[3..].to_string(),
                    })
                    .collect();
            }
            Err(e) => self.error = Some(e),
        }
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

impl Plugin for Scm {
    fn new() -> Self {
        Self::default()
    }

    fn on(&mut self, event: Event) {
        match event {
            // A synthetic panel of a known size, to time the border on a tree
            // comparable with the earlier measurements.
            Event::Action(ref a) if a.id.starts_with("stress:") => {
                let n: usize = a.id["stress:".len()..].parse().unwrap_or(100);
                self.branch = "stress".into();
                self.changes = (0..n)
                    .map(|i| Change { code: 'M', path: format!("crates/module/src/file_{i}.rs") })
                    .collect();
            }
            Event::Activate | Event::Action(_) => self.reload(),
            Event::Select(row) => molf_sdk::notify(&format!("selected {row}"), Tone::Dim),
            // This plugin is the small one: rows here have no actions,
            // checkboxes or expansion, so there is nothing to do.
            Event::RowAction(_) | Event::Toggle(_) | Event::Expand(_) => {}
        }
    }

    fn view(&self, ui: &mut Ui) -> At {
        let branch = ui.toned(&self.branch, Tone::Accent);
        let refresh = ui.icon_button("refresh", Icon::Refresh);
        let header = ui.line(Space::Xs, [branch, refresh]);

        let mut rows = vec![header];
        if let Some(err) = &self.error {
            rows.push(ui.toned(err, Tone::Danger));
        }
        for change in &self.changes {
            let mark = ui.glyph(Icon::Dot, tone_of(change.code));
            let name = ui.text(&change.path);
            let line = ui.line(Space::Xs, [mark, name]);
            let row = ui.row(format!("f:{}", change.path), [line]);
            rows.push(row);
        }
        ui.column(Space::None, rows)
    }
}

plugin!(Scm);
