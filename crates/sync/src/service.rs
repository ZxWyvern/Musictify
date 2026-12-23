use std::fmt;

use rustune_core::{CoreError, CoreResult, SecretStore};

use crate::cookies::filter_youtube_cookies;

/// Secret key used inside the OS keyring for YouTube Music session cookies.
pub const SESSION_COOKIES_KEY: &str = "ytmusic_session_cookies";

/// Mandatory user-facing warning shown before enabling experimental cookie-based sync.
pub const EXPERIMENTAL_COOKIE_AUTH_WARNING: &str = "Experimental feature: YouTube Music cookie \
authentication uses unofficial endpoints, may break at any time, and is strictly limited to \
music.youtube.com and .youtube.com cookies stored in your OS keyring.";

/// YouTube Music synchronization facade backed strictly by an OS `SecretStore`.
///
/// Secrets are never written to disk by this service.
pub struct YtMusicSync {
    secret_store: Box<dyn SecretStore>,
}

impl fmt::Debug for YtMusicSync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("YtMusicSync")
            .field("secret_store", &"<redacted>")
            .finish()
    }
}

impl YtMusicSync {
    /// Creates a new sync service using the provided `SecretStore`.
    pub fn new(secret_store: Box<dyn SecretStore>) -> Self {
        Self { secret_store }
    }

    /// Returns the mandatory warning message for experimental cookie-based auth.
    pub fn experimental_warning(&self) -> &'static str {
        EXPERIMENTAL_COOKIE_AUTH_WARNING
    }

    /// Filters raw cookies down to `music.youtube.com` and `.youtube.com` only,
    /// discarding all other domains immediately from memory, and stores the result
    /// in the OS `SecretStore`.
    pub fn store_session_cookies(&self, raw_netscape_or_header: &str) -> CoreResult<()> {
        let filtered = filter_youtube_cookies(raw_netscape_or_header);
        if filtered.is_empty() {
            return Err(CoreError::InvalidInput(
                "no valid music.youtube.com or .youtube.com cookies found".into(),
            ));
        }
        self.secret_store.set_secret(SESSION_COOKIES_KEY, &filtered)
    }

    /// Returns `true` if a YouTube Music session cookie entry exists in the keyring.
    pub fn has_session(&self) -> CoreResult<bool> {
        Ok(self
            .secret_store
            .get_secret(SESSION_COOKIES_KEY)?
            .is_some_and(|s| !s.trim().is_empty()))
    }

    /// Deletes any stored YouTube Music session cookies from the keyring.
    pub fn clear_session(&self) -> CoreResult<()> {
        self.secret_store.delete_secret(SESSION_COOKIES_KEY)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct MockKeyring(Arc<Mutex<HashMap<String, String>>>);

    impl SecretStore for MockKeyring {
        fn set_secret(&self, key: &str, value: &str) -> CoreResult<()> {
            self.0
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn get_secret(&self, key: &str) -> CoreResult<Option<String>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }

        fn delete_secret(&self, key: &str) -> CoreResult<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn stores_only_filtered_cookies_in_secret_store() {
        let keyring = MockKeyring::default();
        let inspect = keyring.clone();
        let sync = YtMusicSync::new(Box::new(keyring));

        assert!(!sync.has_session().unwrap());
        assert!(sync.experimental_warning().contains("Experimental"));

        let raw = "\
.google.com\tTRUE\t/\tTRUE\t1800000000\tSID\tgoogle-do-not-store
music.youtube.com\tTRUE\t/\tTRUE\t1800000000\tSAPISID\tytm-only-value
";
        sync.store_session_cookies(raw).unwrap();
        assert!(sync.has_session().unwrap());

        let stored = inspect
            .get_secret(SESSION_COOKIES_KEY)
            .unwrap()
            .expect("secret should exist");
        assert!(stored.contains("ytm-only-value"));
        assert!(!stored.contains("google-do-not-store"));

        sync.clear_session().unwrap();
        assert!(!sync.has_session().unwrap());
    }

    #[test]
    fn rejects_payload_with_no_youtube_cookies() {
        let sync = YtMusicSync::new(Box::new(MockKeyring::default()));
        let res = sync.store_session_cookies(".google.com\tTRUE\t/\tTRUE\t1800000000\tSID\tsecret");
        assert!(res.is_err());
        assert!(!sync.has_session().unwrap());
    }
}
