//! The integrations of each host as the window holds them (D400), and
//! publishing through them (D405): the selection in a terminal, a message
//! of the chat, a diff of the Changes panel, the clipboard from the
//! palette. All of them end here — the host's daemon makes the request with
//! the token it keeps — and in the same place: the page's address on the
//! clipboard, and a toast that says so with a button to open it.
//!
//! Every way in is hidden while the host it would publish through has
//! nothing connected: a menu item that can only fail is not offered. So is
//! the "+" menu's DeepSeek while the host has no OpenRouter key (D459).

use gpui_kit::{ClipboardItem, Context};
use molf_proto::{Call, CallResult, IntegrationInfo, OPENROUTER, PASTEDEV, PasteKind, PasteSource, Secret};

use crate::{
    gui::{shell::Shell, table::HostId},
    t,
};

impl Shell {
    /// What `host`'s daemon last said of its integrations; nothing while
    /// it is not connected.
    pub fn integrations_of(&self, host: HostId) -> &[IntegrationInfo] {
        self.links.get(&host).map_or(&[][..], |link| link.integrations.as_slice())
    }

    /// paste.dev.su as `host` has it connected, if it has.
    pub fn pastedev_of(&self, host: HostId) -> Option<&IntegrationInfo> {
        self.integrations_of(host).iter().find(|info| info.id == PASTEDEV && info.connected)
    }

    /// OpenRouter as `host` has it connected, if it has (D459): its key
    /// starts Claude Code on another vendor's models there.
    pub fn openrouter_of(&self, host: HostId) -> Option<&IntegrationInfo> {
        self.integrations_of(host).iter().find(|info| info.id == OPENROUTER && info.connected)
    }

    /// Whether publishing through `host` can work: its daemon is here and
    /// has a paste service connected.
    pub fn paste_ready(&self, host: HostId) -> bool {
        self.connected_to(host) && self.pastedev_of(host).is_some()
    }

    /// `source` published through `host`: the address onto the clipboard
    /// and said, or why not.
    pub fn publish(&mut self, host: HostId, source: PasteSource, name: Option<String>, kind: Option<PasteKind>) {
        if !self.connected_to(host) {
            return;
        }
        let call = Call::PublishPaste { source, name, kind };
        self.request(host, call, move |shell, result, cx| match result {
            CallResult::Published { url } => {
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                shell.notice_link(t!("publish-done"), url, cx);
            }
            CallResult::Error(error) => shell.fail(host, &error, cx),
            other => tracing::warn!(host, "publishing answered with {other:?}"),
        });
    }

    /// `ConnectIntegration` on `host`; `then` hears the daemon's answer.
    pub fn connect_integration(
        &mut self,
        host: HostId,
        id: &str,
        token: Secret,
        base_url: Option<String>,
        then: impl FnOnce(&mut Shell, CallResult, &mut Context<Shell>) + 'static,
    ) {
        let call = Call::ConnectIntegration { id: id.to_string(), token, base_url };
        self.request(host, call, then);
    }

    pub fn disconnect_integration(&mut self, host: HostId, id: &'static str) {
        if !self.connected_to(host) {
            return;
        }
        self.request(host, Call::DisconnectIntegration { id: id.to_string() }, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail_about(host, Some(id), &error, cx);
            }
        });
    }
}
