//! A device's identity: an ECDSA P-256 key, a self-signed certificate and
//! the fingerprint that names it (D126).

use std::{fmt, path::Path};

use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use sha2::Digest;

/// SHA-256 of the certificate's DER. Written as 64 lowercase hex digits;
/// lists show the first eight.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    pub fn of(certificate: &CertificateDer<'_>) -> Self {
        Self(sha2::Sha256::digest(certificate.as_ref()).into())
    }

    /// The first eight digits, for a list.
    pub fn short(&self) -> String {
        hex(&self.0[..4])
    }

    /// Exactly 64 hex digits, either case.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.len() != 64 {
            return None;
        }
        let mut bytes = [0u8; 32];
        for (i, pair) in text.as_bytes().chunks(2).enumerate() {
            bytes[i] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(Self(bytes))
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({})", self.short())
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug)]
pub enum IdentityError {
    Io(std::io::Error),
    /// The file is there and is not a key or a certificate.
    Malformed(String),
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IdentityError::Io(error) => write!(f, "{error}"),
            IdentityError::Malformed(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for IdentityError {}

impl From<std::io::Error> for IdentityError {
    fn from(error: std::io::Error) -> Self {
        IdentityError::Io(error)
    }
}

/// A key and its certificate, both as PEM text, and the fingerprint. The
/// certificate never changes once made: rcgen's default validity is far in
/// the future and nobody checks the dates anyway (D126).
#[derive(Clone)]
pub struct Identity {
    key_pem: String,
    certificate_pem: String,
    pub certificate: CertificateDer<'static>,
    pub fingerprint: Fingerprint,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity").field("fingerprint", &self.fingerprint).finish()
    }
}

impl Identity {
    /// A new key and a certificate for it. `name` is the certificate's
    /// common name: a caption nobody verifies.
    pub fn generate(name: &str) -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("P-256 key generation");
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("empty subject alt names");
        params.distinguished_name.push(rcgen::DnType::CommonName, name);
        let certificate = params.self_signed(&key).expect("self-signed certificate");
        Self::from_pem(&key.serialize_pem(), &certificate.pem()).expect("what rcgen just wrote")
    }

    pub fn from_pem(key_pem: &str, certificate_pem: &str) -> Result<Self, IdentityError> {
        let certificate = CertificateDer::from_pem_slice(certificate_pem.as_bytes())
            .map_err(|e| IdentityError::Malformed(format!("certificate: {e}")))?;
        // Parsed now so that a broken key is refused at load, not at the
        // first handshake.
        PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(|e| IdentityError::Malformed(format!("key: {e}")))?;
        let fingerprint = Fingerprint::of(&certificate);
        Ok(Self {
            key_pem: key_pem.to_string(),
            certificate_pem: certificate_pem.to_string(),
            certificate,
            fingerprint,
        })
    }

    pub fn key_pem(&self) -> &str {
        &self.key_pem
    }

    pub fn certificate_pem(&self) -> &str {
        &self.certificate_pem
    }

    pub(crate) fn private_key(&self) -> Result<PrivateKeyDer<'static>, rustls::Error> {
        PrivateKeyDer::from_pem_slice(self.key_pem.as_bytes()).map_err(|e| rustls::Error::General(e.to_string()))
    }

    /// Reads `key.pem` and `cert.pem` from `dir`. `Ok(None)` when neither
    /// exists; an error when one is there and cannot be read or is not
    /// what it should be — that case is never repaired by writing a new
    /// key, which would unpair every device at once (MB-1).
    pub fn load(dir: &Path) -> Result<Option<Self>, IdentityError> {
        let (key_path, cert_path) = (dir.join("key.pem"), dir.join("cert.pem"));
        if !key_path.exists() && !cert_path.exists() {
            return Ok(None);
        }
        let key = std::fs::read_to_string(&key_path)?;
        let certificate = std::fs::read_to_string(&cert_path)?;
        Self::from_pem(&key, &certificate).map(Some)
    }

    /// Writes both files, readable by the owner alone.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(dir)?;
        for (name, content) in [("key.pem", &self.key_pem), ("cert.pem", &self.certificate_pem)] {
            let path = dir.join(name);
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            // On Windows the state directory is in the profile, whose ACL
            // already keeps everybody else out.
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
        }
        Ok(())
    }
}
