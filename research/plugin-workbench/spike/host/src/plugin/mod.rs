//! Everything that knows about plugins and nothing about drawing.
//!
//! The transport is a WebAssembly component: the contract lives in `wit/`, and
//! both sides are generated from it. What the plugin asks for — running a
//! program, saying something, clearing a field — are ordinary imports it calls
//! and waits on, so the plugin's own code reads top to bottom.
//!
//! The window never enters this module. It receives snapshots through a
//! channel and draws the last one it was given.

pub mod clock;
pub mod component;
pub mod convert;
pub mod envelope;
pub mod handle;
pub mod port;
pub mod supervisor;
pub mod watchdog;

pub use clock::{Clock, SystemClock};
pub use envelope::{Envelope, EventId, Health, Update};
pub use handle::{PluginHandle, Stats};
pub use port::{Interrupter, Port, PortError};
pub use supervisor::spawn;

wasmtime::component::bindgen!({
    path: "../wit",
    world: "plugin",
});

pub use molf::plugin::events::{ActionEvent, ExpandEvent, InputValue, RowEvent, ToggleEvent};
