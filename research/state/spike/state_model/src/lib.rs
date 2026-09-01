//! Shared state model and generic bench runners for the storage spike.
//! The model mimics molf's window state: windows -> pane tree -> tabs.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct AppState {
    pub generation: u64,
    pub windows: Vec<Window>,
}

#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub root: PaneNode,
}

#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub enum PaneNode {
    Split {
        axis: u8,
        ratios: Vec<f32>,
        children: Vec<PaneNode>,
    },
    Leaf {
        pane: Pane,
    },
}

#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub id: u64,
    pub active_tab: u32,
    pub tabs: Vec<Tab>,
}

#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub id: u64,
    pub title: String,
    pub cwd: String,
    pub shell: String,
    pub scrollback_pos: u64,
    pub recent_dirs: Vec<String>,
    pub env: Vec<(String, String)>,
}

fn mk_tab(id: u64) -> Tab {
    Tab {
        id,
        title: format!("agent {:02} - cargo build --release (molf workspace)", id),
        cwd: format!(
            "/home/volandevovan/workspace/personal/projects/molf/research/keymap/spike/dir{:02}",
            id
        ),
        shell: "/run/current-system/sw/bin/zsh".to_string(),
        scrollback_pos: 1024 * id,
        recent_dirs: (0..12)
            .map(|i| {
                format!(
                    "/home/volandevovan/workspace/personal/projects/molf/research/area-{:02}/experiment-{:03}/subdir",
                    i,
                    id * 10 + i
                )
            })
            .collect(),
        env: vec![
            ("CARGO_TARGET_DIR".into(), "/home/volandevovan/.cache/cargo-target-shared".into()),
            ("RUST_BACKTRACE".into(), "1".into()),
            ("EDITOR".into(), "hx".into()),
            ("TERM".into(), "xterm-256color".into()),
        ],
    }
}

fn mk_leaf(pane_id: u64, first_tab: u64) -> PaneNode {
    PaneNode::Leaf {
        pane: Pane {
            id: pane_id,
            active_tab: 0,
            tabs: vec![mk_tab(first_tab), mk_tab(first_tab + 1)],
        },
    }
}

fn mk_window(id: u64, pane_base: u64, tab_base: u64) -> Window {
    // 5 leaves per window: root H-split of [leaf, V-split(leaf, leaf), V-split(leaf, leaf)]
    Window {
        id,
        x: 100.0 * id as f32,
        y: 50.0,
        w: 1920.0,
        h: 1080.0,
        root: PaneNode::Split {
            axis: 0,
            ratios: vec![0.3, 0.4, 0.3],
            children: vec![
                mk_leaf(pane_base, tab_base),
                PaneNode::Split {
                    axis: 1,
                    ratios: vec![0.5, 0.5],
                    children: vec![
                        mk_leaf(pane_base + 1, tab_base + 2),
                        mk_leaf(pane_base + 2, tab_base + 4),
                    ],
                },
                PaneNode::Split {
                    axis: 1,
                    ratios: vec![0.6, 0.4],
                    children: vec![
                        mk_leaf(pane_base + 3, tab_base + 6),
                        mk_leaf(pane_base + 4, tab_base + 8),
                    ],
                },
            ],
        },
    }
}

/// 2 windows, 10 panes, 20 tabs; ~30 KB as JSON.
pub fn sample_state() -> AppState {
    AppState {
        generation: 0,
        windows: vec![mk_window(1, 0, 0), mk_window(2, 5, 10)],
    }
}

/// One state change: bump generation, wiggle a splitter ratio, touch a tab.
pub fn mutate(s: &mut AppState) {
    s.generation += 1;
    let g = s.generation;
    if let PaneNode::Split { ratios, .. } = &mut s.windows[0].root {
        let r = 0.20 + ((g % 300) as f32) * 0.001;
        ratios[0] = r;
        ratios[1] = 0.70 - r;
        ratios[2] = 0.30;
    }
    if g % 10 == 0 {
        if let PaneNode::Split { children, .. } = &mut s.windows[1].root {
            if let PaneNode::Leaf { pane } = &mut children[0] {
                pane.tabs[0].scrollback_pos = g;
            }
        }
    }
}

pub fn count_panes_tabs(s: &AppState) -> (usize, usize) {
    fn walk(n: &PaneNode, panes: &mut usize, tabs: &mut usize) {
        match n {
            PaneNode::Split { children, .. } => {
                for c in children {
                    walk(c, panes, tabs);
                }
            }
            PaneNode::Leaf { pane } => {
                *panes += 1;
                *tabs += pane.tabs.len();
            }
        }
    }
    let (mut p, mut t) = (0, 0);
    for w in &s.windows {
        walk(&w.root, &mut p, &mut t);
    }
    (p, t)
}

pub fn validate(s: &AppState) -> Result<(), String> {
    if s.windows.len() != 2 {
        return Err(format!("expected 2 windows, got {}", s.windows.len()));
    }
    let (p, t) = count_panes_tabs(s);
    if p != 10 || t != 20 {
        return Err(format!("expected 10 panes / 20 tabs, got {} / {}", p, t));
    }
    Ok(())
}

