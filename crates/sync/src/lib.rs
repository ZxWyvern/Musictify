//! Optional, experimental YouTube Music synchronization for Musictify.
//!
//! Strictly scopes cookies to `music.youtube.com` and `.youtube.com` and stores
//! credentials exclusively through [`musictify_core::SecretStore`].

pub mod cookies;
pub mod service;

pub use cookies::filter_youtube_cookies;
pub use service::{YtMusicSync, EXPERIMENTAL_COOKIE_AUTH_WARNING, SESSION_COOKIES_KEY};
