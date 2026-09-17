// Spike: is a plugin viable as a plain long-lived program driven by ONE
// duplex channel, hosted by a SYNCHRONOUS wasmtime (no fibers, no async
// runtime, one OS thread per instance)?
//
// Questions:
//   T1 cost of one round trip through the channel
//   T2 can the host kill a guest parked in a blocking import (mailbox empty)
//   T3 ... parked in a long blocking host operation
//   T4 ... spinning in a counting loop (epoch), while an idle guest never traps
//   T5 do several instances of the same .wasm run in parallel on real threads
//   T6 cost of one more instance
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxView, WasiView};

#[derive(Clone, Copy, PartialEq)]
enum Stop {
    No,
    Graceful, // channel closed: the guest sees an error and may exit cleanly
    Kill,     // supervisor kill: the import traps, the guest unwinds
}

struct MailState {
    inbox: VecDeque<String>,
    stop: Stop,
}

struct Mailbox {
    st: Mutex<MailState>,
    cv: Condvar,
    // Everything the guest sends leaves through here, so the host sees 100%
    // of what the plugin does without entering the guest.
    out: mpsc::Sender<String>,
}

impl Mailbox {
    fn post(&self, msg: &str) {
        self.st.lock().unwrap().inbox.push_back(msg.to_string());
        self.cv.notify_all();
    }
    fn stop(&self, how: Stop) {
        self.st.lock().unwrap().stop = how;
        self.cv.notify_all();
    }
}

struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    mail: Arc<Mailbox>,
    // How many epoch ticks a guest may run wasm code before it is considered hung.
    budget: u64,
}

impl WasiView for Ctx {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

fn link(engine: &Engine) -> Result<Linker<Ctx>> {
    let mut linker = Linker::<Ctx>::new(engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    let mut inst = linker.instance("molf:spike/host@0.1.0")?;

    inst.func_wrap(
        "recv",
        |mut store: wasmtime::StoreContextMut<'_, Ctx>, (): ()| {
            let (mail, budget) = {
                let c = store.data();
                (c.mail.clone(), c.budget)
            };
            let mut st = mail.st.lock().unwrap();
            loop {
                if st.stop == Stop::Kill {
                    // A trap from a host import unwinds the whole guest.
                    return Err(wasmtime::Error::msg("killed by supervisor"));
                }
                if st.stop == Stop::Graceful {
                    // Re-arm before handing control back to wasm.
                    store.set_epoch_deadline(budget);
                    return Ok((Err::<String, String>("closed".into()),));
                }
                if let Some(m) = st.inbox.pop_front() {
                    store.set_epoch_deadline(budget);
                    return Ok((Ok(m),));
                }
                st = mail.cv.wait(st).unwrap();
            }
        },
    )?;

    inst.func_wrap(
        "send",
        |store: wasmtime::StoreContextMut<'_, Ctx>, (msg,): (String,)| {
            let _ = store.data().mail.out.send(msg);
            Ok(())
        },
    )?;

    inst.func_wrap(
        "blocking-sleep",
        |mut store: wasmtime::StoreContextMut<'_, Ctx>, (ms,): (u32,)| {
            let (mail, budget) = {
                let c = store.data();
                (c.mail.clone(), c.budget)
            };
            let deadline = Instant::now() + Duration::from_millis(ms as u64);
            let mut st = mail.st.lock().unwrap();
            loop {
                if st.stop == Stop::Kill {
                    return Err(wasmtime::Error::msg("killed by supervisor"));
                }
                let now = Instant::now();
                if now >= deadline {
                    store.set_epoch_deadline(budget);
                    return Ok((Ok::<(), String>(()),));
                }
                let (g, _) = mail.cv.wait_timeout(st, deadline - now).unwrap();
                st = g;
            }
        },
    )?;
    Ok(linker)
}

struct Handle {
    mail: Arc<Mailbox>,
    from_guest: mpsc::Receiver<String>,
    join: std::thread::JoinHandle<(Result<()>, String)>,
}

fn spawn(engine: &Engine, comp: &Component, dir: &std::path::Path, budget: u64) -> Result<Handle> {
    let (tx, rx) = mpsc::channel();
    let mail = Arc::new(Mailbox {
        st: Mutex::new(MailState { inbox: VecDeque::new(), stop: Stop::No }),
        cv: Condvar::new(),
        out: tx,
    });
    let stdout = MemoryOutputPipe::new(1 << 16);
    let mut b = WasiCtx::builder();
    b.stdout(stdout.clone()).stderr(stdout.clone());
    b.preopened_dir(dir, "/data", FsPerms::ReadWrite)?;
    let ctx = Ctx {
        wasi: b.build(),
        table: ResourceTable::new(),
        limits: StoreLimitsBuilder::new().memory_size(64 << 20).build(),
        mail: mail.clone(),
        budget,
    };
    let engine = engine.clone();
    let comp = comp.clone();
    let join = std::thread::spawn(move || {
        let linker = link(&engine).unwrap();
        let mut store = Store::new(&engine, ctx);
        store.limiter(|c| &mut c.limits);
        store.set_epoch_deadline(budget);
        let r = (|| -> Result<()> {
            let cmd = Command::instantiate(&mut store, &comp, &linker)?;
            let _ = cmd.wasi_cli_run().call_run(&mut store)?;
            Ok(())
        })();
        let log = String::from_utf8_lossy(&stdout.contents()).to_string();
        (r, log)
    });
    Ok(Handle { mail, from_guest: rx, join })
}

fn main() -> Result<()> {
    let mut cfg = Config::new();
    cfg.epoch_interruption(true);
    let engine = Engine::new(&cfg)?;
    let wasm = std::env::args().nth(1).expect("path to guest.wasm");
    let comp = Component::from_file(&engine, &wasm)?;
    let dir = std::env::temp_dir().join("molf-vspike2-data");
    std::fs::create_dir_all(&dir)?;
    let engine2 = engine.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(20));
        engine2.increment_epoch();
    });

    // Same supervision as the free spike: 20 ms per tick, 25 ticks (500 ms)
    // of wasm between imports, deadline re-armed on every return from recv.
    let h = spawn(&engine, &comp, &dir, 25)?;
    h.mail.post("ping");
    assert_eq!(h.from_guest.recv()?, "pong");

    let burn_ms: u64 = std::env::args().nth(2).map(|s| s.parse().unwrap()).unwrap_or(200);
    let rounds = 25u32;
    let t = Instant::now();
    for _ in 0..rounds {
        h.mail.post(&format!("burn {burn_ms}"));
    }
    let mut ok = 0;
    let mut trapped = false;
    for _ in 0..rounds {
        match h.from_guest.recv_timeout(Duration::from_secs(30)) {
            Ok(m) if m == "burned" => ok += 1,
            Ok(m) => println!("unexpected {m}"),
            Err(_) => { trapped = true; break; }
        }
    }
    println!(
        "BURN: {rounds} messages x {burn_ms} ms of guest CPU each: answered {ok}, wall {:?}, trapped={trapped}",
        t.elapsed()
    );
    h.mail.post("ping");
    println!(
        "still alive after burning ~{} s of CPU: {:?}",
        rounds as u64 * burn_ms / 1000,
        h.from_guest.recv_timeout(Duration::from_secs(5))
    );
    h.mail.stop(Stop::Graceful);
    let (r, log) = h.join.join().unwrap();
    println!("run result: {:?}; guest log tail: {:?}", r.map(|_| ()), log.lines().last());
    Ok(())
}
