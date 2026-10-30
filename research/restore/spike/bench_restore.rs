//! Spike for research/restore/write-cost.md: what writing a session's output
//! to disk costs, and whether the primary screen can be had while a
//! full-screen program holds the alternate one. Run with
//! `cargo test -p ghostty-vt --release bench_restore -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use super::*;
use crate::Term;

const FORMAT_VT: c_int = 1;
const COLS: u16 = 200;
const ROWS: u16 = 50;
const SCROLLBACK: usize = 10_000;
const KEEP: u64 = 2_000;

impl Term {
    /// The last `lines` rows of the active screen as VT, styles kept.
    fn tail_vt(&self, lines: u64) -> Vec<u8> {
        self.tail_vt_with(lines, true)
    }

    fn tail_vt_with(&self, lines: u64, unwrap: bool) -> Vec<u8> {
        let (cols, _) = self.size();
        let total = self.scrollbar().total;
        let selection = Selection {
            size: std::mem::size_of::<Selection>(),
            start: self.grid_ref(Pos { row: total.saturating_sub(lines), col: 0 }).unwrap(),
            end: self.grid_ref(Pos { row: total - 1, col: cols - 1 }).unwrap(),
            rectangle: false,
        };
        let options = SelectionFormatOptions {
            size: std::mem::size_of::<SelectionFormatOptions>(),
            emit: FORMAT_VT,
            unwrap,
            trim: true,
            selection: &selection,
        };
        let (mut ptr, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
        let rc =
            unsafe { ghostty_terminal_selection_format_alloc(self.raw, std::ptr::null(), options, &mut ptr, &mut len) };
        assert_eq!(rc, SUCCESS);
        let out = unsafe { crate::bytes(ptr, len) }.to_vec();
        unsafe { ghostty_free(std::ptr::null(), ptr, len) };
        out
    }
}

/// Coloured output shaped like a build log, `ls --color` and prose, with
/// Cyrillic and wide characters, 40–190 columns per line.
fn workload(lines: usize) -> Vec<u8> {
    let words = ["compiling", "проверка", "molf-session", "warning:", "src/lib.rs:42", "完成", "🚀", "ok", "Finished"];
    let mut out = Vec::new();
    for i in 0..lines {
        let colour = 31 + (i % 7);
        out.extend_from_slice(format!("\x1b[1;{colour}m{:>6}\x1b[0m ", i).as_bytes());
        let width = 40 + (i * 37) % 150;
        let mut used = 7;
        let mut w = i;
        while used < width {
            let word = words[w % words.len()];
            w = w.wrapping_mul(31).wrapping_add(7);
            if w % 5 == 0 {
                out.extend_from_slice(format!("\x1b[38;2;{};{};{}m{word}\x1b[0m ", w % 255, (w / 3) % 255, (w / 7) % 255).as_bytes());
            } else {
                out.extend_from_slice(word.as_bytes());
                out.push(b' ');
            }
            used += word.chars().count() + 1;
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// A full-screen program's frame: every cell painted, as opencode does.
fn frame(rows: u16, cols: u16) -> Vec<u8> {
    let mut out = b"\x1b[?1049h\x1b[H".to_vec();
    for r in 0..rows {
        out.extend_from_slice(format!("\x1b[{};1H\x1b[48;2;20;20;30m\x1b[38;5;{}m", r + 1, 100 + r).as_bytes());
        let text = format!("│ frame row {r:>2} — правка restore.rs 完成 ");
        let pad = cols as usize - text.chars().count() - 2; // two wide chars
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(" ".repeat(pad).as_bytes());
        out.extend_from_slice(b"\x1b[0m");
    }
    out
}

fn filled() -> Term {
    let mut term = Term::new(COLS, ROWS, SCROLLBACK);
    term.feed(&workload(12_000));
    term
}

fn plain_last_line(term: &Term) -> String {
    let total = term.scrollbar().total;
    let (cols, _) = term.size();
    let mut row = total - 1;
    loop {
        let text = term.read_text(Pos { row, col: 0 }, Pos { row, col: cols - 1 }).unwrap();
        if !text.trim().is_empty() || row == 0 {
            return text;
        }
        row -= 1;
    }
}

fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> (Duration, Duration, T) {
    let mut times = Vec::with_capacity(runs);
    let mut last = None;
    for _ in 0..runs {
        let start = Instant::now();
        let out = f();
        times.push(start.elapsed());
        last = Some(out);
    }
    times.sort();
    (times[runs / 2], times[runs - 1], last.unwrap())
}

fn rss_kib() -> u64 {
    let statm = std::fs::read_to_string("/proc/self/statm").unwrap();
    statm.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 4
}

#[test]
#[ignore]
fn bench_restore() {
    let runs = 30;
    let data = workload(12_000);
    let (feed, _, _) = time(5, || {
        let mut term = Term::new(COLS, ROWS, SCROLLBACK);
        term.feed(&data);
    });
    println!("workload: {} KiB, 12000 lines; feeding it all: {feed:?}", data.len() / 1024);

    // The plain case: a shell, primary screen active.
    let term = filled();
    let (med, max, blob) = time(runs, || term.snapshot().unwrap());
    println!("primary  snapshot (10k history): median {med:?} max {max:?}, {} KiB", blob.len() / 1024);
    let (med, max, tail) = time(runs, || term.tail_vt(KEEP));
    println!("primary  tail_vt({KEEP}) live:       median {med:?} max {max:?}, {} KiB", tail.len() / 1024);
    let (med, max, _) = time(runs, || term.tail_vt(SCROLLBACK as u64));
    println!("primary  tail_vt(10000) live:      median {med:?} max {max:?}");
    let (med, max, _) = time(runs, || term.tail_vt_with(KEEP, false));
    println!("primary  tail_vt({KEEP}) no unwrap:  median {med:?} max {max:?}");

    // The history compressed as an idle session's is (DM11): reading it
    // back inflates pages, and the compressor has to run again after.
    let mut cold = filled();
    let compress = |term: &mut Term| {
        let start = Instant::now();
        let mut steps = 0;
        while term.compress_step() == crate::Compression::Pending {
            steps += 1;
        }
        (start.elapsed(), steps)
    };
    let (took, steps) = compress(&mut cold);
    println!("compress the whole history: {took:?} in {steps} steps, rss {} KiB", rss_kib());
    let mut cycle = Vec::new();
    for _ in 0..runs {
        let start = Instant::now();
        let out = cold.tail_vt(KEEP);
        let read = start.elapsed();
        let (again, _) = compress(&mut cold);
        cycle.push((read, again, out.len()));
    }
    cycle.sort();
    let (read, again, len) = cycle[runs / 2];
    println!("cold     tail_vt({KEEP}) compressed:  median {read:?} max {:?}, {} KiB; compress again {again:?}", cycle[runs - 1].0, len / 1024);
    let (med, max, blob) = time(runs, || {
        let blob = cold.snapshot().unwrap();
        compress(&mut cold);
        blob
    });
    println!("cold     snapshot+recompress:     median {med:?} max {max:?}, {} KiB", blob.len() / 1024);

    // Round trip: the tail fed into a fresh terminal reads the same.
    let mut back = Term::new(COLS, ROWS, SCROLLBACK);
    back.feed(&tail);
    assert_eq!(plain_last_line(&back), plain_last_line(&term), "the tail survives a round trip");

    // The full-screen case: a program on the alternate screen.
    let mut alt = filled();
    let want_primary = plain_last_line(&alt);
    alt.feed(&frame(ROWS, COLS));
    assert_ne!(plain_last_line(&alt), want_primary, "the alternate screen is active");
    let (med, max, frame_vt) = time(runs, || alt.tail_vt(ROWS as u64));
    println!("alt      frame tail_vt live:       median {med:?} max {max:?}, {} KiB", frame_vt.len() / 1024);
    let (med, max, blob) = time(runs, || alt.snapshot().unwrap());
    println!("alt      snapshot (both screens):  median {med:?} max {max:?}, {} KiB", blob.len() / 1024);

    // Off the engine lock: decode the snapshot, leave the alternate screen,
    // format the primary one.
    let before = rss_kib();
    let (med, max, primary_vt) = time(runs, || {
        let mut copy = Term::restore(&blob, SCROLLBACK).unwrap();
        copy.feed(b"\x1b[?1049l");
        copy.tail_vt(KEEP)
    });
    let after = rss_kib();
    println!(
        "alt      restore+1049l+tail_vt:    median {med:?} max {max:?}, {} KiB (rss {before}→{after} KiB)",
        primary_vt.len() / 1024
    );
    let mut back = Term::new(COLS, ROWS, SCROLLBACK);
    back.feed(&primary_vt);
    assert_eq!(plain_last_line(&back), want_primary, "the primary screen is had while the alternate is active");
    let (med, max, _) = time(runs, || Term::restore(&blob, SCROLLBACK).unwrap());
    println!("alt      restore alone:            median {med:?} max {max:?}");

    // What reaches the disk: write a temporary file and rename it over.
    let dir = std::path::PathBuf::from(std::env::var("BENCH_DIR").unwrap_or_else(|_| "/tmp".into()));
    let payload = [primary_vt.as_slice(), frame_vt.as_slice()].concat();
    for sync in [false, true] {
        let (med, max, _) = time(runs, || {
            let tmp = dir.join("bench.tmp");
            let mut file = std::fs::File::create(&tmp).unwrap();
            std::io::Write::write_all(&mut file, &payload).unwrap();
            if sync {
                file.sync_all().unwrap();
            }
            std::fs::rename(&tmp, dir.join("bench.out")).unwrap();
        });
        println!("write {} KiB, sync_all={sync}: median {med:?} max {max:?}", payload.len() / 1024);
    }
}
