//! The host side of the experiment: load a plugin component, answer its calls,
//! ask it for a panel, and time the round trip.
//!
//! Everything the plugin can do arrives here as a generated trait — there is no
//! hand-written protocol, no allocator and no bytes in linear memory.

use std::time::Instant;

use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../wit",
    world: "plugin",
});

use molf::plugin::host::{Host, Output};
use molf::plugin::ui::{Kind, Snapshot, Tone};
use molf::plugin::events::{ActionEvent, ExpandEvent, RowEvent, ToggleEvent};

struct State {
    ctx: WasiCtx,
    table: ResourceTable,
    /// Where the plugin's programs are run.
    cwd: std::path::PathBuf,
    /// What the plugin asked for, in order — the audit trail we get for free.
    calls: Vec<String>,
    /// Input fields, owned by the host: the plugin describes them and reads
    /// their values from events, but never holds the buffer.
    inputs: std::collections::HashMap<String, String>,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.ctx, table: &mut self.table }
    }
}

// Interfaces that carry only types still need an (empty) implementation.
impl molf::plugin::ui::Host for State {}
impl molf::plugin::events::Host for State {}

impl Host for State {
    fn run(&mut self, program: String, args: Vec<String>) -> Result<Output, String> {
        self.calls.push(format!("run {program} {}", args.join(" ")));
        let out = std::process::Command::new(&program)
            .args(&args)
            .current_dir(&self.cwd)
            .output()
            .map_err(|e| e.to_string())?;
        Ok(Output {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn notify(&mut self, text: String, level: Tone) {
        self.calls.push(format!("notify {level:?}: {text}"));
    }

    /// The input buffer belongs to the host; this is the plugin's only way to
    /// touch it.
    fn set_input(&mut self, id: String, value: String) {
        self.calls.push(format!("set-input {id} = {value:?}"));
        self.inputs.insert(id, value);
    }
}

/// Print the arena as a tree, so a human can see what the plugin described.
fn draw(snap: &Snapshot, idx: u32, depth: usize) {
    let node = &snap.nodes[idx as usize];
    let pad = "  ".repeat(depth);
    match &node.kind {
        Kind::Stack(s) => println!("{pad}stack {:?} gap={:?} border={:?}", s.dir, s.gap, s.border),
        Kind::Label(t) => println!("{pad}«{}» {:?} {:?}", t.value, t.role, t.tone),
        Kind::Glyph((i, t)) => println!("{pad}glyph {i:?} {t:?}"),
        Kind::Divider => println!("{pad}———"),
        Kind::Press(b) => match (&b.label, &b.glyph) {
            (Some(l), _) => println!("{pad}[{}] «{l}»", b.id),
            (None, g) => println!("{pad}[{}] {g:?}", b.id),
        },
        Kind::Item(r) => {
            let check = match r.checked {
                Some(true) => "[x] ",
                Some(false) => "[ ] ",
                None => "",
            };
            let open = if r.expandable {
                if r.open { "v " } else { "> " }
            } else {
                ""
            };
            let acts: Vec<&str> = r.actions.iter().map(|a| a.id.as_str()).collect();
            println!("{pad}{open}{check}row {} {:?}", r.id, acts);
        }
        Kind::Section(g) => {
            let acts: Vec<&str> = g.actions.iter().map(|a| a.id.as_str()).collect();
            println!("{pad}== {} ({}) {:?}", g.title, g.badge.unwrap_or(0), acts);
        }
        Kind::Field(f) => println!(
            "{pad}field {} placeholder={:?}",
            f.id,
            f.placeholder.as_deref().unwrap_or("")
        ),
    }
    for child in &node.children {
        draw(snap, *child, depth + 1);
    }
}

/// Resident memory of this process, in kilobytes.
fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

fn main() -> anyhow::Result<()> {
    let rss_start = rss_kb();
    let mut args = std::env::args().skip(1);
    let module = args.next().unwrap_or_else(|| "plugins/scm/plugin.wasm".into());
    let cwd = args.next().unwrap_or_else(|| ".".into());

    let mut config = Config::new();
    config.wasm_component_model(true);
    // Epochs are the only way to stop a guest that is not calling us: a plugin
    // spinning in its own loop has no other point where control comes back.
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;

    // The watchdog. It counts in wall-clock time, not in instructions, so the
    // threshold means the same thing on every machine.
    let deadline = std::time::Duration::from_millis(
        std::env::var("MOLF_DEADLINE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(3000),
    );
    {
        let engine = engine.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(deadline);
                engine.increment_epoch();
            }
        });
    }

    let compiled = Instant::now();
    let component = Component::from_file(&engine, &module)?;
    let compile_ms = compiled.elapsed().as_secs_f64() * 1000.0;

    let rss_compiled = rss_kb();

    let mut linker = Linker::<State>::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    Plugin::add_to_linker::<_, wasmtime::component::HasSelf<State>>(&mut linker, |s| s)?;

    let mut store = Store::new(
        &engine,
        State {
            ctx: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            cwd: std::path::PathBuf::from(&cwd),
            calls: Vec::new(),
            inputs: std::collections::HashMap::new(),
        },
    );

    // One epoch of grace per call; the watchdog ticks it over when the
    // deadline passes.
    store.set_epoch_deadline(1);

    let started = Instant::now();
    let plugin = Plugin::instantiate(&mut store, &component, &linker)?;
    let instantiate_ms = started.elapsed().as_secs_f64() * 1000.0;

    // A scripted session: activate, then the things a human would do.
    let round = Instant::now();
    let view = match plugin.call_handle(&mut store, &Event::Activate) {
        Ok(view) => view,
        Err(err) => {
            // A hung plugin is a marked panel, not a frozen application.
            println!(
                "плагин остановлен через {:.2} мс: {}",
                round.elapsed().as_secs_f64() * 1000.0,
                err.root_cause()
            );
            return Ok(());
        }
    };
    let round_ms = round.elapsed().as_secs_f64() * 1000.0;

    /// The host attaches field values to every action event — the plugin has
    /// no other way to learn them.
    fn field_values(state: &State) -> Vec<molf::plugin::events::InputValue> {
        state
            .inputs
            .iter()
            .map(|(id, value)| molf::plugin::events::InputValue {
                id: id.clone(),
                value: value.clone(),
            })
            .collect()
    }

    // Ticking a file, opening a commit, staging a file — each is one round.
    let mut timings = Vec::new();
    let first_row = first_row_id(&view.panel);
    if let Some(row) = first_row.clone() {
        let t = Instant::now();
        plugin.call_handle(
            &mut store,
            &Event::Toggle(ToggleEvent { list_id: "changes".into(), row: row.clone(), checked: true }),
        )?;
        timings.push(("галочка на файле", t.elapsed().as_secs_f64() * 1000.0));
    }
    if let Some(sha) = first_commit_id(&view.panel) {
        let t = Instant::now();
        plugin.call_handle(
            &mut store,
            &Event::Expand(ExpandEvent { list_id: "commits".into(), row: sha, open: true }),
        )?;
        timings.push(("раскрытие коммита", t.elapsed().as_secs_f64() * 1000.0));
    }
    {
        let values = field_values(store.data());
        let t = Instant::now();
        plugin.call_handle(
            &mut store,
            &Event::Action(ActionEvent { id: "more-commits".into(), inputs: values }),
        )?;
        timings.push(("ещё коммитов", t.elapsed().as_secs_f64() * 1000.0));
    }
    // A round that changes nothing: the price of the border and of building
    // the panel, with no work outside.
    let idle = Instant::now();
    let idle_view = plugin.call_handle(&mut store, &Event::Select("noop".into()))?;
    let idle_ms = idle.elapsed().as_secs_f64() * 1000.0;
    println!(
        "круг без работы наружу: {idle_ms:.3} мс на {} узлов",
        idle_view.panel.nodes.len()
    );

    let values2 = field_values(store.data());
    let final_view = plugin.call_handle(
        &mut store,
        &Event::Action(ActionEvent { id: "refresh".into(), inputs: values2 }),
    )?;

    let rss_live = rss_kb();
    println!(
        "память: старт {:.1} МБ · после компиляции {:.1} МБ (+{:.1}) · после работы {:.1} МБ (+{:.1})",
        rss_start as f64 / 1024.0,
        rss_compiled as f64 / 1024.0,
        (rss_compiled - rss_start) as f64 / 1024.0,
        rss_live as f64 / 1024.0,
        (rss_live - rss_compiled) as f64 / 1024.0,
    );
    println!("компиляция {compile_ms:.1} мс · инстанцирование {instantiate_ms:.2} мс");
    println!("первый круг (ветка, статус, история) {round_ms:.2} мс");
    for (what, ms) in &timings {
        println!("  {what}: {ms:.3} мс");
    }
    println!("узлов в панели: {}", final_view.panel.nodes.len());
    if let Some(status) = &final_view.status {
        println!("полоса состояния: «{}» {:?}", status.text, status.tone);
    }
    println!("— что плагин просил —");
    for call in &store.data().calls {
        println!("  {call}");
    }
    println!("— панель —");
    draw(&final_view.panel, final_view.panel.root, 0);
    Ok(())
}

/// First row of a change list, to script a click on it.
fn first_row_id(snap: &Snapshot) -> Option<String> {
    snap.nodes.iter().find_map(|n| match &n.kind {
        Kind::Item(r) if r.id.starts_with('u') || r.id.starts_with('s') => Some(r.id.clone()),
        _ => None,
    })
}

/// First expandable row — a commit.
fn first_commit_id(snap: &Snapshot) -> Option<String> {
    snap.nodes.iter().find_map(|n| match &n.kind {
        Kind::Item(r) if r.expandable => Some(r.id.clone()),
        _ => None,
    })
}
