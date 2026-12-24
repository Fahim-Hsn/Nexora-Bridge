//! Secrets in the login Keychain, as generic-password items: service "NexoraBridge",
//! account = the secret's name.
//!
//! The daemon is not a signed app, so macOS ties access to the exact binary: after every
//! new build it asks once whether the daemon may use the item ("Always Allow").

use std::ptr;

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation_sys::dictionary::CFDictionaryRef;
use nb_platform::{is_secret_name, PlatformError, Result, SecretStore};

type OsStatus = i32;
const ERR_SEC_SUCCESS: OsStatus = 0;
const ERR_SEC_ITEM_NOT_FOUND: OsStatus = -25300;

/// The Keychain service of the daemon's secrets.
pub const SERVICE: &str = "NexoraBridge";

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecClass: CFStringRef;
    static kSecClassGenericPassword: CFStringRef;
    static kSecAttrService: CFStringRef;
    static kSecAttrAccount: CFStringRef;
    static kSecAttrLabel: CFStringRef;
    static kSecValueData: CFStringRef;
    static kSecReturnData: CFStringRef;
    static kSecMatchLimit: CFStringRef;
    static kSecMatchLimitOne: CFStringRef;

    fn SecItemAdd(attributes: CFDictionaryRef, result: *mut CFTypeRef) -> OsStatus;
    fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OsStatus;
    fn SecItemUpdate(query: CFDictionaryRef, changes: CFDictionaryRef) -> OsStatus;
    fn SecItemDelete(query: CFDictionaryRef) -> OsStatus;
}

/// A constant of the Security framework as a CF object.
fn constant(key: &CFStringRef) -> CFType {
    // SAFETY: the Security framework's constants are valid CFStrings for the life of the
    // process; the get rule takes a new reference instead of stealing one.
    unsafe { CFString::wrap_under_get_rule(*key) }.as_CFType()
}

fn dictionary(pairs: &[(CFType, CFType)]) -> CFDictionary<CFType, CFType> {
    CFDictionary::from_CFType_pairs(pairs)
}

fn failed(call: &str, status: OsStatus) -> PlatformError {
    PlatformError::Os(format!("{call} returned {status}"))
}

pub struct MacSecretStore {
    service: String,
}

impl MacSecretStore {
    pub fn new() -> Self {
        Self::with_service(SERVICE)
    }

    /// Another service, so tests do not touch the real key.
    pub fn with_service(service: &str) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// The pairs that find the item called `name`.
    fn item(&self, name: &str) -> Result<Vec<(CFType, CFType)>> {
        if !is_secret_name(name) {
            return Err(PlatformError::Os(format!(
                "not a valid secret name: {name:?}"
            )));
        }
        // SAFETY: reading constants of the Security framework, see `constant`.
        Ok(unsafe {
            vec![
                (constant(&kSecClass), constant(&kSecClassGenericPassword)),
                (
                    constant(&kSecAttrService),
                    CFString::new(&self.service).as_CFType(),
                ),
                (constant(&kSecAttrAccount), CFString::new(name).as_CFType()),
            ]
        })
    }
}

impl Default for MacSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStore for MacSecretStore {
    fn load(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let mut query = self.item(name)?;
        // SAFETY: reading constants of the Security framework, see `constant`.
        unsafe {
            query.push((
                constant(&kSecReturnData),
                CFBoolean::true_value().as_CFType(),
            ));
            query.push((constant(&kSecMatchLimit), constant(&kSecMatchLimitOne)));
        }
        let query = dictionary(&query);
        let mut result: CFTypeRef = ptr::null();
        // SAFETY: `query` is a valid dictionary and `result` a valid place for the answer.
        let status = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut result) };
        match status {
            ERR_SEC_SUCCESS if !result.is_null() => {
                // SAFETY: with kSecReturnData and one match the result is a CFData that we
                // own (create rule).
                let data = unsafe { CFData::wrap_under_create_rule(result.cast()) };
                Ok(Some(data.bytes().to_vec()))
            }
            ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            status => Err(failed("SecItemCopyMatching", status)),
        }
    }

    fn save(&self, name: &str, secret: &[u8]) -> Result<()> {
        let item = self.item(name)?;
        let value = CFData::from_buffer(secret).as_CFType();
        // SAFETY: reading a constant of the Security framework, see `constant`.
        let value_key = unsafe { constant(&kSecValueData) };
        let changes = dictionary(&[(value_key.clone(), value.clone())]);
        let query = dictionary(&item);
        // SAFETY: both dictionaries are valid for the call.
        let status =
            unsafe { SecItemUpdate(query.as_concrete_TypeRef(), changes.as_concrete_TypeRef()) };
        if status != ERR_SEC_ITEM_NOT_FOUND {
            return match status {
                ERR_SEC_SUCCESS => Ok(()),
                status => Err(failed("SecItemUpdate", status)),
            };
        }
        let mut attributes = item;
        attributes.push((value_key, value));
        // SAFETY: reading a constant of the Security framework, see `constant`.
        let label_key = unsafe { constant(&kSecAttrLabel) };
        let label = format!("Nexora Bridge {name}");
        attributes.push((label_key, CFString::new(&label).as_CFType()));
        let attributes = dictionary(&attributes);
        // SAFETY: a valid dictionary; no result is asked for.
        let status = unsafe { SecItemAdd(attributes.as_concrete_TypeRef(), ptr::null_mut()) };
        match status {
            ERR_SEC_SUCCESS => Ok(()),
            status => Err(failed("SecItemAdd", status)),
        }
    }

    fn delete(&self, name: &str) -> Result<()> {
        let query = dictionary(&self.item(name)?);
        // SAFETY: a valid dictionary for the call.
        match unsafe { SecItemDelete(query.as_concrete_TypeRef()) } {
            ERR_SEC_SUCCESS | ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            status => Err(failed("SecItemDelete", status)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_names_are_refused_before_the_keychain_is_asked() {
        let store = MacSecretStore::with_service("NexoraBridgeTest");
        assert!(store.load("../key").is_err());
        assert!(store.save("a b", b"x").is_err());
        assert!(store.delete("").is_err());
    }

    /// Uses the real login Keychain, under a test service. macOS may ask for access.
    /// `cargo test -p nb-platform-mac -- --ignored keychain`
    #[test]
    #[ignore]
    fn keychain_round_trip() {
        let store = MacSecretStore::with_service("NexoraBridgeTest");
        store.delete("round-trip").unwrap();
        assert_eq!(store.load("round-trip").unwrap(), None);
        store.save("round-trip", b"first").unwrap();
        assert_eq!(store.load("round-trip").unwrap().unwrap(), b"first");
        store.save("round-trip", &[0, 255, 7]).unwrap();
        assert_eq!(store.load("round-trip").unwrap().unwrap(), [0, 255, 7]);
        store.delete("round-trip").unwrap();
        store.delete("round-trip").unwrap();
        assert_eq!(store.load("round-trip").unwrap(), None);
    }
}
