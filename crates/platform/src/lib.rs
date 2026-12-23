//! `musictify-platform` — OS keyring, media transport controls, and tray state.

pub mod keyring;
pub mod media;

pub use keyring::{InMemorySecretStore, SystemKeyringStore};
pub use media::{NoopMediaController, TrayState};
