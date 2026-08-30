//! The wasmi transport.
//!
//! The same contract, the same module without imports, four times fewer
//! dependencies and no compilation at load time — the bytecode is run by an
//! interpreter.
//!
//! The difference from wasmtime is not in the price but in what a hung plugin
//! is limited by. There are no epochs here: there is nothing to stop an
//! already running call from outside with. There is a single limiter —
//! **fuel**, handed out before the call begins. That is why "the plugin is not
//! responding" is discovered not at the moment the deadline expires but when
//! the instruction budget runs out, and the interrupt handle honestly declares
//! itself with `can_interrupt_running_call() == false`. That is exactly what
//! the spike has to show in numbers rather than in argument.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use molf_contract::{Event, Response};
use molf_runtime::port::{Interrupter, Port, PortError};
use wasmi::{Engine, Instance, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

/// How many instructions are allowed for one call. The number is chosen so
/// that a real panel rebuild fits with room to spare while an infinite loop
/// hits the wall within a time comparable to a frame.
const FUEL_PER_CALL: u64 = 200_000_000;

struct State {
    limits: StoreLimits,
}

pub struct WasmiPort {
    engine: Engine,
    module: Module,
    path: PathBuf,
    store: Store<State>,
    memory: Memory,
    handle: TypedFunc<(u32, u32), u64>,
    alloc: TypedFunc<u32, u32>,
}

/// A handle that honestly cannot do anything.
///
/// It is kept not for symmetry but so that the difference between the runtimes
/// is visible in the code and in the behaviour instead of hiding in a comment:
/// the watchdog asks the handle whether it can interrupt, and behaves
/// differently depending on the answer.
struct NoInterrupt;

impl Interrupter for NoInterrupt {
    fn interrupt(&self) {}

    fn can_interrupt_running_call(&self) -> bool {
        false
    }
}

impl WasmiPort {
    pub fn load(path: &Path) -> Result<Self, PortError> {
        let mut config = wasmi::Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let bytes = std::fs::read(path)
            .map_err(|e| PortError::Broken(format!("{}: {e}", path.display())))?;
        let module = Module::new(&engine, &bytes[..])
            .map_err(|e| PortError::Broken(format!("module {}: {e}", path.display())))?;
        let (store, memory, handle, alloc) = Self::instantiate(&engine, &module)?;
        Ok(Self { engine, module, path: path.to_path_buf(), store, memory, handle, alloc })
    }

    fn instantiate(
        engine: &Engine,
        module: &Module,
    ) -> Result<(Store<State>, Memory, TypedFunc<(u32, u32), u64>, TypedFunc<u32, u32>), PortError>
    {
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).build();
        let mut store = Store::new(engine, State { limits });
        store.limiter(|s| &mut s.limits);
        let _ = store.set_fuel(FUEL_PER_CALL);

        let instance = Instance::new(&mut store, module, &[])
            .map_err(|e| PortError::Broken(format!("instantiation: {e}")))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| PortError::Broken("plugin exposes no memory".into()))?;
        let handle = instance
            .get_typed_func::<(u32, u32), u64>(&store, "molf_handle")
            .map_err(|e| PortError::Broken(format!("molf_handle: {e}")))?;
        let alloc = instance
            .get_typed_func::<u32, u32>(&store, "molf_alloc")
            .map_err(|e| PortError::Broken(format!("molf_alloc: {e}")))?;
        Ok((store, memory, handle, alloc))
    }
}

impl Port for WasmiPort {
    fn runtime_name(&self) -> &'static str {
        "wasmi"
    }

    fn call(&mut self, event: &Event) -> Result<Response, PortError> {
        let payload = serde_json::to_vec(event)
            .map_err(|e| PortError::BadResponse(format!("event: {e}")))?;

        // Fuel is handed out afresh for every call: that is all the
        // supervision there is here.
        let _ = self.store.set_fuel(FUEL_PER_CALL);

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
        Arc::new(NoInterrupt)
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

fn classify(err: &wasmi::Error) -> PortError {
    let text = err.to_string();
    if text.contains("fuel") || text.contains("Fuel") {
        PortError::OutOfFuel
    } else {
        PortError::Trap(text)
    }
}

impl WasmiPort {
    pub fn path(&self) -> &Path {
        &self.path
    }
}
