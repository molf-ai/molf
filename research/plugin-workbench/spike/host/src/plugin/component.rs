//! The component transport: wasmtime, the WIT world, and the host functions
//! the plugin calls.
//!
//! Two things worth knowing about this file. The imports are implemented right
//! here, on the store's state — so "the plugin asked to run git" is an ordinary
//! Rust function call, and everything it did is recorded on the way through.
//! And the epoch deadline is set on every call, which is what lets a watchdog
//! on another thread stop a plugin that is not calling us at all.

use std::path::PathBuf;
use std::sync::Arc;

use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::plugin::port::{Answer, Interrupter, Port, PortError};
use crate::plugin::{convert, molf, Event, Plugin as PluginWorld};
use crate::ui::Tone;

use molf::plugin::host::{Host, Output};

pub struct State {
    ctx: WasiCtx,
    table: ResourceTable,
    /// Where the plugin's programs run.
    cwd: PathBuf,
    calls: Vec<String>,
    notices: Vec<(String, Tone)>,
    set_inputs: Vec<(String, String)>,
    /// Field values as the host knows them, attached to every action event.
    pub inputs: std::collections::HashMap<String, String>,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.ctx, table: &mut self.table }
    }
}

impl molf::plugin::ui::Host for State {}
impl molf::plugin::events::Host for State {}

impl Host for State {
    /// Run a program to completion, on the plugin's thread — never on the
    /// window's.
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

    fn notify(&mut self, text: String, level: crate::plugin::molf::plugin::ui::Tone) {
        self.notices.push((text, convert::tone(level)));
    }

    fn set_input(&mut self, id: String, value: String) {
        self.inputs.insert(id.clone(), value.clone());
        self.set_inputs.push((id, value));
    }
}

struct EpochInterrupter(Engine);

impl Interrupter for EpochInterrupter {
    fn interrupt(&self) {
        // The epoch moved: a call given one epoch traps immediately, wherever
        // it happens to be — including a loop that never calls the host.
        self.0.increment_epoch();
    }

    fn can_interrupt_running_call(&self) -> bool {
        true
    }
}

pub struct ComponentPort {
    engine: Engine,
    component: Component,
    linker: Linker<State>,
    store: Store<State>,
    plugin: PluginWorld,
    cwd: PathBuf,
}

impl ComponentPort {
    pub fn load(path: &std::path::Path, cwd: PathBuf) -> Result<Self, PortError> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        let engine =
            Engine::new(&config).map_err(|e| PortError::Broken(format!("engine: {e}")))?;

        let component = Self::compiled(&engine, path)?;

        let mut linker = Linker::<State>::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)
            .map_err(|e| PortError::Broken(format!("wasi: {e}")))?;
        PluginWorld::add_to_linker::<_, wasmtime::component::HasSelf<State>>(&mut linker, |s| s)
            .map_err(|e| PortError::Broken(format!("linker: {e}")))?;

        let (store, plugin) = Self::instantiate(&engine, &component, &linker, &cwd)?;
        Ok(Self { engine, component, linker, store, plugin, cwd })
    }

    /// Load the plugin, compiling it only when the cache misses.
    ///
    /// Compilation of this plugin costs ~85 ms, which is paid on every start
    /// and by every plugin. A compiled artefact is tied to the exact wasmtime
    /// build, so the cache key has to include it — otherwise an upgrade of the
    /// host would hand Cranelift's output to a runtime that no longer
    /// understands it.
    fn compiled(engine: &Engine, path: &std::path::Path) -> Result<Component, PortError> {
        let bytes = std::fs::read(path)
            .map_err(|e| PortError::Broken(format!("read {}: {e}", path.display())))?;

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&bytes, &mut hasher);
        let key = std::hash::Hasher::finish(&hasher);
        let cached = path.with_extension(format!("{key:016x}.cwasm"));

        if cached.exists() {
            // SAFETY: the file was produced by this very wasmtime build for
            // these very bytes; the key covers both.
            match unsafe { Component::deserialize_file(engine, &cached) } {
                Ok(component) => return Ok(component),
                // A stale or truncated cache is not an error worth reporting —
                // it is a reason to compile again.
                Err(_) => {
                    let _ = std::fs::remove_file(&cached);
                }
            }
        }

        let component = Component::new(engine, &bytes)
            .map_err(|e| PortError::Broken(format!("component {}: {e}", path.display())))?;
        if let Ok(serialized) = component.serialize() {
            let _ = std::fs::write(&cached, serialized);
        }
        Ok(component)
    }

    fn instantiate(
        engine: &Engine,
        component: &Component,
        linker: &Linker<State>,
        cwd: &PathBuf,
    ) -> Result<(Store<State>, PluginWorld), PortError> {
        let mut store = Store::new(
            engine,
            State {
                ctx: WasiCtxBuilder::new().build(),
                table: ResourceTable::new(),
                cwd: cwd.clone(),
                calls: Vec::new(),
                notices: Vec::new(),
                set_inputs: Vec::new(),
                inputs: std::collections::HashMap::new(),
            },
        );
        // One epoch of grace per call; the watchdog ticks it over when the
        // deadline passes.
        store.set_epoch_deadline(1);
        let plugin = PluginWorld::instantiate(&mut store, component, linker)
            .map_err(|e| PortError::Broken(format!("instantiate: {e}")))?;
        Ok((store, plugin))
    }

    /// Field values the host holds, to be attached to an action event.
    pub fn field_values(&self) -> Vec<crate::plugin::InputValue> {
        self.store
            .data()
            .inputs
            .iter()
            .map(|(id, value)| crate::plugin::InputValue { id: id.clone(), value: value.clone() })
            .collect()
    }

    pub fn set_field(&mut self, id: &str, value: &str) {
        self.store.data_mut().inputs.insert(id.to_string(), value.to_string());
    }
}

impl Port for ComponentPort {
    fn runtime_name(&self) -> &'static str {
        "wasmtime/component"
    }

    fn call(&mut self, event: &Event) -> Result<Answer, PortError> {
        {
            let data = self.store.data_mut();
            data.calls.clear();
            data.notices.clear();
            data.set_inputs.clear();
        }
        // The deadline is refreshed for every call: a plugin that answered
        // quickly last time gets the full budget again.
        self.store.set_epoch_deadline(1);

        let view = self
            .plugin
            .call_handle(&mut self.store, event)
            .map_err(|e| {
                let text = e.root_cause().to_string();
                if text.contains("interrupt") {
                    PortError::Interrupted
                } else {
                    PortError::Trap(text)
                }
            })?;

        let data = self.store.data_mut();
        Ok(Answer {
            panel: convert::panel(&view.panel),
            status: view.status.as_ref().map(convert::status),
            set_inputs: std::mem::take(&mut data.set_inputs),
            calls: std::mem::take(&mut data.calls),
            notices: std::mem::take(&mut data.notices),
        })
    }

    fn interrupter(&self) -> Arc<dyn Interrupter> {
        Arc::new(EpochInterrupter(self.engine.clone()))
    }

    fn restart(&mut self) -> Result<(), PortError> {
        let (store, plugin) =
            Self::instantiate(&self.engine, &self.component, &self.linker, &self.cwd)?;
        self.store = store;
        self.plugin = plugin;
        Ok(())
    }
}
