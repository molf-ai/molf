//! Where alacritty's per-session memory actually goes.
//!
//! Separate from the bench on purpose: the bench measures engines against each
//! other, and this one answers a single question about one of them — is the
//! 3 MB per session the terminal, the parser, or something the first scroll
//! triggers. Measuring it inside the bench would have meant trusting the
//! bench's own allocations.
//!
//!   probe <count> <term|parser|both|fed> [corpus]
//!
//!   probe 50 both              # empty sessions
//!   probe 50 fed corpus/scroll70.vt   # sessions that have scrolled once

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi;

#[derive(Copy, Clone)]
struct Silent;
impl EventListener for Silent { fn send_event(&self, _e: Event) {} }

fn rss() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    s.lines().find(|l| l.starts_with("VmRSS")).unwrap()
        .split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|v| v.parse().ok()).unwrap_or(20);
    let what = std::env::args().nth(2).unwrap_or_else(|| "both".into());
    let base = rss();
    let mut terms: Vec<Term<Silent>> = Vec::new();
    let mut parsers: Vec<ansi::Processor> = Vec::new();
    for _ in 0..n {
        if what != "parser" {
            terms.push(Term::new(Config { scrolling_history: 10_000, ..Default::default() },
                                 &TermSize::new(120, 40), Silent));
        }
        if what != "term" {
            parsers.push(ansi::Processor::new());
        }
        if what == "fed" {
            let data = std::fs::read(std::env::args().nth(3).unwrap()).unwrap();
            let i = terms.len() - 1;
            parsers[i].advance(&mut terms[i], &data);
        }
    }
    println!("{what}: n={n} rss_delta_kb={} per_item_kb={:.1} sizeof_term={} sizeof_processor={}",
             rss() - base, (rss() - base) as f64 / n as f64,
             std::mem::size_of::<Term<Silent>>(),
             std::mem::size_of::<ansi::Processor>());
    println!("sizeof_cell={} (alacritty), ghostty Cell is a packed struct(u64) = 8",
             std::mem::size_of::<alacritty_terminal::term::cell::Cell>());
    std::hint::black_box((&terms, &parsers));
}
