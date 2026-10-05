use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const ROTATE_AT: u64 = 4 << 20;

pub fn append(log: &Path, lines: &[String]) -> io::Result<()> {
    if let Some(dir) = log.parent() {
        fs::create_dir_all(dir)?;
    }
    if fs::metadata(log).is_ok_and(|m| m.len() > ROTATE_AT) {
        fs::rename(log, log.with_extension("old.log"))?;
    }
    let mut file = fs::OpenOptions::new().create(true).append(true).open(log)?;
    let mut text = String::new();
    for line in lines {
        text.push_str(line.trim_end());
        text.push('\n');
    }
    file.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_lines_and_moves_a_full_log_aside() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("phone-ab12.log");
        append(&log, &["one".into(), "two\n".into()]).unwrap();
        append(&log, &["three".into()]).unwrap();
        assert_eq!(fs::read_to_string(&log).unwrap(), "one\ntwo\nthree\n");
        fs::write(&log, vec![b'x'; (ROTATE_AT + 1) as usize]).unwrap();
        append(&log, &["fresh".into()]).unwrap();
        assert_eq!(fs::read_to_string(&log).unwrap(), "fresh\n");
        assert!(dir.path().join("phone-ab12.old.log").exists());
    }
}
