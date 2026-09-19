//! The scenario's journal (TS8: "every scenario writes screenshots and a
//! journal into OUT") and the tally it ends with.
//!
//! A failed step is written down and the scenario goes on. That is the point
//! of the rewrite from `set -e` scripts: the screenshot after the broken step
//! is usually what explains it, and a script that stops there never takes it.

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

pub struct Journal {
    path: PathBuf,
    file: Option<File>,
    started: Instant,
    steps: Vec<Step>,
}

struct Step {
    label: String,
    /// `None` for a step that passed.
    failure: Option<String>,
}

impl Journal {
    pub fn open(path: PathBuf) -> Journal {
        // A journal that cannot be written still prints: losing the file must
        // not lose the run.
        let file = File::create(&path).map_err(|error| eprintln!("journal {}: {error}", path.display())).ok();
        Journal { path, file, started: Instant::now(), steps: Vec::new() }
    }

    fn line(&mut self, text: &str) {
        let stamped = format!("[{:7.2}s] {text}", self.started.elapsed().as_secs_f64());
        println!("{stamped}");
        if let Some(file) = &mut self.file {
            let _ = writeln!(file, "{stamped}");
        }
    }

    /// Something worth reading later that is neither a pass nor a failure.
    pub fn note(&mut self, text: &str) {
        self.line(&format!("      {text}"));
    }

    /// Output of a helper, indented under the step that produced it. Capped:
    /// a program that floods its stdout must not bury the steps.
    pub fn quote(&mut self, title: &str, text: &str) {
        const SHOWN: usize = 30;
        for line in text.lines().take(SHOWN) {
            self.line(&format!("      {title} | {line}"));
        }
        let hidden = text.lines().count().saturating_sub(SHOWN);
        if hidden > 0 {
            self.line(&format!("      {title} | … and {hidden} more lines"));
        }
    }

    pub fn step(&mut self, label: &str, outcome: Result<(), String>) -> bool {
        let passed = outcome.is_ok();
        match &outcome {
            Ok(()) => self.line(&format!("ok    {label}")),
            Err(reason) => self.line(&format!("FAIL  {label}: {reason}")),
        }
        self.steps.push(Step { label: label.to_string(), failure: outcome.err() });
        passed
    }

    pub fn failed(&self) -> usize {
        self.steps.iter().filter(|step| step.failure.is_some()).count()
    }

    /// The closing tally: how many steps, which ones failed, where to look.
    pub fn summary(&mut self, scenario: &str, screenshots: u32, out: &Path) {
        let failed = self.failed();
        let total = self.steps.len();
        self.line(&format!("scenario {scenario}: {} of {total} steps passed, {failed} failed", total - failed));
        let failures: Vec<String> = self
            .steps
            .iter()
            .filter_map(|step| step.failure.as_ref().map(|reason| format!("  failed: {} — {reason}", step.label)))
            .collect();
        for failure in failures {
            self.line(&failure);
        }
        let path = self.path.display().to_string();
        self.line(&format!("journal: {path}"));
        self.line(&format!("screenshots: {screenshots} in {}", out.display()));
    }
}
