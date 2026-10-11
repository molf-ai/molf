//! The connections, where any view can reach them: one per computer.
//!
//! A global rather than a handle threaded through every constructor: a
//! terminal, a viewer and a panel all need to make calls, and none of them
//! should care who set the connection up or that it was replaced after a
//! reconnect.

use std::{collections::HashMap, sync::Arc};

use gpui_kit::{App, Global};
use molf_client::Client;

use super::table::Computer;

#[derive(Default)]
pub struct Connection {
    clients: HashMap<Computer, Arc<Client>>,
}

impl Global for Connection {}

impl Connection {
    pub fn set(&mut self, computer: Computer, client: Option<Arc<Client>>) {
        match client {
            Some(client) => self.clients.insert(computer, client),
            None => self.clients.remove(&computer),
        };
    }
}

/// `None` while `computer` is not connected: callers do nothing then, and
/// the interface shows that they cannot (W28).
pub fn client(cx: &App, computer: Computer) -> Option<Arc<Client>> {
    cx.global::<Connection>().clients.get(&computer).cloned().filter(|c| c.is_connected())
}
