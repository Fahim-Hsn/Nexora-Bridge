//! Which peers to trust. Both sides of a connection present a certificate made with their
//! device key; a side accepts the other only if that key is one it has paired with.
//!
//! The key is read from the certificate with webpki's parser. Every handshake signature is
//! still checked by rustls with the key in the certificate, so a peer cannot claim a key
//! it does not own.

use std::fmt;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};

use crate::identity::DeviceId;

/// The SPKI of an Ed25519 key is always this prefix followed by the 32-byte key
/// (RFC 8410: SEQUENCE { SEQUENCE { OID 1.3.101.112 }, BIT STRING }).
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// A peer's raw Ed25519 public key.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PeerKey(pub [u8; 32]);

impl PeerKey {
    /// The key a certificate was made with, if it is an Ed25519 key.
    pub fn of_cert(cert: &CertificateDer<'_>) -> Option<Self> {
        let cert = webpki::EndEntityCert::try_from(cert).ok()?;
        let spki = cert.subject_public_key_info();
        let key = spki.as_ref().strip_prefix(&ED25519_SPKI_PREFIX)?;
        Some(Self(key.try_into().ok()?))
    }

    pub fn device_id(&self) -> DeviceId {
        DeviceId::of_public_key(&self.0)
    }

    /// 64 hex digits, as kept in `peers.toml`.
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        if hex.len() != 64 || !hex.is_ascii() {
            return None;
        }
        let mut key = [0; 32];
        for (i, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self(key))
    }
}

impl fmt::Debug for PeerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PeerKey({})", self.device_id())
    }
}

/// Whose certificates to accept.
#[derive(Debug, Clone)]
pub enum Trust {
    /// Only these paired keys.
    Paired(Arc<[PeerKey]>),
    /// Any key. Only for pairing, where the user compares a code instead, and for a
    /// receiver that only this computer can reach.
    Any,
}

impl Trust {
    pub fn paired(keys: impl IntoIterator<Item = PeerKey>) -> Self {
        Self::Paired(keys.into_iter().collect())
    }

    fn accepts(&self, cert: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        let Some(key) = PeerKey::of_cert(cert) else {
            return Err(rustls::Error::General("not an Ed25519 device key".into()));
        };
        match self {
            Self::Any => Ok(()),
            Self::Paired(keys) if keys.contains(&key) => Ok(()),
            Self::Paired(_) => Err(rustls::Error::General(format!(
                "device {} is not paired",
                key.device_id()
            ))),
        }
    }
}

/// Checks the other side's certificate against a [`Trust`], on both ends.
#[derive(Debug)]
pub(crate) struct Verifier {
    trust: Trust,
    provider: Arc<CryptoProvider>,
}

impl Verifier {
    pub(crate) fn new(trust: Trust, provider: Arc<CryptoProvider>) -> Arc<Self> {
        Arc::new(Self { trust, provider })
    }

    fn tls12(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn tls13(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        let algorithms = &self.provider.signature_verification_algorithms;
        algorithms.supported_schemes()
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.trust.accepts(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls12(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Verifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.trust.accepts(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls12(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;

    #[test]
    fn the_key_comes_out_of_the_certificate() {
        let id = Identity::ephemeral().unwrap();
        let key = PeerKey::of_cert(&id.cert()).unwrap();
        assert_eq!(&key.0[..], id.public_key());
        assert_eq!(key.device_id(), id.device_id());
    }

    #[test]
    fn hex_round_trip() {
        let key = PeerKey(core::array::from_fn(|i| i as u8 * 7));
        assert_eq!(PeerKey::from_hex(&key.to_hex()), Some(key));
        assert_eq!(PeerKey::from_hex("00"), None);
        assert_eq!(PeerKey::from_hex(&"zz".repeat(32)), None);
    }

    #[test]
    fn only_paired_keys_are_accepted() {
        let (a, b) = (
            Identity::ephemeral().unwrap(),
            Identity::ephemeral().unwrap(),
        );
        let trust = Trust::paired([PeerKey::of_cert(&a.cert()).unwrap()]);
        assert!(trust.accepts(&a.cert()).is_ok());
        assert!(trust.accepts(&b.cert()).is_err());
        assert!(Trust::Any.accepts(&b.cert()).is_ok());
        assert!(Trust::Any
            .accepts(&CertificateDer::from(vec![1, 2, 3]))
            .is_err());
    }
}
