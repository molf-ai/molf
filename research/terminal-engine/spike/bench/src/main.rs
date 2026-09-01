//! One host, two engines, one corpus.
//!
//! Every command prints a single JSON line so runs can be collected with
//! `jq`. Timing covers only the engine call: reading the corpus, allocating
//! the terminal and printing happen outside the measured region.

mod alac;
mod avt_engine;
#[cfg(ghostty)]
mod demo;
#[cfg(ghostty)]
use ghostty_vt as ghost;

use std::time::Instant;

fn rss_kb(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix(field) {
            return rest
                .trim_start_matches(':')
                .trim()
                .trim_end_matches(" kB")
                .trim()
                .parse()
                .unwrap_or(0);
        }
    }
    0
}

fn now_rss() -> u64 {
    rss_kb("VmRSS")
}

fn peak_rss() -> u64 {
    rss_kb("VmHWM")
}

struct Args {
    map: std::collections::HashMap<String, String>,
    command: String,
}

impl Args {
    fn parse() -> Self {
        let mut argv = std::env::args().skip(1);
        let command = argv.next().unwrap_or_else(|| "help".into());
        let mut map = std::collections::HashMap::new();
        let rest: Vec<String> = argv.collect();
        let mut i = 0;
        while i < rest.len() {
            let key = rest[i].trim_start_matches("--").to_string();
            let value = rest.get(i + 1).cloned().unwrap_or_else(|| "true".into());
            map.insert(key, value);
            i += 2;
        }
        Self { map, command }
    }

    fn str(&self, key: &str, default: &str) -> String {
        self.map.get(key).cloned().unwrap_or_else(|| default.to_string())
    }

    fn num(&self, key: &str, default: usize) -> usize {
        self.map.get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }
}

enum Engine {
    Alac(alac::Engine),
    Avt(avt_engine::Engine),
    #[cfg(ghostty)]
    Ghost(ghost::Term),
}

impl Engine {
    fn new(name: &str, cols: u16, rows: u16, scrollback: usize) -> Self {
        match name {
            "alac" => Engine::Alac(alac::Engine::new(cols, rows, scrollback)),
            "avt" => Engine::Avt(avt_engine::Engine::new(cols, rows, scrollback)),
            #[cfg(ghostty)]
            "ghost" => Engine::Ghost(ghost::Term::new(cols, rows, scrollback)),
            other => panic!("unknown engine: {other}"),
        }
    }

    fn feed(&mut self, data: &[u8]) {
        match self {
            Engine::Alac(e) => e.feed(data),
            Engine::Avt(e) => e.feed(data),
            #[cfg(ghostty)]
            Engine::Ghost(e) => e.feed(data),
        }
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        match self {
            Engine::Alac(e) => e.resize(cols, rows),
            Engine::Avt(e) => e.resize(cols, rows),
            #[cfg(ghostty)]
            Engine::Ghost(e) => e.resize(cols, rows),
        }
    }

    fn scrollback_rows(&self) -> usize {
        match self {
            Engine::Alac(e) => e.scrollback_rows(),
            Engine::Avt(e) => e.scrollback_rows(),
            #[cfg(ghostty)]
            Engine::Ghost(e) => e.scrollback_rows(),
        }
    }

    fn total_rows(&self) -> usize {
        match self {
            Engine::Alac(e) => e.total_rows(),
            Engine::Avt(e) => e.total_rows(),
            #[cfg(ghostty)]
            Engine::Ghost(e) => e.total_rows(),
        }
    }

    fn snapshot(&self, binary: bool) -> Vec<u8> {
        match self {
            Engine::Alac(e) => e.snapshot(binary),
            Engine::Avt(_) => Vec::new(), // avt has no serialization at all
            #[cfg(ghostty)]
            Engine::Ghost(e) => e.snapshot(),
        }
    }

    fn dump(&self) -> String {
        match self {
            Engine::Alac(e) => e.dump(),
            Engine::Avt(e) => e.dump(),
            #[cfg(ghostty)]
            Engine::Ghost(e) => e.dump(),
        }
    }

    fn compress(&mut self) -> i32 {
        match self {
            Engine::Alac(_) | Engine::Avt(_) => -1, // no compressed history
            #[cfg(ghostty)]
            Engine::Ghost(e) => e.compress(),
        }
    }
}

