//! Who may do what over a connection (MB4, MB5): the gate every message
//! passes, the phone's list of calls, and a guest's one call, `Pair`.

use molf_proto::{Call, CallError, CallResult, ClientMessage, ProtocolError, RefusedReason};

use super::Connection;
use crate::net::Peer;

/// What a connection may do with one message: the whole of who may do what
/// (MB4, MB5), so that it is read in one place. The unix socket may do
/// anything; a paired phone what `allowed_to_phones` lists; a guest may say
/// hello, and its one request is `Pair`.
pub(super) enum Gate {
    Pass,
    /// The request is refused with `local_only`; the connection goes on.
    Refuse,
    /// The request is the guest's pairing attempt, whatever it is.
    Pair(molf_tls::Fingerprint),
    Close(&'static str),
}

pub(super) fn gate(peer: Option<Peer>, message: &ClientMessage) -> Gate {
    match (peer, message) {
        (None, _) => Gate::Pass,
        (Some(Peer::Guest(_)), ClientMessage::Input { .. }) => Gate::Close("input from an unpaired certificate"),
        (Some(Peer::Guest(fingerprint)), ClientMessage::Request(_)) => Gate::Pair(fingerprint),
        (Some(Peer::Device(_)), ClientMessage::Request(request)) if !allowed_to_phones(&request.call) => Gate::Refuse,
        (Some(_), _) => Gate::Pass,
    }
}

/// The phone's list (spec/mobile.md MB5, the remote client's allow-list):
/// sessions and what is done in them — including pictures for an agent
/// (D364) — its theme, dictation, the host's Claude Code account (D340),
/// and publishing through its integrations. Not the GUI seat, not the daemon's
/// end, not pairing and devices — those are the desk's.
fn allowed_to_phones(call: &Call) -> bool {
    matches!(
        call,
        Call::ConnectionStats
            | Call::ListSessions
            | Call::Subscribe
            | Call::Spawn(_)
            | Call::Attach { .. }
            | Call::Detach { .. }
            | Call::Resize { .. }
            | Call::Rename { .. }
            | Call::SetPinned { .. }
            | Call::Kill { .. }
            // What listens on a session's port, which a phone could stop
            // from the session's own shell anyway (D432).
            | Call::StopPort { .. }
            | Call::MarkSeen { .. }
            | Call::Submit { .. }
            | Call::Enqueue { .. }
            | Call::Dequeue { .. }
            // A picture for the agent, taken with the phone (D364).
            | Call::Upload(_)
            | Call::ChatAttach { .. }
            | Call::ChatDetach { .. }
            | Call::ChatAnswer { .. }
            | Call::SetTheme(_)
            | Call::Scroll { .. }
            | Call::ReadSelection { .. }
            | Call::Transcribe { .. }
            | Call::PrepareTranscribe
            // The person away from the desk sees the limits run out and
            // moves the host's sessions to another account (D340).
            | Call::SetAccount { .. }
            | Call::SetProjectAccount { .. }
            | Call::RefreshUsage
            // What the host is connected to, and publishing through it
            // (D400): a phone that may type into every shell here adds
            // nothing by publishing. Connecting is a setting of the host,
            // and a token is typed at the desk.
            | Call::ListIntegrations
            | Call::PublishPaste { .. }
            // A known phone that forgot this host pairs again (D130);
            // with no window open the daemon refuses it like any code.
            | Call::Pair { .. }
    )
}

impl Connection {
    /// A guest's one call. Right, it is a device from here on and the
    /// connection goes on as a paired one; wrong, or anything else, and the
    /// connection ends.
    pub(super) fn pair(
        &mut self,
        id: u32,
        fingerprint: molf_tls::Fingerprint,
        call: Call,
    ) -> Result<(), ProtocolError> {
        let Call::Pair { secret, name } = call else {
            self.outbox.reply(id, CallResult::Error(CallError::refused(RefusedReason::PairingClosed)));
            return Err(ProtocolError::Handshake("a call other than Pair from an unpaired certificate".into()));
        };
        match self.hub.net().pair(fingerprint, &secret, name) {
            Ok(_) => {
                // The guest's slot goes free here, not in `pair`: a known
                // phone pairing again never took one.
                self.hub.net().left(Peer::Guest(fingerprint));
                self.peer = Some(Peer::Device(fingerprint));
                self.guest_deadline = None;
                self.hub.set_peer(self.client, Peer::Device(fingerprint));
                self.outbox.reply(id, CallResult::Ok);
                Ok(())
            }
            Err(error) => {
                self.outbox.reply(id, CallResult::Error(error));
                Err(ProtocolError::Handshake("pairing failed".into()))
            }
        }
    }
}
