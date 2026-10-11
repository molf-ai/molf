//! This build's server put on another computer that has none (D212).

use gpui_kit::Context;

use crate::gui::{
    computer::{line::LinkState, link},
    shell::Shell,
    table::Computer,
};

impl Shell {
    /// Whether this machine's server runs where `refusal` says one is
    /// missing: the same system on the same processor (D212).
    fn can_install(&self, refusal: &link::Refusal) -> bool {
        matches!(refusal, link::Refusal::ServerMissing { platform, .. } if self.platform.as_ref() == Some(platform))
    }

    /// Missing over there, and this machine's server would run there: it
    /// is put there, once a run, rather than asked for (D212). Whether it
    /// is on its way.
    pub(in crate::gui) fn install_missing(
        &mut self,
        computer: Computer,
        refusal: &link::Refusal,
        cx: &mut Context<Self>,
    ) -> bool {
        let link::Refusal::ServerMissing { path, .. } = refusal else { return false };
        // Counted as put there only when it is about to be: last.
        if !(self.line(computer).origin.can_install() && self.can_install(refusal) && self.installed.insert(computer)) {
            return false;
        }
        tracing::info!(computer, "putting this build's molf-server at {path}");
        self.line(computer).link.install(path.clone());
        self.line_mut(computer).reconnect.set(LinkState::Installing { done: 0, missing: refusal.clone() });
        cx.notify();
        true
    }

    /// How much of the server is over there.
    pub(in crate::gui) fn on_installing(&mut self, computer: Computer, sent: u64, size: u64, cx: &mut Context<Self>) {
        if let LinkState::Installing { done, .. } = self.line_mut(computer).reconnect.state_mut() {
            *done = (sent * 100 / size.max(1)).min(100) as u8;
        }
        cx.notify();
    }

    /// The copy is done: tried again on it, or why not is said where the
    /// computer's state is, with Try again to put it there again.
    pub(in crate::gui) fn on_installed(
        &mut self,
        computer: Computer,
        outcome: Result<(), link::Failure>,
        cx: &mut Context<Self>,
    ) {
        let line = self.line_mut(computer);
        let LinkState::Installing { missing, .. } = line.reconnect.state() else { return };
        match outcome {
            Ok(()) => {
                line.reconnect.set(LinkState::Connecting);
                line.link.connect();
            }
            Err(failure) => {
                tracing::warn!(computer, "molf-server not put there: {failure}");
                let missing = missing.clone();
                line.reconnect.set(LinkState::InstallFailed { failure, missing });
            }
        }
        cx.notify();
    }
}
