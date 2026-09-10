//! Real component calls and real child processes; no GUI or network simulation.
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
use wasmtime::{
    Config, Engine, Store,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({ path: "../wit", world: "probe" });
use molf::lifecycle_probe::{host, types::*};

struct View {
    owner: u64,
    epoch: u64,
    root: String,
    field_revision: u64,
    draft: String,
}
struct Task {
    root: String,
    cancelled: Arc<AtomicBool>,
}
struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    views: BTreeMap<u64, View>,
    tasks: BTreeMap<u64, Task>,
    next_operation: u64,
    tx: SyncSender<Completion>,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}
impl molf::lifecycle_probe::types::Host for State {}

fn child(delay: u32, root: &str, cancelled: &AtomicBool) -> Result<String, String> {
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["--worker", &delay.to_string(), root])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    loop {
        if cancelled.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        // Polling exists only while this bounded fixture process is running.
        std::thread::sleep(Duration::from_millis(1));
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("worker failed".into());
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}

impl host::Host for State {
    fn start(&mut self, task: u64, delay_ms: u32) -> Result<u64, String> {
        let task = self.tasks.get(&task).ok_or("unknown task")?;
        if task.cancelled.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        self.next_operation += 1;
        let id = self.next_operation;
        let root = task.root.clone();
        let cancelled = task.cancelled.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let output = child(delay_ms, &root, &cancelled);
            let _ = tx.send(Completion {
                operation: id,
                output,
            });
        });
        Ok(id)
    }

    fn blocking(&mut self, task: u64, delay_ms: u32) -> Result<String, String> {
        let task = self.tasks.get(&task).ok_or("unknown task")?;
        child(delay_ms, &task.root, &task.cancelled)
    }
}

struct Run {
    store: Store<State>,
    plugin: Probe,
    rx: Receiver<Completion>,
    rejected_clears: usize,
}
impl Run {
    fn new(engine: &Engine, component: &Component) -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel(64);
        let mut store = Store::new(
            engine,
            State {
                wasi: WasiCtxBuilder::new().build(),
                table: ResourceTable::new(),
                views: BTreeMap::new(),
                tasks: BTreeMap::new(),
                next_operation: 0,
                tx,
            },
        );
        let mut linker = Linker::new(engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        Probe::add_to_linker::<_, wasmtime::component::HasSelf<State>>(&mut linker, |s| s)?;
        let plugin = Probe::instantiate(&mut store, component, &linker)?;
        Ok(Self {
            store,
            plugin,
            rx,
            rejected_clears: 0,
        })
    }

    fn call(&mut self, event: Event) -> Result<Answer> {
        let answer = self.plugin.call_handle(&mut self.store, &event)?;
        for clear in &answer.clears {
            match self.store.data_mut().views.get_mut(&clear.view) {
                Some(view)
                    if view.epoch == clear.epoch && view.field_revision == clear.field_revision =>
                {
                    view.draft.clear();
                    view.field_revision += 1;
                }
                _ => self.rejected_clears += 1,
            }
        }
        for id in &answer.finished {
            self.store.data_mut().tasks.remove(id);
        }
        Ok(answer)
    }

    fn mount(&mut self, view: u64, owner: u64, epoch: u64, root: &str) -> Result<()> {
        self.store.data_mut().views.insert(
            view,
            View {
                owner,
                epoch,
                root: root.into(),
                field_revision: 1,
                draft: "draft".into(),
            },
        );
        self.call(Event::Context(Context {
            view,
            epoch,
            root: root.into(),
        }))?;
        Ok(())
    }

    fn accept(&mut self, owner: u64, action: &Action) -> Result<(), &'static str> {
        let view = self
            .store
            .data()
            .views
            .get(&action.view)
            .ok_or("missing view")?;
        if view.owner != owner {
            return Err("wrong owner");
        }
        if view.epoch != action.epoch {
            return Err("stale context");
        }
        if self.store.data().tasks.contains_key(&action.task) {
            return Err("duplicate task");
        }
        let root = view.root.clone();
        self.store.data_mut().tasks.insert(
            action.task,
            Task {
                root,
                cancelled: Arc::new(AtomicBool::new(false)),
            },
        );
        Ok(())
    }

    fn finish(&mut self) -> Result<Answer> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut answer = self.call(Event::Ping)?;
        while !self.store.data().tasks.is_empty() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let completion = self.rx.recv_timeout(remaining)?;
            answer = self.call(Event::Done(completion))?;
        }
        Ok(answer)
    }
}

