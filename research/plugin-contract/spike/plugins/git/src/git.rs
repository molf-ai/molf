//! Parsing git output. Exactly what the plugin exists for — and not a line
//! about the interface.

/// A file among the changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// The status letter: `M`, `A`, `D`, `R`, `?`.
    pub code: char,
    pub staged: bool,
}

impl Change {
    /// What to call this to a human.
    pub fn label(&self) -> &'static str {
        match self.code {
            'M' => "изменён",
            'A' => "добавлен",
            'D' => "удалён",
            'R' => "переименован",
            'C' => "скопирован",
            'U' => "конфликт",
            '?' => "новый",
            _ => "изменён",
        }
    }
}

/// A commit from the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub short: String,
    pub author: String,
    pub when: String,
    pub subject: String,
}

/// Parse `git status --porcelain=v1`.
///
/// Two columns: the first is what is in the index, the second is what is in
/// the working tree. One and the same file can land in both lists, and that is
/// not a glitch in the output but an everyday situation: some of the edits
/// have been staged, some have not.
pub fn parse_status(out: &str) -> Vec<Change> {
    let mut changes = Vec::new();
    for line in out.lines() {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let path = line[3..].to_string();

        if x == '?' && y == '?' {
            changes.push(Change { path, code: '?', staged: false });
            continue;
        }
        if x != ' ' && x != '?' {
            changes.push(Change { path: path.clone(), code: x, staged: true });
        }
        if y != ' ' && y != '?' {
            changes.push(Change { path, code: y, staged: false });
        }
    }
    changes
}

/// The field separator in `git log` output. A character that never occurs in
/// a commit subject; a tab and a vertical bar do occur.
pub const SEP: &str = "\u{1f}";

/// Parse `git log --pretty=format:%H<SEP>%h<SEP>%an<SEP>%ar<SEP>%s`.
pub fn parse_log(out: &str) -> Vec<Commit> {
    out.lines()
        .filter_map(|line| {
            let mut it = line.split(SEP);
            Some(Commit {
                sha: it.next()?.to_string(),
                short: it.next()?.to_string(),
                author: it.next()?.to_string(),
                when: it.next()?.to_string(),
                subject: it.next().unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// Parse `git show --name-status --format=`.
pub fn parse_show(out: &str) -> Vec<Change> {
    out.lines()
        .filter_map(|line| {
            let mut it = line.split('\t');
            let code = it.next()?.chars().next()?;
            // A rename has two paths — we take the one it was renamed to.
            let path = it.last()?.to_string();
            if path.is_empty() {
                return None;
            }
            Some(Change { path, code, staged: true })
        })
        .collect()
}
