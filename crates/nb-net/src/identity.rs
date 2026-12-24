//! The device's identity: an Ed25519 key pair made on first start and kept in the
//! platform's [`SecretStore`] (Keychain on macOS, DPAPI on Windows).
//!
//! - The device ID is the first 16 bytes of the SHA-256 of the public key, so it stays
//!   the same when the IP address changes.
//! - The TLS certificate is self-signed with that key and made anew at every start; only
//!   the key matters, which is what pairing will pin.

use std::fmt;

use nb_platform::{PlatformError, SecretStore};
use rcgen::{CertificateParams, KeyPair, PKCS_ED25519};
use ring::digest::{digest, SHA256};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// Where the private key is kept.
pub const KEY_NAME: &str = "device-key";
/// The name the certificate is made for. Not checked; peers are told apart by key.
pub(crate) const CERT_NAME: &str = "nexora-bridge";

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("secret store: {0}")]
    Store(#[from] PlatformError),
    #[error("the stored device key is damaged: {0}")]
    Damaged(rcgen::Error),
    #[error("could not make the device key or certificate: {0}")]
    Crypto(rcgen::Error),
}

/// 16 bytes, shown as 32 hex digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceId(pub [u8; 16]);

impl DeviceId {
    /// The ID that belongs to a raw Ed25519 public key.
    pub fn of_public_key(public_key: &[u8]) -> Self {
        let hash = digest(&SHA256, public_key);
        let mut id = [0; 16];
        id.copy_from_slice(&hash.as_ref()[..16]);
        Self(id)
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({self})")
    }
}

pub struct Identity {
    key: KeyPair,
    cert: CertificateDer<'static>,
    id: DeviceId,
}

impl Identity {
    /// Load the device key, or make and save one on first start.
    pub fn load_or_create(store: &dyn SecretStore) -> Result<Self, IdentityError> {
        let key = match store.load(KEY_NAME)? {
            Some(der) => KeyPair::try_from(der.as_slice()).map_err(IdentityError::Damaged)?,
            None => {
                let key = KeyPair::generate_for(&PKCS_ED25519).map_err(IdentityError::Crypto)?;
                store.save(KEY_NAME, &key.serialize_der())?;
                tracing::info!("made a new device key");
                key
            }
        };
        if key.algorithm() != &PKCS_ED25519 {
            return Err(IdentityError::Damaged(
                rcgen::Error::UnsupportedSignatureAlgorithm,
            ));
        }
        Self::from_key(key)
    }

    fn from_key(key: KeyPair) -> Result<Self, IdentityError> {
        let cert = CertificateParams::new(vec![CERT_NAME.into()])
            .and_then(|params| params.self_signed(&key))
            .map_err(IdentityError::Crypto)?;
        let id = DeviceId::of_public_key(key.public_key_raw());
        Ok(Self {
            cert: cert.der().clone(),
            key,
            id,
        })
    }

    /// A throwaway identity that is never saved, for tests and tools.
    pub fn ephemeral() -> Result<Self, IdentityError> {
        Self::from_key(KeyPair::generate_for(&PKCS_ED25519).map_err(IdentityError::Crypto)?)
    }

    pub fn device_id(&self) -> DeviceId {
        self.id
    }

    pub fn public_key(&self) -> &[u8] {
        self.key.public_key_raw()
    }

    pub(crate) fn cert(&self) -> CertificateDer<'static> {
        self.cert.clone()
    }

    pub(crate) fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.serialize_der()).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Keeps secrets in memory.
    #[derive(Default)]
    struct Memory(RefCell<HashMap<String, Vec<u8>>>);

    impl SecretStore for Memory {
        fn load(&self, name: &str) -> nb_platform::Result<Option<Vec<u8>>> {
            Ok(self.0.borrow().get(name).cloned())
        }
        fn save(&self, name: &str, secret: &[u8]) -> nb_platform::Result<()> {
            self.0.borrow_mut().insert(name.into(), secret.to_vec());
            Ok(())
        }
        fn delete(&self, name: &str) -> nb_platform::Result<()> {
            self.0.borrow_mut().remove(name);
            Ok(())
        }
    }

    #[test]
    fn the_key_is_made_once_and_then_reused() {
        let store = Memory::default();
        let first = Identity::load_or_create(&store).unwrap();
        assert!(store.load(KEY_NAME).unwrap().is_some());
        let again = Identity::load_or_create(&store).unwrap();
        assert_eq!(first.device_id(), again.device_id());
        assert_eq!(first.public_key(), again.public_key());
        assert_eq!(first.public_key().len(), 32, "a raw Ed25519 key");
    }

    #[test]
    fn a_new_store_means_a_new_device() {
        let a = Identity::load_or_create(&Memory::default()).unwrap();
        let b = Identity::load_or_create(&Memory::default()).unwrap();
        assert_ne!(a.device_id(), b.device_id());
    }

    #[test]
    fn a_damaged_key_is_reported_not_replaced() {
        let store = Memory::default();
        store.save(KEY_NAME, b"not a key").unwrap();
        assert!(matches!(
            Identity::load_or_create(&store),
            Err(IdentityError::Damaged(_))
        ));
        assert_eq!(store.load(KEY_NAME).unwrap().unwrap(), b"not a key");
    }

    #[test]
    fn device_id_is_the_start_of_the_key_hash() {
        // SHA-256 of 32 zero bytes starts with 66687aadf862bd776c8fc18b8e9f8e20.
        let id = DeviceId::of_public_key(&[0; 32]);
        assert_eq!(id.to_string(), "66687aadf862bd776c8fc18b8e9f8e20");
    }
}