fn main() {
    let args = Args::parse();
    let engine_name = args.str("engine", "alac");
    let cols = args.num("cols", 120) as u16;
    let rows = args.num("rows", 40) as u16;
    let scrollback = args.num("scrollback", 10_000);
    let chunk = args.num("chunk", 65_536);

    match args.command.as_str() {
        "feed" => {
            let corpus = std::fs::read(args.str("corpus", "")).expect("corpus");
            let repeat = args.num("repeat", 1);
            let compress = args.map.contains_key("compress");
            let rss_before = now_rss();
            let mut engine = Engine::new(&engine_name, cols, rows, scrollback);

            let start = Instant::now();
            for _ in 0..repeat {
                for piece in corpus.chunks(chunk) {
                    engine.feed(piece);
                }
            }
            let elapsed = start.elapsed();

            let rss_fed = now_rss();
            let mut compress_ms = 0.0;
            let mut rss_compressed = rss_fed;
            if compress {
                let start = Instant::now();
                engine.compress();
                compress_ms = start.elapsed().as_secs_f64() * 1000.0;
                rss_compressed = now_rss();
            }

            let bytes = (corpus.len() * repeat) as f64;
            println!(
                "{{\"cmd\":\"feed\",\"engine\":\"{engine_name}\",\"corpus_bytes\":{},\"repeat\":{repeat},\"chunk\":{chunk},\"cols\":{cols},\"rows\":{rows},\"scrollback\":{scrollback},\"ms\":{:.3},\"mb_per_s\":{:.1},\"rss_before_kb\":{rss_before},\"rss_after_kb\":{rss_fed},\"grid_kb\":{},\"rss_compressed_kb\":{rss_compressed},\"compress_ms\":{:.3},\"scrollback_rows\":{},\"total_rows\":{}}}",
                corpus.len(),
                elapsed.as_secs_f64() * 1000.0,
                bytes / elapsed.as_secs_f64() / 1_048_576.0,
                rss_fed.saturating_sub(rss_before),
                compress_ms,
                engine.scrollback_rows(),
                engine.total_rows(),
            );
        }
        "snapshot" => {
            let corpus = std::fs::read(args.str("corpus", "")).expect("corpus");
            let mut engine = Engine::new(&engine_name, cols, rows, scrollback);
            for piece in corpus.chunks(chunk) {
                engine.feed(piece);
            }

            let binary = args.str("format", "json") == "binary";

            let start = Instant::now();
            let snapshot = engine.snapshot(binary);
            let encode_ms = start.elapsed().as_secs_f64() * 1000.0;

            let decode_ms;
            let restored_rows;
            match engine_name.as_str() {
                #[cfg(ghostty)]
                "ghost" => {
                    let start = Instant::now();
                    let restored = ghost::Term::restore(&snapshot);
                    decode_ms = start.elapsed().as_secs_f64() * 1000.0;
                    restored_rows = restored.total_rows();
                }
                _ => {
                    let start = Instant::now();
                    let restored = alac::Engine::restore(&snapshot, binary, cols, rows, scrollback);
                    decode_ms = start.elapsed().as_secs_f64() * 1000.0;
                    restored_rows = restored.total_rows();
                }
            }

            println!(
                "{{\"cmd\":\"snapshot\",\"engine\":\"{engine_name}\",\"format\":\"{}\",\"corpus_bytes\":{},\"scrollback\":{scrollback},\"snapshot_bytes\":{},\"encode_ms\":{encode_ms:.3},\"decode_ms\":{decode_ms:.3},\"rows\":{},\"restored_rows\":{restored_rows}}}",
                if binary { "binary" } else { "json" },
                corpus.len(),
                snapshot.len(),
                engine.total_rows(),
            );
        }
        "resize" => {
            let corpus = std::fs::read(args.str("corpus", "")).expect("corpus");
            let to_cols = args.num("to-cols", 60) as u16;
            let to_rows = args.num("to-rows", rows as usize) as u16;
            let mut engine = Engine::new(&engine_name, cols, rows, scrollback);
            for piece in corpus.chunks(chunk) {
                engine.feed(piece);
            }

            let start = Instant::now();
            engine.resize(to_cols, to_rows);
            let shrink_ms = start.elapsed().as_secs_f64() * 1000.0;

            let start = Instant::now();
            engine.resize(cols, rows);
            let grow_ms = start.elapsed().as_secs_f64() * 1000.0;

            println!(
                "{{\"cmd\":\"resize\",\"engine\":\"{engine_name}\",\"from_cols\":{cols},\"to_cols\":{to_cols},\"scrollback\":{scrollback},\"rows_before\":{},\"shrink_ms\":{shrink_ms:.3},\"grow_ms\":{grow_ms:.3},\"rss_kb\":{}}}",
                engine.total_rows(),
                now_rss(),
            );
        }
        "sessions" => {
            // What N idle sessions cost in one process — the daemon question.
            let corpus = std::fs::read(args.str("corpus", "")).expect("corpus");
            let count = args.num("count", 20);
            let compress = args.map.contains_key("compress");
            let rss_before = now_rss();
            let start = Instant::now();
            let mut engines: Vec<Engine> = Vec::with_capacity(count);
            for _ in 0..count {
                let mut engine = Engine::new(&engine_name, cols, rows, scrollback);
                for piece in corpus.chunks(chunk) {
                    engine.feed(piece);
                }
                engines.push(engine);
            }
            let fill_ms = start.elapsed().as_secs_f64() * 1000.0;
            let rss_filled = now_rss();

            let mut compress_ms = 0.0;
            let mut rss_compressed = rss_filled;
            if compress {
                let start = Instant::now();
                for engine in engines.iter_mut() {
                    engine.compress();
                }
                compress_ms = start.elapsed().as_secs_f64() * 1000.0;
                rss_compressed = now_rss();
            }

            println!(
                "{{\"cmd\":\"sessions\",\"engine\":\"{engine_name}\",\"count\":{count},\"corpus_bytes\":{},\"scrollback\":{scrollback},\"fill_ms\":{fill_ms:.1},\"rss_before_kb\":{rss_before},\"rss_after_kb\":{rss_filled},\"per_session_kb\":{:.1},\"rss_compressed_kb\":{rss_compressed},\"per_session_compressed_kb\":{:.1},\"compress_ms\":{compress_ms:.1},\"peak_rss_kb\":{}}}",
                corpus.len(),
                (rss_filled.saturating_sub(rss_before)) as f64 / count as f64,
                (rss_compressed.saturating_sub(rss_before)) as f64 / count as f64,
                peak_rss(),
            );
            drop(engines);
        }
        "record" | "attach" | "cut" => {
            #[cfg(ghostty)]
            match args.command.as_str() {
                "record" => demo::record(
                    &args.str("cmd", "echo hello"),
                    args.map.get("input").map(|s| s.as_str()),
                    cols,
                    rows,
                    scrollback,
                    &args.str("snapshot", "/tmp/molf-demo.snap"),
                ),
                "attach" => demo::attach(
                    &args.str("snapshot", "/tmp/molf-demo.snap"),
                    args.map.get("feed").map(|s| s.as_str()),
                ),
                _ => {
                    let corpus = std::fs::read(args.str("corpus", "")).expect("corpus");
                    let at = args.num("at", corpus.len() / 2);
                    demo::cut(&corpus, at, cols, rows, scrollback);
                }
            }
            #[cfg(not(ghostty))]
            eprintln!("демо требует движка ghostty");
        }
        "dump_vt" => {
            // ghostty only: how big is "the current screen as VT bytes", and
            // how long does producing it take. This is the primitive a remote
            // client or a reattach would be built on.
            #[cfg(ghostty)]
            {
                let corpus = std::fs::read(args.str("corpus", "")).expect("corpus");
                let mut term = ghost::Term::new(cols, rows, scrollback);
                for piece in corpus.chunks(chunk) {
                    term.feed(piece);
                }
                let start = Instant::now();
                let vt = term.dump_vt();
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                if args.map.contains_key("print") {
                    print!("{vt}");
                } else {
                    println!(
                        "{{\"cmd\":\"dump_vt\",\"engine\":\"ghost\",\"cols\":{cols},\"rows\":{rows},\"bytes\":{},\"ms\":{ms:.3}}}",
                        vt.len()
                    );
                }
            }
            #[cfg(not(ghostty))]
            eprintln!("dump_vt needs the ghostty engine");
        }
        "dump" => {
            let corpus = std::fs::read(args.str("corpus", "")).expect("corpus");
            let mut engine = Engine::new(&engine_name, cols, rows, scrollback);
            for piece in corpus.chunks(chunk) {
                engine.feed(piece);
            }
            print!("{}", engine.dump());
        }
        other => {
            eprintln!(
                "usage:\n\
                 \x20 measure: engine-bench <feed|snapshot|resize|sessions|dump|dump_vt> --engine alac|ghost|avt --corpus FILE\n\
                 \x20          [--cols N --rows N --scrollback N --chunk N --repeat N --count N --compress --format json|binary]\n\
                 \x20 demo:    engine-bench record --cmd \"sh -i\" [--input TEXT] --snapshot FILE\n\
                 \x20          engine-bench attach --snapshot FILE [--feed TEXT]\n\
                 \x20          engine-bench cut --corpus FILE [--at BYTE]"
            );
            eprintln!("unknown command: {other}");
            std::process::exit(2);
        }
    }
}
