//! Secrets kept with DPAPI: encrypted for the current Windows user, one file each.

use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use nb_platform::{is_secret_name, PlatformError, Result, SecretStore};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

/// Mixed into the encryption, so that another program of the same user cannot decrypt a file
/// without knowing this value.
const ENTROPY: &[u8] = b"nexora-bridge secret v1";
const EXTENSION: &str = "dpapi";

pub struct WinSecretStore {
    dir: PathBuf,
}

impl WinSecretStore {
    /// Secrets go to `dir`, which is created when the first one is saved.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `%APPDATA%\NexoraBridge`, next to `config.toml`.
    pub fn in_app_data() -> Result<Self> {
        let base =
            std::env::var_os("APPDATA").ok_or(PlatformError::Os("APPDATA is not set".into()))?;
        Ok(Self::new(PathBuf::from(base).join("NexoraBridge")))
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        if !is_secret_name(name) {
            return Err(PlatformError::Os(format!(
                "not a valid secret name: {name:?}"
            )));
        }
        Ok(self.dir.join(name).with_extension(EXTENSION))
    }
}

impl SecretStore for WinSecretStore {
    fn load(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = self.path(name)?;
        match std::fs::read(&path) {
            Ok(sealed) => crypt(&sealed, Direction::Open).map(Some),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error("read", &path, e)),
        }
    }

    fn save(&self, name: &str, secret: &[u8]) -> Result<()> {
        let path = self.path(name)?;
        let sealed = crypt(secret, Direction::Seal)?;
        std::fs::create_dir_all(&self.dir).map_err(|e| io_error("create", &self.dir, e))?;
        // Written next to it first, so that a crash never leaves half a key behind.
        let part = path.with_extension("part");
        std::fs::write(&part, sealed).map_err(|e| io_error("write", &part, e))?;
        std::fs::rename(&part, &path).map_err(|e| io_error("replace", &path, e))
    }

    fn delete(&self, name: &str) -> Result<()> {
        let path = self.path(name)?;
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(io_error("delete", &path, e)),
            _ => Ok(()),
        }
    }
}

fn io_error(what: &str, path: &std::path::Path, e: io::Error) -> PlatformError {
    PlatformError::Os(format!("could not {what} {}: {e}", path.display()))
}

#[derive(Clone, Copy)]
enum Direction {
    Seal,
    Open,
}

fn crypt(data: &[u8], direction: Direction) -> Result<Vec<u8>> {
    let input = blob(data)?;
    let entropy = blob(ENTROPY)?;
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // No dialog may ever appear: the daemon runs without a window.
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: `input` and `entropy` point to live slices that DPAPI only reads; the other
    // optional pointers are null, and `out` is valid to write to.
    let ok = unsafe {
        match direction {
            Direction::Seal => {
                CryptProtectData(&input, null(), &entropy, null(), null(), flags, &mut out)
            }
            Direction::Open => CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                flags,
                &mut out,
            ),
        }
    };
    if ok == 0 {
        let call = match direction {
            Direction::Seal => "CryptProtectData",
            Direction::Open => "CryptUnprotectData",
        };
        return Err(PlatformError::Os(format!(
            "{call}: {}",
            io::Error::last_os_error()
        )));
    }
    let len = out.cbData as usize;
    let mut result = Vec::new();
    if !out.pbData.is_null() {
        // SAFETY: on success `out` holds `len` bytes that DPAPI allocated with LocalAlloc.
        // They are copied, wiped, because they may be the plain secret, and freed once.
        unsafe {
            result.extend_from_slice(std::slice::from_raw_parts(out.pbData, len));
            std::ptr::write_bytes(out.pbData, 0, len);
            LocalFree(out.pbData.cast());
        }
    }
    Ok(result)
}

/// DPAPI takes `*mut` but only reads the input.
fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    let len =
        u32::try_from(data.len()).map_err(|_| PlatformError::Os("secret too large".into()))?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: data.as_ptr().cast_mut(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder per test, removed at the end.
    struct Dir(PathBuf);

    impl Dir {
        fn new(test: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("nb-secrets-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_secret_survives_the_round_trip_and_is_not_stored_in_plain() {
        let dir = Dir::new("round-trip");
        let store = WinSecretStore::new(&dir.0);
        let secret: Vec<u8> = (0..=255).collect();
        assert_eq!(store.load("device-key").unwrap(), None);
        store.save("device-key", &secret).unwrap();
        assert_eq!(store.load("device-key").unwrap(), Some(secret.clone()));

        let file = std::fs::read(dir.0.join("device-key.dpapi")).unwrap();
        assert!(!file.windows(secret.len()).any(|w| w == secret));
        assert!(!dir.0.join("device-key.part").exists());

        store.save("device-key", b"new").unwrap();
        assert_eq!(
            store.load("device-key").unwrap().as_deref(),
            Some(&b"new"[..])
        );
        store.save("empty", b"").unwrap();
        assert_eq!(store.load("empty").unwrap(), Some(Vec::new()));
    }

    #[test]
    fn deleting_twice_is_fine() {
        let dir = Dir::new("delete");
        let store = WinSecretStore::new(&dir.0);
        store.save("k", b"x").unwrap();
        store.delete("k").unwrap();
        store.delete("k").unwrap();
        assert_eq!(store.load("k").unwrap(), None);
    }

    #[test]
    fn a_damaged_file_or_a_bad_name_is_an_error() {
        let dir = Dir::new("damaged");
        let store = WinSecretStore::new(&dir.0);
        store.save("k", b"secret").unwrap();
        let path = dir.0.join("k.dpapi");
        let mut file = std::fs::read(&path).unwrap();
        let last = file.len() - 1;
        file[last] ^= 1;
        std::fs::write(&path, file).unwrap();
        assert!(store.load("k").is_err());
        assert!(store.save("../k", b"x").is_err());
        assert!(store.load("a.b").is_err());
    }

    #[test]
    fn the_entropy_is_needed_to_open_a_secret() {
        let sealed = crypt(b"secret", Direction::Seal).unwrap();
        let input = blob(&sealed).unwrap();
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        // SAFETY: as in `crypt`, without entropy.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        assert_eq!(ok, 0);
    }
}
