//! What git prints, read: `status --porcelain=v2 -z`, `diff --numstat -z`,
//! `push --porcelain`. Pure, so every shape git can print is a test.

use std::collections::HashMap;

use molf_proto::{GitChange, GitFile, MAX_STATUS_FILES};

/// `git status --porcelain=v2 --branch -z`, read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Porcelain {
    /// `None`: `(initial)`, a repository with no commit yet.
    pub oid: Option<String>,
    /// `None`: `(detached)`.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<GitFile>,
    pub truncated: bool,
}

/// One letter of `XY`; `.` is no change.
fn change(letter: u8) -> Option<GitChange> {
    Some(match letter {
        b'M' => GitChange::Modified,
        b'A' => GitChange::Added,
        b'D' => GitChange::Deleted,
        b'R' => GitChange::Renamed,
        b'C' => GitChange::Copied,
        b'T' => GitChange::TypeChanged,
        b'U' => GitChange::Conflicted,
        _ => return None,
    })
}

fn xy(field: &str) -> (Option<GitChange>, Option<GitChange>) {
    let bytes = field.as_bytes();
    (bytes.first().copied().and_then(change), bytes.get(1).copied().and_then(change))
}

/// Records are NUL-ended; a rename's record is followed by one more, the
/// path it came from. Paths are bytes to git: read lossily, they are shown,
/// and passed back to git only as they were read.
pub fn porcelain(output: &[u8]) -> Porcelain {
    let mut parsed = Porcelain::default();
    let mut records = output.split(|b| *b == 0).map(String::from_utf8_lossy);
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        if let Some(header) = record.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" => parsed.oid = (value != "(initial)").then(|| value.to_string()),
                "branch.head" => parsed.branch = (value != "(detached)").then(|| value.to_string()),
                "branch.upstream" => parsed.upstream = Some(value.to_string()),
                "branch.ab" => {
                    for part in value.split(' ') {
                        if let Some(n) = part.strip_prefix('+') {
                            parsed.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            parsed.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let file = match record.as_bytes()[0] {
            // `1 XY sub mH mI mW hH hI path`
            b'1' => record.splitn(9, ' ').nth(8).map(|path| {
                let (staged, unstaged) = xy(record.split(' ').nth(1).unwrap_or(""));
                GitFile { path: path.to_string(), staged, unstaged, ..GitFile::default() }
            }),
            // `2 XY sub mH mI mW hH hI Xscore path`, then the old path.
            b'2' => record.splitn(10, ' ').nth(9).map(|path| {
                let (staged, unstaged) = xy(record.split(' ').nth(1).unwrap_or(""));
                let from = records.next().map(|from| from.into_owned());
                GitFile { path: path.to_string(), from, staged, unstaged, ..GitFile::default() }
            }),
            // `u XY sub m1 m2 m3 mW h1 h2 h3 path`: whatever the letters,
            // it is a conflict to resolve.
            b'u' => record.splitn(11, ' ').nth(10).map(|path| GitFile {
                path: path.to_string(),
                staged: Some(GitChange::Conflicted),
                unstaged: Some(GitChange::Conflicted),
                ..GitFile::default()
            }),
            b'?' => record.get(2..).map(|path| GitFile {
                path: path.to_string(),
                unstaged: Some(GitChange::Untracked),
                ..GitFile::default()
            }),
            // `!` (ignored) is never asked for; anything else is a git newer
            // than this reader, and skipped rather than misread.
            _ => None,
        };
        if let Some(file) = file {
            if parsed.files.len() == MAX_STATUS_FILES {
                parsed.truncated = true;
            } else {
                parsed.files.push(file);
            }
        }
    }
    parsed
}

/// `git diff --numstat -z`: lines added and removed by path; `None` for a
/// binary file, which numstat gives as `-`. A rename's record is `a\tr\t`
/// followed by the old and the new path, each NUL-ended.
pub fn numstat(output: &[u8]) -> HashMap<String, Option<(u32, u32)>> {
    let mut counts = HashMap::new();
    let mut records = output.split(|b| *b == 0).map(String::from_utf8_lossy);
    while let Some(record) = records.next() {
        let mut fields = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let lines = added.parse().ok().zip(removed.parse().ok());
        let path = if path.is_empty() {
            // The rename's two paths follow; the new one names the file.
            let _from = records.next();
            match records.next() {
                Some(to) => to.into_owned(),
                None => break,
            }
        } else {
            path.to_string()
        };
        counts.insert(path, lines);
    }
    counts
}

/// What `git push --porcelain` said of the refs it pushed: the first one
/// the remote turned away, with its reason.
pub fn push_rejection(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let rest = line.strip_prefix('!')?;
        let mut fields = rest.trim_start().splitn(3, '\t');
        let _flag = fields.next();
        let refs = fields.next().unwrap_or("").trim();
        let summary = fields.next().unwrap_or("").trim();
        Some(if summary.is_empty() { refs.to_string() } else { summary.to_string() })
    })
}

/// Lines in a text file; `None` for one git would call binary — a NUL in
/// its first 8000 bytes, git's own test.
pub fn count_lines(bytes: &[u8]) -> Option<u32> {
    if bytes[..bytes.len().min(8000)].contains(&0) {
        return None;
    }
    let newlines = bytes.iter().filter(|b| **b == b'\n').count();
    let unterminated = !bytes.is_empty() && !bytes.ends_with(b"\n");
    Some((newlines + usize::from(unterminated)) as u32)
}

