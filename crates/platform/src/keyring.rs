//! OS keyring adapters enforcing PRD §7.1: secrets are NEVER written to
//! plaintext files on disk. When no OS keyring backend is available,
//! [`SystemKeyringStore`] strictly fails closed with
//! [`CoreError::KeyringUnavailable`].

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use rustune_core::error::{CoreError, CoreResult};
use rustune_core::traits::SecretStore;

fn validate_secret_key(key: &str) -> CoreResult<()> {
    if key.trim().is_empty() || key.contains('\0') {
        return Err(CoreError::InvalidInput(
            "secret key cannot be empty or contain NUL".to_string(),
        ));
    }
    Ok(())
}

/// In-memory secret store intended for unit tests and headless runs.
///
/// Values live strictly in process memory and are never persisted to disk.
#[derive(Default)]
pub struct InMemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
}

impl fmt::Debug for InMemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.entries.lock().map(|e| e.len()).unwrap_or(0);
        f.debug_struct("InMemorySecretStore")
            .field("entry_count", &count)
            .field("entries", &"<redacted>")
            .finish()
    }
}

impl InMemorySecretStore {
    /// Creates an empty in-memory secret store.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_entries(&self) -> CoreResult<std::sync::MutexGuard<'_, HashMap<String, String>>> {
        self.entries
            .lock()
            .map_err(|_| CoreError::KeyringUnavailable("in-memory store lock poisoned".to_string()))
    }
}

impl SecretStore for InMemorySecretStore {
    fn set_secret(&self, key: &str, value: &str) -> CoreResult<()> {
        validate_secret_key(key)?;
        let mut entries = self.lock_entries()?;
        entries.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get_secret(&self, key: &str) -> CoreResult<Option<String>> {
        validate_secret_key(key)?;
        let entries = self.lock_entries()?;
        Ok(entries.get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> CoreResult<()> {
        validate_secret_key(key)?;
        let mut entries = self.lock_entries()?;
        entries.remove(key);
        Ok(())
    }
}

/// System OS keyring adapter (Windows Credential Manager / Linux Secret Service).
///
/// By security contract (PRD §7.1), this adapter strictly refuses any plaintext
/// file fallback: if the platform keyring backend is unavailable in the current
/// build/environment, every operation returns `CoreError::KeyringUnavailable`.
#[derive(Debug, Clone)]
pub struct SystemKeyringStore {
    service_name: String,
}

impl Default for SystemKeyringStore {
    fn default() -> Self {
        Self::new("com.zxwyvern.rustune")
    }
}

impl SystemKeyringStore {
    /// Creates a new adapter scoped to `service_name`.
    pub fn new(service_name: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
        }
    }

    /// Returns the keyring service identifier.
    pub fn service_name(&self) -> &str {
        &self.service_name
    }

    fn map_keyring_error(&self, err: keyring::Error) -> CoreError {
        CoreError::KeyringUnavailable(format!(
            "OS keyring error for service '{}': {err}; refusing plaintext file fallback",
            self.service_name
        ))
    }

    fn validate_service_and_key(&self, key: &str) -> CoreResult<()> {
        if self.service_name.trim().is_empty() || self.service_name.contains('\0') {
            return Err(CoreError::InvalidInput(
                "keyring service name cannot be empty or contain NUL".into(),
            ));
        }
        validate_secret_key(key)
    }
}

impl SecretStore for SystemKeyringStore {
    fn set_secret(&self, key: &str, value: &str) -> CoreResult<()> {
        self.validate_service_and_key(key)?;
        let entry =
            keyring::Entry::new(&self.service_name, key).map_err(|e| self.map_keyring_error(e))?;
        entry
            .set_password(value)
            .map_err(|e| self.map_keyring_error(e))
    }

    fn get_secret(&self, key: &str) -> CoreResult<Option<String>> {
        self.validate_service_and_key(key)?;
        let entry =
            keyring::Entry::new(&self.service_name, key).map_err(|e| self.map_keyring_error(e))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(self.map_keyring_error(err)),
        }
    }

    fn delete_secret(&self, key: &str) -> CoreResult<()> {
        self.validate_service_and_key(key)?;
        let entry =
            keyring::Entry::new(&self.service_name, key).map_err(|e| self.map_keyring_error(e))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(self.map_keyring_error(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_store_set_get_delete() {
        let store = InMemorySecretStore::new();
        assert_eq!(store.get_secret("yt_cookie").unwrap(), None);

        store.set_secret("yt_cookie", "SID=secret123").unwrap();
        assert_eq!(
            store.get_secret("yt_cookie").unwrap(),
            Some("SID=secret123".to_string())
        );

        store.delete_secret("yt_cookie").unwrap();
        assert_eq!(store.get_secret("yt_cookie").unwrap(), None);
    }

    #[test]
    fn in_memory_store_rejects_empty_and_nul_keys_and_redacts_debug() {
        let store = InMemorySecretStore::new();
        assert!(matches!(
            store.set_secret("  ", "value"),
            Err(CoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.get_secret("  "),
            Err(CoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.delete_secret("bad\0key"),
            Err(CoreError::InvalidInput(_))
        ));

        store
            .set_secret("yt_cookie", "SAPISID=super-secret-value")
            .unwrap();
        let debug_repr = format!("{store:?}");
        assert!(!debug_repr.contains("super-secret-value"));
        assert!(debug_repr.contains("<redacted>"));
    }

    #[test]
    fn system_keyring_never_falls_back_to_plaintext() {
        let store = SystemKeyringStore::new("com.zxwyvern.rustune.test");
        assert_eq!(store.service_name(), "com.zxwyvern.rustune.test");
        assert!(matches!(
            store.set_secret("  ", "secret"),
            Err(CoreError::InvalidInput(_))
        ));

        match store.set_secret("probe-token", "secret") {
            Ok(()) => {
                assert_eq!(
                    store.get_secret("probe-token").unwrap(),
                    Some("secret".to_string())
                );
                store.delete_secret("probe-token").unwrap();
                assert_eq!(store.get_secret("probe-token").unwrap(), None);
            }
            Err(CoreError::KeyringUnavailable(_)) => {
                assert!(matches!(
                    store.get_secret("probe-token"),
                    Err(CoreError::KeyringUnavailable(_))
                ));
                assert!(matches!(
                    store.delete_secret("probe-token"),
                    Err(CoreError::KeyringUnavailable(_))
                ));
            }
            Err(other) => panic!("unexpected keyring error: {other}"),
        }
    }
}
