//! A unified diff as the panel draws it (D300): one row per line, each
//! with what it is and its numbers on either side. Pure: the shapes git
//! prints are tests, not screenshots.

/// What a row of the diff is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Added,
    Removed,
    Context,
    /// `@@ -1,4 +1,5 @@`, with the section git names after it.
    Hunk,
    /// What git says of the file rather than of its lines: a mode, a
    /// rename, "Binary files differ", "No newline at end of file".
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    /// The line's number before and after; `None` on the side it is not on.
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// Without its `+`, `-` or space; tabs as spaces, so columns hold in
    /// any font's idea of a tab.
    pub text: String,
}

/// Spaces a tab stands for.
const TAB: usize = 4;

fn untab(text: &str) -> String {
    if !text.contains('\t') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut column = 0;
    for c in text.chars() {
        if c == '\t' {
            let pad = TAB - column % TAB;
            out.extend(std::iter::repeat_n(' ', pad));
            column += pad;
        } else {
            out.push(c);
            column += 1;
        }
    }
    out
}

/// `@@ -12,7 +12,8 @@ fn name`: where the old and the new side start.
fn hunk_start(header: &str) -> Option<(u32, u32)> {
    let rest = header.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(' ')?;
    let new = rest.strip_prefix('+')?.split(' ').next()?;
    let start = |range: &str| range.split(',').next()?.parse().ok();
    Some((start(old)?, start(new)?))
}

/// Header lines the panel says otherwise (the file's name is above the
/// diff) or not at all.
fn hidden(line: &str) -> bool {
    ["diff --git ", "diff --cc ", "index ", "--- ", "+++ "].iter().any(|prefix| line.starts_with(prefix))
}

pub fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    // Inside a hunk: the next numbers on either side.
    let mut at: Option<(u32, u32)> = None;
    for raw in text.lines() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if raw.starts_with("diff --git ") || raw.starts_with("diff --cc ") {
            at = None;
            continue;
        }
        if raw.starts_with("@@") {
            at = hunk_start(raw);
            lines.push(Line { kind: Kind::Hunk, old: None, new: None, text: raw.to_string() });
            continue;
        }
        let Some((old, new)) = at.as_mut() else {
            if !hidden(raw) && !raw.is_empty() {
                lines.push(Line { kind: Kind::Meta, old: None, new: None, text: raw.to_string() });
            }
            continue;
        };
        let (kind, body) = match raw.as_bytes().first() {
            Some(b'+') => (Kind::Added, &raw[1..]),
            Some(b'-') => (Kind::Removed, &raw[1..]),
            Some(b' ') => (Kind::Context, &raw[1..]),
            // A context line whose space an editor trimmed.
            None => (Kind::Context, ""),
            // `\ No newline at end of file`.
            Some(b'\\') => {
                lines.push(Line { kind: Kind::Meta, old: None, new: None, text: raw.to_string() });
                continue;
            }
            // Not a line of a hunk: the hunk is over.
            Some(_) => {
                at = None;
                if !hidden(raw) {
                    lines.push(Line { kind: Kind::Meta, old: None, new: None, text: raw.to_string() });
                }
                continue;
            }
        };
        let (old_no, new_no) = match kind {
            Kind::Added => (None, Some(*new)),
            Kind::Removed => (Some(*old), None),
            _ => (Some(*old), Some(*new)),
        };
        if old_no.is_some() {
            *old += 1;
        }
        if new_no.is_some() {
            *new += 1;
        }
        lines.push(Line { kind, old: old_no, new: new_no, text: untab(body) });
    }
    lines
}

/// The row that sets the diff's width: the longest. A list that measures
/// one row for all must measure this one, or long lines are cut.
pub fn widest(lines: &[Line]) -> Option<usize> {
    lines.iter().enumerate().max_by_key(|(_, line)| line.text.chars().count()).map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(lines: &[Line]) -> Vec<(Kind, Option<u32>, Option<u32>, &str)> {
        lines.iter().map(|l| (l.kind, l.old, l.new, l.text.as_str())).collect()
    }

    #[test]
    fn a_modified_file_numbers_both_sides() {
        let text = "diff --git a/a.txt b/a.txt\n\
                    index 1111111..2222222 100644\n\
                    --- a/a.txt\n\
                    +++ b/a.txt\n\
                    @@ -1,3 +1,4 @@ fn main\n\
                    \x20keep\n\
                    -old\n\
                    +new\n\
                    +newer\n\
                    \x20end\n";
        assert_eq!(
            kinds(&parse(text)),
            vec![
                (Kind::Hunk, None, None, "@@ -1,3 +1,4 @@ fn main"),
                (Kind::Context, Some(1), Some(1), "keep"),
                (Kind::Removed, Some(2), None, "old"),
                (Kind::Added, None, Some(2), "new"),
                (Kind::Added, None, Some(3), "newer"),
                (Kind::Context, Some(3), Some(4), "end"),
            ]
        );
    }

    #[test]
    fn a_second_hunk_starts_its_own_count() {
        let text = "@@ -1 +1 @@\n-a\n+b\n@@ -40,2 +40,2 @@\n x\n-y\n+z\n";
        let lines = parse(text);
        assert_eq!(lines[4].old, Some(40));
        assert_eq!((lines[5].kind, lines[5].old), (Kind::Removed, Some(41)));
        assert_eq!((lines[6].kind, lines[6].new), (Kind::Added, Some(41)));
    }

    #[test]
    fn what_git_says_of_the_file_is_kept_and_its_names_are_not() {
        let text = "diff --git a/old.rs b/new.rs\n\
                    similarity index 90%\n\
                    rename from old.rs\n\
                    rename to new.rs\n\
                    index 1..2 100644\n\
                    --- a/old.rs\n\
                    +++ b/new.rs\n\
                    @@ -1 +1 @@\n\
                    -a\n\
                    \\ No newline at end of file\n\
                    +a\n";
        let lines = parse(text);
        let meta: Vec<&str> = lines.iter().filter(|l| l.kind == Kind::Meta).map(|l| l.text.as_str()).collect();
        assert_eq!(
            meta,
            vec!["similarity index 90%", "rename from old.rs", "rename to new.rs", "\\ No newline at end of file"]
        );
        let binary = parse("diff --git a/x.png b/x.png\nindex 1..2 100644\nBinary files a/x.png and b/x.png differ\n");
        assert_eq!(kinds(&binary), vec![(Kind::Meta, None, None, "Binary files a/x.png and b/x.png differ")]);
    }

    #[test]
    fn a_new_file_counts_from_one_and_tabs_hold_their_columns() {
        let text = "new file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+\tx\n+ab\tc\n";
        let lines = parse(text);
        assert_eq!(lines[0].kind, Kind::Meta);
        assert_eq!((lines[2].new, lines[2].text.as_str()), (Some(1), "    x"));
        assert_eq!((lines[3].new, lines[3].text.as_str()), (Some(2), "ab  c"));
        assert_eq!(widest(&lines), Some(0), "the mode is the longest row");
    }

    #[test]
    fn a_trimmed_context_line_and_crlf_are_read() {
        let lines = parse("@@ -1,3 +1,3 @@\r\n a\r\n\r\n-b\r\n+c\r\n");
        assert_eq!(kinds(&lines)[2], (Kind::Context, Some(2), Some(2), ""));
        assert_eq!(kinds(&lines)[3], (Kind::Removed, Some(3), None, "b"));
        assert_eq!(widest(&[]), None);
    }
}
