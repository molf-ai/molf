//! The host side of plugin settings.
//!
//! The question is not whether a plugin can read a value — of course it can —
//! but which shape costs less and which one a plugin author can misuse. So the
//! host implements both and measures them against each other.

use std::time::Instant;

use anyhow::{Context, Result};
use molf_settings::{Layer, Settings};
use wasmtime::{
    Config, Engine, Store,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({ world: "plugin", path: "../wit" });

struct Host {
    wasi: WasiCtx,
    table: ResourceTable,
    /// The plugin's own section, and nothing else. A plugin cannot ask for a
    /// path outside it because the path it sends is relative.
    section: serde_json::Value,
    calls: usize,
}

impl WasiView for Host {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl Host {
    /// The path a plugin sends is relative to its own section, so walking it
    /// can never leave that section. There is no permission check here because
    /// there is nothing to check: the wider path cannot be expressed.
    fn lookup(&mut self, path: &str) -> Option<&serde_json::Value> {
        self.calls += 1;
        let mut current = &self.section;
        for part in path.split('.') {
            current = current.get(part)?;
        }
        Some(current)
    }
}

impl molf::settings::config::Host for Host {
    fn get_string(&mut self, path: String) -> Option<String> {
        self.lookup(&path)?.as_str().map(str::to_string)
    }

    fn get_bool(&mut self, path: String) -> Option<bool> {
        self.lookup(&path)?.as_bool()
    }

    fn get_number(&mut self, path: String) -> Option<f64> {
        self.lookup(&path)?.as_f64()
    }

    fn get_json(&mut self, path: String) -> Option<String> {
        let value = self.lookup(&path)?.clone();
        serde_json::to_string(&value).ok()
    }
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("usage: host <plugin.wasm>")?;

    // The same three layers the application would read.
    let mut settings = Settings::load(&[
        (Layer::Default, include_str!("../../config/default.json")),
        (Layer::User, include_str!("../../config/user.json")),
        (Layer::Project, include_str!("../../config/project.json")),
    ]);
    let section = settings.plugin("scm").cloned().unwrap_or(serde_json::Value::Null);
    println!("настройки плагина из слоёв: {section}");

    let mut config = Config::new();
    config.wasm_component_model(true);
    let engine = Engine::new(&config)?;

    let started = Instant::now();
    let component = Component::from_file(&engine, &path)?;
    println!("компиляция компонента: {:.1} мс", started.elapsed().as_secs_f64() * 1000.0);

    let mut linker = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    Plugin::add_to_linker::<_, wasmtime::component::HasSelf<Host>>(&mut linker, |state| state)?;

    let mut store = Store::new(
        &engine,
        Host {
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            section: section.clone(),
            calls: 0,
        },
    );

    let started = Instant::now();
    let plugin = Plugin::instantiate(&mut store, &component, &linker)?;
    println!("инстанцирование: {:.3} мс", started.elapsed().as_secs_f64() * 1000.0);

    // Push: the host hands over the whole section.
    let text = serde_json::to_string(&section)?;
    let answer = plugin.call_configure(&mut store, &text)?;
    println!("push (хост отдал секцию): {answer}");

    // Pull: the plugin asks for one key.
    let answer = plugin.call_describe(&mut store)?;
    println!("pull (плагин спросил ключ): {answer}");

    let rounds = 10_000;

    let started = Instant::now();
    for _ in 0..rounds {
        std::hint::black_box(plugin.call_configure(&mut store, &text)?);
    }
    let push = started.elapsed().as_secs_f64() * 1000.0 / rounds as f64;

    let started = Instant::now();
    for _ in 0..rounds {
        std::hint::black_box(plugin.call_describe(&mut store)?);
    }
    let pull = started.elapsed().as_secs_f64() * 1000.0 / rounds as f64;

    println!("push: {push:.4} мс на вызов · pull: {pull:.4} мс на вызов");
    println!("хост-функция вызвана {} раз", store.data().calls);
    Ok(())
}
