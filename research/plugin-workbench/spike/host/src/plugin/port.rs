//! The transport to a plugin, and the handle by which a hung one is stopped.
//!
//! The trait stays narrow on purpose: all a transport does is hand over an
//! event and return an answer. Everything the host knows about a plugin comes
//! from the contract, not from the transport — which is what makes the
//! transport replaceable.

use std::sync::Arc;

use crate::plugin::Event;
use crate::ui::{Node, StatusItem};

/// What the plugin answered: the panel and, optionally, a line for the status
/// bar.
pub struct Answer {
    pub panel: Node,
    pub status: Option<StatusItem>,
    /// Fields the plugin asked the host to set, in order. The buffer belongs
    /// to the host, so this is the plugin's only way to touch it.
    pub set_inputs: Vec<(String, String)>,
    /// What the plugin asked the host to do, for the log and for the panel of
    /// installed plugins.
    pub calls: Vec<String>,
    /// Messages meant for the human.
    pub notices: Vec<(String, crate::ui::Tone)>,
}

#[derive(Debug)]
pub enum PortError {
    /// Stopped from outside: the watchdog fired.
    Interrupted,
    /// Something went wrong inside the plugin.
    Trap(String),
    /// The transport itself broke.
    Broken(String),
}

impl std::fmt::Display for PortError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PortError::Interrupted => write!(f, "plugin interrupted: it stopped responding"),
            PortError::Trap(s) => write!(f, "plugin crashed: {s}"),
            PortError::Broken(s) => write!(f, "transport is broken: {s}"),
        }
    }
}

impl std::error::Error for PortError {}

/// The interrupt handle. It lives apart from the port because it is pulled
/// from another thread — the one counting how long the plugin has been
/// thinking.
pub trait Interrupter: Send + Sync {
    fn interrupt(&self);
    fn can_interrupt_running_call(&self) -> bool;
}

pub trait Port: Send {
    fn runtime_name(&self) -> &'static str;
    fn call(&mut self, event: &Event) -> Result<Answer, PortError>;
    fn interrupter(&self) -> Arc<dyn Interrupter>;
    /// Bring the plugin back after a crash. Its state is lost — and it should
    /// be: a resurrected copy carrying on with the data that killed it is
    /// worse than a clean start.
    fn restart(&mut self) -> Result<(), PortError>;
}
