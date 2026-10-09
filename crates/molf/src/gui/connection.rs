//! The connection, where any view can reach it.
//!
//! A global rather than a handle threaded through every constructor: a
//! terminal, a viewer and a panel all need to make calls, and none of them
//! should care who set the connection up or that it was replaced after a
//! reconnect.

use std::sync::Arc;

use gpui_kit::{App, Global};
use molf_client::Client;

#[derive(Default)]
pub struct Connection {
    client: Option<Arc<Client>>,
}

impl Global for Connection {}

impl Connection {
    pub fn set(&mut self, client: Option<Arc<Client>>) {
        self.client = client;
    }
}

/// `None` while disconnected: callers do nothing then, and the interface
/// shows that they cannot (W28).
pub fn client(cx: &App) -> Option<Arc<Client>> {
    cx.global::<Connection>().client.clone().filter(|c| c.is_connected())
}
