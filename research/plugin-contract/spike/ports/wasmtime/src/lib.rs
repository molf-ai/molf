//! The wasmtime transport.
//!
//! The plugin module is loaded **with not a single import**: no linker is
//! needed here, an empty slice goes into `Instance::new`. That is the sandbox
//! audit itself — not "we checked that it does not reach for files" but "it
//! has nothing to reach for them with". Everything the plugin needs from
//! outside it asks for as an effect and receives with the next event.
//!
//! Interruption is done with epochs. The `interrupt()` handle increments the
//! engine's epoch, and a call whose deadline is set to one epoch traps
//! immediately — **from any point**, an empty infinite loop included. What
//! matters is that the handle is pulled by another thread: the plugin itself
//! is busy at that moment.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use molf_contract::{Event, Response};
use molf_runtime::port::{Interrupter, Port, PortError};
use wasmtime::{Engine, Instance, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

/// The plugin's memory cap. Not "to be frugal" but so that a plugin that has
/// run wild hits a wall before the machine does.
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

struct State {
    limits: StoreLimits,
}

pub struct WasmtimePort {
    engine: Engine,
    module: Module,
    path: PathBuf,
    store: Store<State>,
    memory: Memory,
    handle: TypedFunc<(u32, u32), u64>,
    alloc: TypedFunc<u32, u32>,
}

struct EpochInterrupter(Engine);

impl Interrupter for EpochInterrupter {
    fn interrupt(&self) {
        // The epoch has been incremented — a call that was given one epoch
        // traps immediately, wherever it happens to be.
        self.0.increment_epoch();
    }

    fn can_interrupt_running_call(&self) -> bool {
        true
    }
}

impl WasmtimePort {
    pub fn load(path: &Path) -> Result<Self, PortError> {
        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true);
        let engine =
            Engine::new(&config).map_err(|e| PortError::Broken(format!("engine: {e}")))?;
        let module = Module::from_file(&engine, path)
            .map_err(|e| PortError::Broken(format!("module {}: {e}", path.display())))?;
        let (store, memory, handle, alloc) = Self::instantiate(&engine, &module)?;
        Ok(Self {
            engine,
            module,
            path: path.to_path_buf(),
            store,
            memory,
            handle,
            alloc,
        })
    }

    fn instantiate(
        engine: &Engine,
        module: &Module,
    ) -> Result<(Store<State>, Memory, TypedFunc<(u32, u32), u64>, TypedFunc<u32, u32>), PortError>
    {
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).build();
        let mut store = Store::new(engine, State { limits });
        store.limiter(|s| &mut s.limits);
        store.set_epoch_deadline(1);

        // The empty slice of imports is not a simplification but a claim:
        // the module has none.
        let instance = Instance::new(&mut store, module, &[])
            .map_err(|e| PortError::Broken(format!("instantiation: {e}")))?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| PortError::Broken("plugin exposes no memory".into()))?;
        let handle = instance
            .get_typed_func::<(u32, u32), u64>(&mut store, "molf_handle")
            .map_err(|e| PortError::Broken(format!("molf_handle: {e}")))?;
        let alloc = instance
            .get_typed_func::<u32, u32>(&mut store, "molf_alloc")
            .map_err(|e| PortError::Broken(format!("molf_alloc: {e}")))?;
        Ok((store, memory, handle, alloc))
    }
}

impl Port for WasmtimePort {
    fn runtime_name(&self) -> &'static str {
        "wasmtime"
    }

    fn call(&mut self, event: &Event) -> Result<Response, PortError> {
        let payload = serde_json::to_vec(event)
            .map_err(|e| PortError::BadResponse(format!("event: {e}")))?;

        // The deadline is one epoch from the current one. The watchdog will
        // increment it if the plugin thinks for longer than it was given.
        self.store.set_epoch_deadline(1);

        let len = payload.len() as u32;
        let ptr = self
            .alloc
            .call(&mut self.store, len)
            .map_err(|e| classify(&e))?;
        self.memory
            .write(&mut self.store, ptr as usize, &payload)
            .map_err(|e| PortError::Broken(format!("writing to memory: {e}")))?;

        let packed = self
            .handle
            .call(&mut self.store, (ptr, len))
            .map_err(|e| classify(&e))?;

        let out_ptr = (packed >> 32) as usize;
        let out_len = (packed & 0xffff_ffff) as usize;
        if out_len == 0 {
            return Ok(Response::empty());
        }
        if out_len > molf_contract::limits::MAX_MESSAGE_BYTES {
            return Err(PortError::BadResponse(format!(
                "answer is {out_len} B, cap is {} B",
                molf_contract::limits::MAX_MESSAGE_BYTES
            )));
        }
        let mut buf = vec![0u8; out_len];
        self.memory
            .read(&self.store, out_ptr, &mut buf)
            .map_err(|e| PortError::Broken(format!("reading memory: {e}")))?;
        serde_json::from_slice(&buf).map_err(|e| PortError::BadResponse(e.to_string()))
    }

    fn interrupter(&self) -> Arc<dyn Interrupter> {
        Arc::new(EpochInterrupter(self.engine.clone()))
    }

    fn restart(&mut self) -> Result<(), PortError> {
        let (store, memory, handle, alloc) = Self::instantiate(&self.engine, &self.module)?;
        self.store = store;
        self.memory = memory;
        self.handle = handle;
        self.alloc = alloc;
        Ok(())
    }
}

/// Tell "was interrupted" apart from "crashed": to a human these are
/// different pieces of news, and the restart policy differs between them.
fn classify(err: &wasmtime::Error) -> PortError {
    let text = format!("{err:?}");
    if text.contains("epoch deadline") || text.contains("interrupt") {
        PortError::Interrupted
    } else {
        PortError::Trap(err.to_string())
    }
}

/// The path to the module — for error messages.
impl WasmtimePort {
    pub fn path(&self) -> &Path {
        &self.path
    }
}
