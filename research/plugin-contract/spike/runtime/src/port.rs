//! The transport: how to call a plugin and how to interrupt it.
//!
//! The trait is deliberately narrow. All the transport can do is hand over an
//! event and return an answer; everything the runtime knows about a plugin
//! comes from the contract, not from the transport. Swapping the transport
//! therefore touches neither the vocabulary nor the host — proved by the fact
//! that there are two implementations and they are built differently inside.
//!
//! The second method matters more than the first. `interrupter` returns a
//! handle by which **another thread** can stop a hung plugin. That handle is
//! exactly where the two runtimes diverge: one has epochs, the other has fuel,
//! and the difference shows not in the price but in what can be done to a call
//! that is already running.

use std::sync::Arc;

use molf_contract::{Event, Response};

/// How a call ended.
#[derive(Debug)]
pub enum PortError {
    /// The plugin was interrupted from outside: the watchdog fired.
    Interrupted,
    /// The plugin ran out of the instruction budget it was given.
    OutOfFuel,
    /// Something went wrong inside the plugin: a panic, an out-of-bounds
    /// memory access.
    Trap(String),
    /// The plugin answered with something the contract cannot parse.
    BadResponse(String),
    /// The transport itself broke — the module will not read, memory will not
    /// allocate.
    Broken(String),
}

impl std::fmt::Display for PortError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PortError::Interrupted => write!(f, "plugin interrupted: it stopped responding"),
            PortError::OutOfFuel => write!(f, "plugin ran out of its compute budget"),
            PortError::Trap(s) => write!(f, "plugin crashed: {s}"),
            PortError::BadResponse(s) => write!(f, "plugin answered off-contract: {s}"),
            PortError::Broken(s) => write!(f, "transport is broken: {s}"),
        }
    }
}

impl std::error::Error for PortError {}

/// The interrupt handle. It lives apart from the port because it is pulled
/// from another thread — the one counting how long the plugin has been
/// thinking.
pub trait Interrupter: Send + Sync {
    /// Ask the runtime to stop the current call.
    fn interrupt(&self);

    /// Whether this runtime can interrupt an already running call from
    /// outside.
    ///
    /// An answer of "no" is not an omission but a property of the runtime:
    /// where there is no interruption from outside, the only limiter is the
    /// instruction budget handed out before the call began. The difference is
    /// visible to the human: with interruption the panel is marked
    /// "unresponsive" at the moment the deadline expires, without it — when
    /// the budget runs out.
    fn can_interrupt_running_call(&self) -> bool;
}

/// The transport to a plugin.
pub trait Port: Send {
    /// What the runtime is called — for messages and measurements.
    fn runtime_name(&self) -> &'static str;

    /// Hand over an event and wait for the answer. Called on the plugin thread
    /// only; the frame thread never comes in here.
    fn call(&mut self, event: &Event) -> Result<Response, PortError>;

    /// The handle for interrupting from outside.
    fn interrupter(&self) -> Arc<dyn Interrupter>;

    /// Bring the plugin back up after a crash. The plugin's state is lost in
    /// the process — and it should not survive a crash, otherwise the
    /// resurrected copy carries on with the very data that brought it down.
    fn restart(&mut self) -> Result<(), PortError>;
}
