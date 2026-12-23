use crate::error::CoreResult;
use crate::model::{DownloadItem, PlayEvent, Playlist, Track};

/// Abstraction over persistent library storage.
pub trait LibraryStore: Send + Sync {
    fn upsert_track(&self, track: &Track) -> CoreResult<()>;
    fn list_tracks(&self, offset: usize, limit: usize) -> CoreResult<Vec<Track>>;
    fn search_tracks(&self, prefix: &str, limit: usize) -> CoreResult<Vec<Track>>;
    fn create_playlist(&self, playlist: &Playlist) -> CoreResult<()>;
    fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> CoreResult<()>;
    fn list_playlists(&self) -> CoreResult<Vec<Playlist>>;
    fn record_play_event(&self, event: &PlayEvent) -> CoreResult<()>;
    fn list_play_events(&self, limit: usize) -> CoreResult<Vec<PlayEvent>>;
    fn enqueue_download(&self, item: &DownloadItem) -> CoreResult<()>;
}

/// Abstraction over the audio playback engine.
pub trait AudioPlayer: Send + Sync {
    fn play(&mut self, track_path: &str) -> CoreResult<()>;
    fn pause(&mut self) -> CoreResult<()>;
    fn resume(&mut self) -> CoreResult<()>;
    fn stop(&mut self) -> CoreResult<()>;
    fn seek_ms(&mut self, position_ms: u64) -> CoreResult<()>;
    fn set_volume(&mut self, volume: f32) -> CoreResult<()>;
    fn position_ms(&self) -> u64;
    fn is_playing(&self) -> bool;
}

/// OS-backed secret storage (never writes plaintext secrets to disk).
pub trait SecretStore: Send + Sync {
    fn set_secret(&self, key: &str, value: &str) -> CoreResult<()>;
    fn get_secret(&self, key: &str) -> CoreResult<Option<String>>;
    fn delete_secret(&self, key: &str) -> CoreResult<()>;
}

/// Abstraction over OS media transport controls (SMTC / MPRIS).
pub trait MediaController: Send + Sync {
    fn set_metadata(&self, track: Option<&Track>) -> CoreResult<()>;
    fn set_playing(&self, playing: bool) -> CoreResult<()>;
}