/// A URL with a user and a password in it is a credential (a token in an
/// `https://` remote): blanked before anything git said leaves the host.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail.find(|c: char| c.is_whitespace() || c == '/' || c == '\'' || c == '"').unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(user) => {
                out.push_str("***");
                rest = &tail[user..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// The last `max` bytes of what a program said, from a line's start, with
/// credentials blanked: the end is where it says why.
pub fn tail(text: &str, max: usize) -> String {
    let text = text.trim();
    let start = text.len().saturating_sub(max);
    let start = (start..=text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(text.len());
    let cut = &text[start..];
    let cut = if start > 0 { cut.split_once('\n').map_or(cut, |(_, rest)| rest) } else { cut };
    redact(cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(records: &[&str]) -> Vec<u8> {
        records.iter().flat_map(|r| r.bytes().chain([0])).collect()
    }

    #[test]
    fn every_kind_of_record_is_read() {
        let output = z(&[
            "# branch.oid 2f16cd1a96555939abdf94946d3fa1d64804c986",
            "# branch.head feature/x",
            "# branch.upstream origin/feature/x",
            "# branch.ab +2 -1",
            "1 .M N... 100644 100644 100644 6178079 6178079 src/with space.rs",
            "1 A. N... 000000 100644 100644 0000000 6178079 new.rs",
            "2 R. N... 100644 100644 100644 6178079 6178079 R100 renamed.rs",
            "old name.rs",
            "u UU N... 100644 100644 100644 100644 a b c conflict.rs",
            "? untracked/file.txt",
        ]);
        let parsed = porcelain(&output);
        assert_eq!(parsed.oid.as_deref(), Some("2f16cd1a96555939abdf94946d3fa1d64804c986"));
        assert_eq!(parsed.branch.as_deref(), Some("feature/x"));
        assert_eq!(parsed.upstream.as_deref(), Some("origin/feature/x"));
        assert_eq!((parsed.ahead, parsed.behind), (2, 1));
        let summary: Vec<_> =
            parsed.files.iter().map(|f| (f.path.as_str(), f.from.as_deref(), f.staged, f.unstaged)).collect();
        use GitChange::*;
        assert_eq!(
            summary,
            vec![
                ("src/with space.rs", None, None, Some(Modified)),
                ("new.rs", None, Some(Added), None),
                ("renamed.rs", Some("old name.rs"), Some(Renamed), None),
                ("conflict.rs", None, Some(Conflicted), Some(Conflicted)),
                ("untracked/file.txt", None, None, Some(Untracked)),
            ]
        );
        assert!(!parsed.truncated);
    }

    #[test]
    fn a_new_repository_and_a_detached_head_have_no_names() {
        let parsed = porcelain(&z(&["# branch.oid (initial)", "# branch.head main"]));
        assert_eq!((parsed.oid, parsed.branch.as_deref()), (None, Some("main")));
        let parsed = porcelain(&z(&["# branch.oid 2f16cd1", "# branch.head (detached)"]));
        assert_eq!(parsed.branch, None);
        assert_eq!((parsed.ahead, parsed.behind, parsed.upstream), (0, 0, None));
    }

    #[test]
    fn a_list_past_the_cap_says_so() {
        let records: Vec<String> = (0..MAX_STATUS_FILES + 5).map(|i| format!("? f{i}")).collect();
        let parsed = porcelain(&z(&records.iter().map(String::as_str).collect::<Vec<_>>()));
        assert_eq!(parsed.files.len(), MAX_STATUS_FILES);
        assert!(parsed.truncated);
    }

    #[test]
    fn numstat_reads_text_binary_and_renames() {
        let counts = numstat(&z(&["3\t1\tsrc/a.rs", "-\t-\tlogo.png", "5\t0\t", "old.rs", "new.rs"]));
        assert_eq!(counts["src/a.rs"], Some((3, 1)));
        assert_eq!(counts["logo.png"], None);
        assert_eq!(counts["new.rs"], Some((5, 0)));
        assert!(!counts.contains_key("old.rs"));
    }

    #[test]
    fn a_rejected_push_says_why() {
        let stdout = "To github.com:o/r.git\n!\trefs/heads/x:refs/heads/x\t[rejected] (fetch first)\nDone\n";
        assert_eq!(push_rejection(stdout).as_deref(), Some("[rejected] (fetch first)"));
        assert_eq!(push_rejection("To r\n*\trefs/heads/x:refs/heads/x\t[new branch]\nDone\n"), None);
    }

    #[test]
    fn lines_are_counted_as_git_counts_them() {
        assert_eq!(count_lines(b""), Some(0));
        assert_eq!(count_lines(b"a\nb\n"), Some(2));
        assert_eq!(count_lines(b"a\nb"), Some(2));
        assert_eq!(count_lines(b"\x89PNG\r\n\x1a\n\0\0"), None);
    }

    #[test]
    fn credentials_in_urls_are_blanked() {
        assert_eq!(
            redact("fatal: unable to access 'https://user:ghp_secret@github.com/o/r.git/': 403"),
            "fatal: unable to access 'https://***@github.com/o/r.git/': 403"
        );
        assert_eq!(redact("see https://github.com/o/r/pull/3"), "see https://github.com/o/r/pull/3");
        assert_eq!(redact("ssh://git@host:22/x and https://a:b@c/d"), "ssh://***@host:22/x and https://***@c/d");
    }

    #[test]
    fn the_tail_starts_at_a_line() {
        assert_eq!(tail("one\ntwo\nthree\n", 8), "three");
        assert_eq!(tail("short", 100), "short");
    }
}