fn action(task: u64, view: u64, epoch: u64, delay_ms: u32) -> Action {
    Action {
        task,
        view,
        epoch,
        field_revision: 1,
        delay_ms,
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--worker") {
        std::thread::sleep(Duration::from_millis(args[2].parse()?));
        print!("{}", args[3]);
        return Ok(());
    }
    let mut config = Config::new();
    config.parallel_compilation(false);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, args.get(1).expect("guest component path"))?;
    let mut baseline = Vec::new();
    let mut background = Vec::new();
    let mut second_view = Vec::new();
    for _ in 0..12 {
        let mut run = Run::new(&engine, &component)?;
        run.mount(1, 10, 1, "repo-a")?;
        let a = action(1, 1, 1, 100);
        run.accept(10, &a).unwrap();
        let now = Instant::now();
        run.call(Event::Blocking(a))?;
        baseline.push(now.elapsed().as_secs_f64() * 1000.0);
        // The baseline fixture does not emit task completion.
        run.store.data_mut().tasks.clear();

        let mut run = Run::new(&engine, &component)?;
        run.mount(1, 10, 1, "repo-a")?;
        // Two views deliberately share one transport owner: GUI != window.
        run.mount(2, 10, 1, "repo-b")?;
        let a = action(1, 1, 1, 100);
        run.accept(10, &a).unwrap();
        let now = Instant::now();
        run.call(Event::Start(a))?;
        background.push(now.elapsed().as_secs_f64() * 1000.0);
        let now = Instant::now();
        run.mount(2, 10, 2, "repo-c")?;
        second_view.push(now.elapsed().as_secs_f64() * 1000.0);
        let answer = run.finish()?;
        ensure!(
            answer
                .panels
                .iter()
                .any(|p| p.view == 1 && p.root == "repo-a" && p.value == "repo-a")
        );
        ensure!(
            answer
                .panels
                .iter()
                .any(|p| p.view == 2 && p.root == "repo-c" && p.value.is_empty())
        );
        ensure!(run.store.data().views[&2].draft == "draft");
    }

    // A completion for the old context must not clear a new project's draft.
    let mut run = Run::new(&engine, &component)?;
    run.mount(1, 10, 1, "repo-a")?;
    let a = action(1, 1, 1, 30);
    ensure!(run.accept(11, &a) == Err("wrong owner"));
    run.accept(10, &a).unwrap();
    run.call(Event::Start(a))?;
    run.mount(1, 10, 2, "repo-b")?;
    let answer = run.finish()?;
    ensure!(answer.panels[0].value.is_empty());
    ensure!(run.store.data().views[&1].draft == "draft" && run.rejected_clears == 1);
    ensure!(run.accept(10, &action(2, 1, 1, 1)) == Err("stale context"));

    // Even within one context, typing after Submit must survive the old result.
    let mut run = Run::new(&engine, &component)?;
    run.mount(1, 10, 1, "repo-a")?;
    let a = action(1, 1, 1, 30);
    run.accept(10, &a).unwrap();
    run.call(Event::Start(a))?;
    run.store
        .data_mut()
        .views
        .get_mut(&1)
        .unwrap()
        .field_revision = 2;
    run.finish()?;
    ensure!(run.store.data().views[&1].draft == "draft" && run.rejected_clears == 1);

    // Host cancellation is independent of the guest event queue.
    let mut run = Run::new(&engine, &component)?;
    run.mount(1, 10, 1, "repo-a")?;
    let a = action(1, 1, 1, 2000);
    run.accept(10, &a).unwrap();
    run.call(Event::Start(a))?;
    std::thread::sleep(Duration::from_millis(10));
    let now = Instant::now();
    run.store.data().tasks[&1]
        .cancelled
        .store(true, Ordering::Release);
    run.finish()?;
    let cancellation_ms = now.elapsed().as_secs_f64() * 1000.0;
    ensure!(run.store.data().views[&1].draft == "draft");

    // Closing the view removes the presentation, not an accepted user operation.
    let mut run = Run::new(&engine, &component)?;
    run.mount(1, 10, 1, "repo-a")?;
    let a = action(1, 1, 1, 30);
    run.accept(10, &a).unwrap();
    run.call(Event::Start(a))?;
    run.store.data_mut().views.remove(&1);
    run.call(Event::Close(1))?;
    let answer = run.finish()?;
    ensure!(answer.panels.is_empty() && run.rejected_clears == 1);
    run.mount(3, 20, 1, "repo-a")?;
    ensure!(run.call(Event::Ping)?.panels[0].value == "repo-a");

    for (name, mut values) in [
        ("blocking", baseline),
        ("background_accept", background),
        ("second_view_while_running", second_view),
    ] {
        values.sort_by(f64::total_cmp);
        println!(
            "{name}: n={} min_ms={:.3} median_ms={:.3} max_ms={:.3}",
            values.len(),
            values[0],
            values[values.len() / 2],
            values[values.len() - 1]
        );
    }
    println!("cancellation_ms={cancellation_ms:.3}");
    println!(
        "PASS: two views, captured context, field revision, owner check, stale action, cancellation, closed view"
    );
    Ok(())
}
