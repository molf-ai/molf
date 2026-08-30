//! The Source Control plugin for molf.
//!
//! Written in Rust, built for `wasm32-unknown-unknown`, installed from
//! outside, and it knows nothing about GPUI or about how the host draws. All
//! it does is parse git output and describe the panel as data.

mod abi;
mod app;
mod git;
mod ui;

#[cfg(test)]
mod tests {
    use crate::git::{SEP, parse_log, parse_show, parse_status};

    #[test]
    fn status_tells_the_index_apart_from_the_working_tree() {
        // One and the same file can be in both: some of the edits have been
        // staged, some have not. Two entries are the right answer, not a
        // duplicate.
        let out = " M src/main.rs\nA  README.md\n?? new.txt\nMM both.rs\n";
        let changes = parse_status(out);
        assert_eq!(changes.len(), 5);
        assert!(changes.iter().any(|c| c.path == "src/main.rs" && !c.staged));
        assert!(changes.iter().any(|c| c.path == "README.md" && c.staged));
        assert!(changes.iter().any(|c| c.path == "new.txt" && c.code == '?'));
        assert_eq!(changes.iter().filter(|c| c.path == "both.rs").count(), 2);
    }

    #[test]
    fn the_log_parses_with_a_separator_that_cannot_occur_in_a_subject() {
        let line = format!("abc123{SEP}abc{SEP}Someone{SEP}2 hours ago{SEP}Subject | with a bar");
        let commits = parse_log(&line);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].subject, "Subject | with a bar");
    }

    #[test]
    fn commit_files_take_the_destination_path_on_a_rename() {
        let out = "M\tsrc/a.rs\nR100\tsrc/old.rs\tsrc/new.rs\n";
        let files = parse_show(out);
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].path, "src/new.rs");
    }
}
