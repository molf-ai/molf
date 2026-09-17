//! Sync host for wasi:http. No tokio runtime is created by this binary on
//! purpose: the question is whether wasmtime-wasi's ambient runtime suffices.
use anyhow::{Result, anyhow};
use std::time::Instant;
use wasmtime::{
    Config, Engine, Store,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};
use wasmtime_wasi_http::{WasiHttpCtx, WasiHttpCtxView, WasiHttpHooks, WasiHttpView};

struct Hooks {
    allow: Vec<String>,
}
impl WasiHttpHooks for Hooks {
    fn send_request(
        &mut self,
        request: http::Request<wasmtime_wasi_http::WasiBody>,
        options: Option<wasmtime_wasi_http::RequestOptions>,
        _fut: Box<dyn Future<Output = wasmtime_wasi_http::Result<()>> + Send>,
    ) -> Box<
        dyn Future<
                Output = wasmtime_wasi_http::Result<(
                    http::Response<wasmtime_wasi_http::WasiBody>,
                    Box<dyn Future<Output = wasmtime_wasi_http::Result<()>> + Send>,
                )>,
            > + Send,
    > {
        let host = request.uri().host().unwrap_or("").to_string();
        eprintln!("HOST-HOOK send_request host={host} uri={} opts={options:?}", request.uri());
        if !self.allow.is_empty() && !self.allow.iter().any(|a| a == &host) {
            eprintln!("HOST-HOOK denied by allowlist: {host}");
            return Box::new(async move {
                Err(wasmtime_wasi_http::Error::HttpRequestDenied)
            });
        }
        // The host clamps what the guest asked for: no request may hang forever.
        let mut o = options.unwrap_or_default();
        let cap = std::time::Duration::from_millis(500);
        o.connect_timeout = Some(o.connect_timeout.unwrap_or(cap).min(cap));
        o.first_byte_timeout = Some(o.first_byte_timeout.unwrap_or(cap).min(cap));
        let options = Some(o);
        eprintln!("HOST-HOOK clamped options -> {options:?}");
        Box::new(async move {
            use http_body_util::BodyExt;
            let (res, io) = wasmtime_wasi_http::default_send_request(request, options).await?;
            Ok((
                res.map(BodyExt::boxed_unsync),
                Box::new(io) as Box<dyn Future<Output = _> + Send>,
            ))
        })
    }
}

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    http: WasiHttpCtx,
    hooks: Hooks,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}
impl WasiHttpView for State {
    fn http(&mut self) -> WasiHttpCtxView<'_> {
        WasiHttpCtxView { ctx: &mut self.http, table: &mut self.table, hooks: &mut self.hooks }
    }
}

fn threads() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Threads:"))
                .and_then(|l| l.split_whitespace().nth(1).map(|n| n.to_string()))
        })
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let wasm = args.next().ok_or_else(|| anyhow!("usage: host-http <wasm> [url] [--allow host]"))?;
    let rest: Vec<String> = args.collect();
    let mut guest_args: Vec<String> = Vec::new();
    let mut allow = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "--allow" {
            allow.push(rest[i + 1].clone());
            i += 2;
        } else {
            guest_args.push(rest[i].clone());
            i += 1;
        }
    }

    println!("threads before engine: {}", threads());
    let t0 = Instant::now();
    let mut config = Config::new();
    config.async_support(false);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, &wasm)?;
    let mut linker: Linker<State> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    wasmtime_wasi_http::p2::add_only_http_to_linker_sync(&mut linker)?;

    let mut builder = WasiCtxBuilder::new();
    builder.inherit_stdout().inherit_stderr();
    builder.arg("guest");
    for a in &guest_args {
        builder.arg(a);
    }
    let mut store = Store::new(
        &engine,
        State {
            wasi: builder.build(),
            table: ResourceTable::new(),
            http: WasiHttpCtx::new(),
            hooks: Hooks { allow },
        },
    );
    let setup = t0.elapsed();
    println!("threads after linker: {}", threads());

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
        Err(e) => println!("HOST-TRAP {e:?}"),
    }
    Ok(())
}
