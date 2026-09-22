//! Rebase a reading line through edits, independently of cursor selection.
use std::ops::Range;
use similar::{Algorithm, TextDiff};

pub struct LineMap {
    edits: Vec<(Range<usize>, Range<usize>)>,
    last_line: usize,
}

impl LineMap {
    pub fn between(old: &str, new: &str) -> Self {
        let diff = TextDiff::configure().algorithm(Algorithm::Myers).diff_lines(old, new);
        Self {
            edits: diff.ops().iter().map(|op| (op.old_range(), op.new_range())).collect(),
            last_line: new.bytes().filter(|byte| *byte == b'\n').count(),
        }
    }

    pub fn rebase(&self, row: usize) -> usize {
        let index = self.edits.partition_point(|(old, _)| old.end <= row);
        if let Some((old, new)) = self.edits.get(index) {
            // A deleted anchor lands at the next surviving line. Within
            // a replaced block retain the relative line where possible.
            return (new.start + (row - old.start).min(new.len().saturating_sub(1)))
                .min(self.last_line);
        }
        self.last_line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn insertion_and_removal_above_the_reader_follow_surviving_content() {
        let old = "one\ntwo\nthree\nfour\n";
        let new = "prefix\none\ntwo\nthree\nfour\n";
        assert_eq!(LineMap::between(old, new).rebase(2), 3);
        assert_eq!(LineMap::between(new, old).rebase(3), 2);
        assert_eq!(LineMap::between(old, &format!("{old}tail\n")).rebase(2), 2);
    }
    #[test]
    fn deleted_or_replaced_anchor_stays_near_the_edit() {
        let old = "one\ntwo\nthree\nfour\n";
        assert_eq!(LineMap::between(old, "one\nfour\n").rebase(2), 1);
        assert_eq!(LineMap::between(old, "one\nnew\nfour\n").rebase(2), 1);
        assert_eq!(LineMap::between(old, "").rebase(2), 0);
        assert_eq!(LineMap::between(old, old).rebase(4), 4);
    }
}
