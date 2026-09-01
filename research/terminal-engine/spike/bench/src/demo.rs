//! The part the benchmark could not answer: does a real pty, a real shell and
//! a real snapshot actually survive being moved between processes.
//!
//! Everything else in this spike feeds saved bytes to an engine. Here a child
//! process runs under a real pty, its output goes through libghostty-vt, and
//! the resulting terminal is handed to a *different* process through a file.

#![cfg(ghostty)]

use ghostty_vt as ghost;
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;

/// Runs `cmd` under a pty and returns the master fd plus the child pid.
///
/// `forkpty` rather than manual openpty/fork/setsid: it is three lines instead
/// of thirty, and the spike is not the place to relearn session leadership.
fn spawn(cmd: &str, cols: u16, rows: u16) -> (std::fs::File, libc::pid_t) {
    let mut master: libc::c_int = -1;
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: cols * 8,
        ws_ypixel: rows * 16,
    };

    let pid = unsafe {
        libc::forkpty(
            &mut master,
            std::ptr::null_mut(),
            std::ptr::null(),
            &size as *const libc::winsize as *mut libc::winsize,
        )
    };
    assert!(pid >= 0, "forkpty failed");

    if pid == 0 {
        // Child: become the command. TERM has to be something the program
        // recognises or it will not emit the sequences we want to parse.
        let shell = CString::new("/bin/sh").unwrap();
        let flag = CString::new("-c").unwrap();
        let cmd = CString::new(cmd).unwrap();
        let term = CString::new("TERM=xterm-256color").unwrap();
        unsafe {
            libc::putenv(term.into_raw());
            libc::execv(
                shell.as_ptr(),
                [shell.as_ptr(), flag.as_ptr(), cmd.as_ptr(), std::ptr::null()].as_ptr(),
            );
            libc::_exit(127);
        }
    }

    (unsafe { std::fs::File::from_raw_fd(master) }, pid)
}

/// Reads everything the child writes, feeding it to the engine as it arrives —
/// 64 KB at a time, exactly like a terminal host would.
fn drain(master: &mut std::fs::File, term: &mut ghost::Term) -> (usize, usize) {
    let mut buf = vec![0u8; 65536];
    let (mut bytes, mut reads) = (0, 0);
    loop {
        match master.read(&mut buf) {
            // EIO on the master is how Linux reports "the child closed the
            // slave", i.e. normal end of session.
            Ok(0) | Err(_) => break,
            Ok(n) => {
                term.feed(&buf[..n]);
                bytes += n;
                reads += 1;
            }
        }
    }
    (bytes, reads)
}

fn wait(pid: libc::pid_t) -> i32 {
    let mut status: libc::c_int = 0;
    unsafe { libc::waitpid(pid, &mut status, 0) };
    status
}

/// Prints the non-empty part of the screen, prefixed so demo output is
/// distinguishable from whatever the child printed.
pub fn show(title: &str, text: &str) {
    println!("--- {title} ---");
    for line in text.lines() {
        let trimmed = line.trim_end();
        if !trimmed.is_empty() {
            println!("| {trimmed}");
        }
    }
}

/// `record`: run a command under a pty, snapshot the terminal to a file.
pub fn record(
    cmd: &str,
    input: Option<&str>,
    cols: u16,
    rows: u16,
    scrollback: usize,
    path: &str,
) {
    let mut term = ghost::Term::new(cols, rows, scrollback);
    term.track_continuation(4096);

    let (mut master, pid) = spawn(cmd, cols, rows);

    // Typing into the session. Written up front rather than interactively: the
    // shell reads it as it becomes ready, and the spike has no event loop.
    if let Some(text) = input {
        master.write_all(text.as_bytes()).expect("write to pty");
    }
    let (bytes, reads) = drain(&mut master, &mut term);
    let status = wait(pid);

    let snapshot = term.snapshot();
    std::fs::write(path, &snapshot).expect("write snapshot");

    show("экран в процессе-1 (живой pty)", &term.dump());
    println!(
        "pty: {bytes} байт за {reads} чтений, дочерний процесс завершился со статусом {status}\n\
         снимок: {} байт -> {path}, строк всего {}",
        snapshot.len(),
        term.total_rows()
    );
}

/// `attach`: restore that file in a different process and keep using it.
pub fn attach(path: &str, feed: Option<&str>) {
    let bytes = std::fs::read(path).expect("read snapshot");
    let mut term = ghost::Term::restore(&bytes);
    show("экран в процессе-2 (восстановлен из файла)", &term.dump());
    println!("снимок: {} байт, строк всего {}", bytes.len(), term.total_rows());

    if let Some(text) = feed {
        term.feed(text.as_bytes());
        show("после дописывания в восстановленный терминал", &term.dump());
    }
}

/// `cut`: snapshot in the middle of an escape sequence, restore, feed the rest.
///
/// This is the claim D13 leans on, stated as a test: a session can be detached
/// at an arbitrary byte, not only when the output happens to be idle. The
/// result is compared against feeding the same corpus in one piece.
pub fn cut(corpus: &[u8], at: usize, cols: u16, rows: u16, scrollback: usize) {
    let at = at.min(corpus.len());

    let mut whole = ghost::Term::new(cols, rows, scrollback);
    whole.feed(corpus);
    let expected = whole.dump();

    let mut first = ghost::Term::new(cols, rows, scrollback);
    first.track_continuation(4096);
    first.feed(&corpus[..at]);
    let snapshot = first.snapshot();
    drop(first);

    let mut second = ghost::Term::restore(&snapshot);
    second.feed(&corpus[at..]);
    let actual = second.dump();

    // Compared on the visible screen, not on the whole dump: how much history
    // survives is a separate question (pages are kept and pruned whole, so a
    // restored terminal legitimately holds a different number of scrollback
    // rows), while the visible screen must be identical byte for byte.
    let tail = |text: &str| -> Vec<String> {
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(rows as usize)..]
            .iter()
            .map(|l| l.trim_end().to_string())
            .collect()
    };
    let (want, got) = (tail(&expected), tail(&actual));

    let context = String::from_utf8_lossy(&corpus[at.saturating_sub(12)..at]);
    println!(
        "разрез на байте {at} из {} (перед ним: {:?})\nснимок: {} байт\nвидимый экран совпадает с непрерывным прогоном: {}\nстрок всего: непрерывно {}, через снимок {}",
        corpus.len(),
        context,
        snapshot.len(),
        if want == got { "да" } else { "НЕТ" },
        whole.total_rows(),
        second.total_rows()
    );
    let (expected, actual) = (want.join("\n"), got.join("\n"));
    if actual != expected {
        let (want, got): (Vec<&str>, Vec<&str>) = (expected.lines().collect(), actual.lines().collect());
        let diff = want.iter().zip(got.iter()).filter(|(a, b)| a != b).count();
        println!(
            "строк: непрерывно {} (всего {}), через снимок {} (всего {}); расходящихся {diff}",
            want.len(),
            whole.total_rows(),
            got.len(),
            second.total_rows()
        );
        if let Some((i, (a, b))) = want.iter().zip(got.iter()).enumerate().find(|(_, (a, b))| a != b) {
            let cut_to = |s: &str| s.chars().take(70).collect::<String>();
            println!("первое расхождение в строке {i}:\n  ждали:  {:?}\n  вышло:  {:?}", cut_to(a), cut_to(b));
        }
    }
}