pub trait Store: Sized {
    fn open(dir: &Path) -> Result<Self, String>;
    fn write(&mut self, state: &AppState) -> Result<(), String>;
    fn read_full(&mut self) -> Result<AppState, String>;
    /// Extra consistency check for the kill-test checker (e.g. PRAGMA integrity_check).
    fn deep_check(&mut self) -> Result<(), String> {
        Ok(())
    }
}

pub fn us(d: Duration) -> f64 {
    d.as_secs_f64() * 1e6
}

pub fn percentile(sorted: &[Duration], q: f64) -> Duration {
    let n = sorted.len();
    let idx = ((n as f64 * q).ceil() as usize).max(1) - 1;
    sorted[idx.min(n - 1)]
}

pub fn print_percentiles(label: &str, durs: &mut Vec<Duration>) {
    durs.sort();
    println!(
        "{} n={} p50={:.1} p90={:.1} p99={:.1} max={:.1} (us)",
        label,
        durs.len(),
        us(percentile(durs, 0.50)),
        us(percentile(durs, 0.90)),
        us(percentile(durs, 0.99)),
        us(*durs.last().unwrap()),
    );
}

pub fn run_latency<S: Store>(dir: &Path, n: usize) -> Result<(), String> {
    let mut store = S::open(dir)?;
    let mut state = sample_state();
    let mut durs = Vec::with_capacity(n);
    for _ in 0..n {
        mutate(&mut state);
        let t = Instant::now();
        store.write(&state)?;
        durs.push(t.elapsed());
    }
    print_percentiles("write_latency", &mut durs);
    Ok(())
}

pub fn run_throughput<S: Store>(dir: &Path, secs: f64) -> Result<(), String> {
    let mut store = S::open(dir)?;
    let mut state = sample_state();
    let t0 = Instant::now();
    let mut n = 0u64;
    while t0.elapsed().as_secs_f64() < secs {
        mutate(&mut state);
        store.write(&state)?;
        n += 1;
    }
    let el = t0.elapsed().as_secs_f64();
    println!("throughput writes={} secs={:.3} wps={:.1}", n, el, n as f64 / el);
    Ok(())
}

pub fn run_startup<S: Store>(dir: &Path, n: usize) -> Result<(), String> {
    let mut durs = Vec::with_capacity(n);
    let mut last_gen = 0;
    for _ in 0..n {
        let t = Instant::now();
        let mut store = S::open(dir)?;
        let st = store.read_full()?;
        durs.push(t.elapsed());
        last_gen = st.generation;
        validate(&st)?;
    }
    print_percentiles("startup_open_read", &mut durs);
    println!("startup_last_gen {}", last_gen);
    Ok(())
}

/// Infinite write loop for the kill -9 test. Logs "S <gen>" right before each
/// store.write and "D <gen>" right after it into <dir>/wlog via direct write
/// syscalls (page cache survives kill -9, so the log is trustworthy for it).
pub fn run_writer<S: Store>(dir: &Path) -> Result<(), String> {
    let mut store = S::open(dir)?;
    let mut wlog: File = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("wlog"))
        .map_err(|e| e.to_string())?;
    let mut state = sample_state();
    loop {
        mutate(&mut state);
        wlog.write_all(format!("S {}\n", state.generation).as_bytes())
            .map_err(|e| e.to_string())?;
        store.write(&state)?;
        wlog.write_all(format!("D {}\n", state.generation).as_bytes())
            .map_err(|e| e.to_string())?;
    }
}

pub fn run_check<S: Store>(dir: &Path) {
    let out = (|| -> Result<u64, String> {
        let mut store = S::open(dir)?;
        store.deep_check()?;
        let st = store.read_full()?;
        validate(&st)?;
        Ok(st.generation)
    })();
    match out {
        Ok(gen) => println!("OK {}", gen),
        Err(e) => println!("CORRUPT {}", e.replace('\n', " ")),
    }
}

pub fn run_roundtrip<S: Store>(dir: &Path) -> Result<(), String> {
    let mut state = sample_state();
    for _ in 0..7 {
        mutate(&mut state);
    }
    {
        let mut store = S::open(dir)?;
        store.write(&state)?;
    }
    let mut store = S::open(dir)?;
    let back = store.read_full()?;
    if back == state {
        println!("ROUNDTRIP OK gen={}", back.generation);
        Ok(())
    } else {
        Err("roundtrip mismatch".to_string())
    }
}

pub fn run_cli<S: Store>() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: <bin> <bench-latency|bench-throughput|bench-startup|writer|check> <dir>");
        std::process::exit(2);
    }
    let dir = Path::new(&args[2]);
    std::fs::create_dir_all(dir).unwrap();
    let res = match args[1].as_str() {
        "bench-latency" => run_latency::<S>(dir, 1000),
        "bench-throughput" => run_throughput::<S>(dir, 3.0),
        "bench-startup" => run_startup::<S>(dir, 50),
        "writer" => run_writer::<S>(dir),
        "check" => {
            run_check::<S>(dir);
            Ok(())
        }
        "roundtrip" => run_roundtrip::<S>(dir),
        other => Err(format!("unknown command {}", other)),
    };
    if let Err(e) = res {
        eprintln!("ERROR {}", e);
        std::process::exit(1);
    }
}
