use rquickjs::{Context, Runtime};
use std::time::{Duration, Instant};

fn main() {
    // 1. Plain OS thread, synchronous Runtime/Context, manual job-queue draining loop.
    //    No tokio, no async-std, no executor of any kind.
    let handle = std::thread::spawn(|| {
        let rt = Runtime::new().unwrap();
        rt.set_memory_limit(16 * 1024 * 1024); // 16 MiB
        rt.set_max_stack_size(256 * 1024); // default, explicit for clarity

        let start = Instant::now();
        rt.set_interrupt_handler(Some(Box::new(move || start.elapsed() > Duration::from_millis(200))));

        let ctx = Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            // Promise creates a queued microtask job; we drain it manually.
            let result: rquickjs::Result<rquickjs::Value> = ctx.eval(
                r#"
                let x = 21 * 2;
                x
                "#,
            );
            match result {
                Ok(v) => println!("sync eval ok: {:?}", v.as_int()),
                Err(e) => println!("sync eval error: {e}"),
            }

            let promise_setup: rquickjs::Result<()> = ctx.eval(
                r#"
                globalThis.__done = false;
                Promise.resolve(1).then(v => { globalThis.__done = v + 1; });
                "#,
            );
            promise_setup.unwrap();
        });

        // Manual job-queue draining -- no async runtime involved.
        let mut drained = 0;
        while rt.is_job_pending() {
            match rt.execute_pending_job() {
                Ok(_) => drained += 1,
                Err(e) => {
                    println!("job error: {e:?}");
                    break;
                }
            }
        }
        println!("drained {drained} pending jobs manually");

        ctx.with(|ctx| {
            let done: rquickjs::Result<i32> = ctx.eval("globalThis.__done");
            println!("promise result after manual drain: {:?}", done);
        });

        // 2. Prove the interrupt handler actually fires on a hot loop, using an
        //    uncatchable exception (per docs.rs), from a *different* interrupt handler
        //    with a very short deadline.
        let start2 = Instant::now();
        rt.set_interrupt_handler(Some(Box::new(move || start2.elapsed() > Duration::from_millis(50))));
        ctx.with(|ctx| {
            let hang: rquickjs::Result<()> = ctx.eval("for(;;) {}");
            match hang {
                Ok(_) => println!("hang loop returned Ok (unexpected)"),
                Err(e) => println!("hang loop interrupted after ~50ms: {e}"),
            }
        });
        println!("interrupt test took {:?}", start2.elapsed());

        // 3. Prove memory limit triggers a JS-level exception during execution (not process abort),
        //    and check whether JS try/catch can actually catch it (unlike the uncatchable interrupt).
        let rt2 = Runtime::new().unwrap();
        rt2.set_memory_limit(4 * 1024 * 1024); // 4 MiB - enough for Context::full, too small for the loop
        let ctx2 = Context::full(&rt2).unwrap();
        ctx2.with(|ctx| {
            let big: rquickjs::Result<rquickjs::Value> = ctx.eval(
                r#"
                let caught = null;
                try {
                    let arr = [];
                    for (let i = 0; i < 10_000_000; i++) { arr.push(new Array(1000).fill(i)); }
                } catch (e) {
                    caught = "" + e;
                }
                caught
                "#,
            );
            match big {
                Ok(v) => println!("allocation loop: try/catch result = {:?}", v.as_string().map(|s| s.to_string())),
                Err(e) => println!("allocation loop failed at the Rust/eval boundary (uncaught by JS try/catch): {e}"),
            }
        });
        println!("process still alive after memory-limit exception");
    });
    handle.join().unwrap();
}
