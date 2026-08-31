//! Parsing git's output. Not a line about the interface here, so all of it is
//! testable with ordinary tests.

/// A separator that cannot occur in a commit subject.
pub const SEP: &str = "\u{1f}";

#[derive(Clone)]
pub struct Change {
    pub code: char,
    pub path: String,
    pub staged: bool,
}

impl Change {
    /// What the letter means, spelled out for the human.
    pub fn label(&self) -> &'static str {
        match self.code {
            'A' => "added",
            'M' => "modified",
            'D' => "deleted",
            'R' => "renamed",
            'C' => "copied",
            'U' => "conflict",
            '?' => "untracked",
            _ => "changed",
        }
    }
}

#[derive(Clone)]
pub struct Commit {
    pub sha: String,
    pub short: String,
    pub author: String,
    pub when: String,
    pub subject: String,
}

/// `git status --porcelain=v1`: two columns, index and working tree. The same
/// file can be in both — some edits staged, some not — and two entries is the
/// right answer, not a duplicate.
pub fn parse_status(out: &str) -> Vec<Change> {
    let mut changes = Vec::new();
    for line in out.lines() {
        if line.len() < 4 {
            continue;
        }
        let index = line.as_bytes()[0] as char;
        let tree = line.as_bytes()[1] as char;
        let path = line[3..].to_string();
        if index == '?' {
            changes.push(Change { code: '?', path, staged: false });
            continue;
        }
        if index != ' ' {
            changes.push(Change { code: index, path: path.clone(), staged: true });
        }
        if tree != ' ' {
            changes.push(Change { code: tree, path, staged: false });
        }
    }
    changes
}

pub fn parse_log(out: &str) -> Vec<Commit> {
    out.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(5, SEP);
            Some(Commit {
                sha: parts.next()?.to_string(),
                short: parts.next()?.to_string(),
                author: parts.next()?.to_string(),
                when: parts.next()?.to_string(),
                subject: parts.next()?.to_string(),
            })
        })
        .collect()
}

/// `git show --name-status`: a rename gives two paths, and the destination is
/// the one worth showing.
pub fn parse_show(out: &str) -> Vec<Change> {
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let code = parts.next()?.chars().next()?;
            let first = parts.next()?;
            let path = parts.next().unwrap_or(first);
            Some(Change { code, path: path.to_string(), staged: true })
        })
        .collect()
}
