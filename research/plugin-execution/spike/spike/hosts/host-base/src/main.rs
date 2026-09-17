//! Same shape as host-http, minus wasi:http. Used only for binary-size baseline
//! and for the sockets experiment (--net turns wasi:sockets on).
use anyhow::{Result, anyhow};
use std::time::Instant;
use wasmtime::{
    Config, Engine, Store,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

fn threads() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("Threads:")).and_then(|l| {
                l.split_whitespace().nth(1).map(|n| n.to_string())
            })
        })
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let net = args.iter().any(|a| a == "--net");
    args.retain(|a| a != "--net");
    let allow_port = args
        .iter()
        .position(|a| a == "--only-port")
        .map(|i| args[i + 1].parse::<u16>().unwrap());
    if let Some(i) = args.iter().position(|a| a == "--only-port") {
        args.drain(i..i + 2);
    }
    let wasm = args.first().cloned().ok_or_else(|| anyhow!("usage: host-base <wasm> [args..] [--net]"))?;

    // Can the embedder confine wasmtime-wasi's tokio use to one thread by
    // entering its own current_thread runtime?
    let _guard = if args.iter().any(|a| a == "--tokio-current") {
        let rt = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread().enable_all().build()?,
        ));
        println!("entering a current_thread tokio runtime");
        Some(rt.enter())
    } else {
        None
    };
    args.retain(|a| a != "--tokio-current");
    println!("threads before engine: {}", threads());
    let t0 = Instant::now();
    let engine = Engine::new(&Config::new())?;
    let component = Component::from_file(&engine, &wasm)?;
    let mut linker: Linker<State> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

    let mut builder = WasiCtxBuilder::new();
    builder.inherit_stdout().inherit_stderr().arg("guest");
    for a in args.iter().skip(1) {
        builder.arg(a);
    }
    if net {
        // inherit_network() only installs a permissive socket_addr_check;
        // tcp/udp/dns are separate switches and default to false.
        builder
            .inherit_network()
            .allow_tcp(true)
            .allow_udp(true)
            .allow_ip_name_lookup(true);
    }
    if let Some(only) = &allow_port {
        let only = *only;
        builder
            .socket_addr_check(move |addr, use_| {
                let ok = match use_ {
                    wasmtime_wasi::sockets::SocketAddrUse::TcpConnect => addr.port() == only,
                    _ => true,
                };
                eprintln!("HOST socket_addr_check {addr} {use_:?} -> {ok}");
                Box::pin(async move { ok })
            })
            .allow_tcp(true)
            .allow_udp(true)
            .allow_ip_name_lookup(true);
    }
    let mut store = Store::new(&engine, State { wasi: builder.build(), table: ResourceTable::new() });
    let setup = t0.elapsed();
    println!("threads after linker: {} (net={net})", threads());

    let t1 = Instant::now();
    let cmd = Command::instantiate(&mut store, &component, &linker)?;
    let inst = t1.elapsed();
    let t2 = Instant::now();
    let r = cmd.wasi_cli_run().call_run(&mut store);
    let run = t2.elapsed();
    println!("threads after run: {}", threads());
    println!("setup={setup:?} instantiate={inst:?} run={run:?}");
    match r {
        Ok(Ok(())) => println!("HOST-OK"),
        Ok(Err(())) => println!("HOST-GUEST-FAILED"),
        Err(e) => println!("HOST-TRAP {e}"),
    }
    Ok(())
}
