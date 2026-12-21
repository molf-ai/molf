//! Mutual TLS between a phone and the daemon.
//!
//! Each side has one key and one self-signed certificate, made once and
//! never changed: a new certificate is a new device. What either side
//! checks of the other is exactly two things — that the fingerprint of the
//! certificate is the one pinned, and that the handshake is signed by the
//! key inside it. Chains, names and dates are not looked at: the fingerprint
//! is the identity, and there is no other. TLS 1.3 only, and no session
//! resumption on either side: a resumed session does not present the
//! client certificate again, so a revoked phone could come back on a
//! ticket.

mod identity;
mod link;
mod stream;
mod verify;

use std::sync::Arc;

pub use identity::{Fingerprint, Identity, IdentityError};
pub use link::{LinkError, PairingLink};
pub use stream::{ClientStream, ServerStream, TlsStream};
pub use verify::Trust;

/// A random secret for the pairing link: 128 bits as 32 hex digits.
pub fn pairing_secret() -> String {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).expect("system randomness");
    identity::hex(&bytes)
}

/// Whether two secrets are the same, in time that does not depend on where
/// they differ: every byte is looked at whatever the first mismatch.
pub fn secrets_match(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut difference = 0u8;
    for (x, y) in a.iter().zip(b) {
        difference |= x ^ y;
    }
    std::hint::black_box(difference) == 0
}

/// *ring*, which rustls deprecates for having no post-quantum key exchange:
/// what has one, `aws-lc-rs`, does not build where this crate must (see
/// Cargo.toml).
#[expect(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The daemon's side: its own identity, and `trust`, asked at every
/// handshake whether the fingerprint presented may come in — a paired
/// device, or anybody while the pairing window is open.
pub fn server_config(identity: &Identity, trust: Trust) -> Result<Arc<rustls::ServerConfig>, rustls::Error> {
    let provider = provider();
    let verifier = verify::PinnedClients::new(provider.clone(), trust);
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(vec![identity.certificate.clone()], identity.private_key()?)?;
    // No tickets and no session cache: every connection is a full handshake
    // with the client certificate checked.
    config.send_tls13_tickets = 0;
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    Ok(Arc::new(config))
}

/// The phone's side: its own identity, and the one fingerprint the daemon
/// at the other end must have.
pub fn client_config(identity: &Identity, server: Fingerprint) -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    let provider = provider();
    let verifier = verify::PinnedServer::new(provider.clone(), server);
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(vec![identity.certificate.clone()], identity.private_key()?)?;
    config.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests;
