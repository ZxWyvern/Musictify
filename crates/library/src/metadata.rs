//! Audio tag & duration reader backed by `lofty` (PRD §3.1, F-05, F-15).
//!
//! Safely extracts `title`, `artist`, `album`, `genre`, `duration_ms`, and
//! embedded cover-art presence from MP3 (ID3), FLAC/Ogg (Vorbis Comments),
//! M4A/AAC (MP4 atoms), and Opus containers. Returns [`AudioMetadata::default`]
//! when a file has no readable tags so scanning never fails on minimal files.

use std::fs;
use std::path::Path;

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, Tag, TagExt};

/// Extracted metadata fields from an audio file on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub duration_ms: Option<u64>,
    pub has_cover_art: bool,
}

/// Reads metadata tags and stream duration from `path` via `lofty`.
///
/// Missing or malformed tag frames are tolerated and left as `None` so the
/// scanner can fall back cleanly to filename parsing.
pub fn read_audio_metadata(path: &Path) -> AudioMetadata {
    let Ok(probe) = Probe::open(path) else {
        return AudioMetadata::default();
    };
    let probe = probe.options(ParseOptions::new().read_properties(true).read_tags(true));
    let Ok(tagged_file) = probe.read() else {
        return AudioMetadata::default();
    };

    let duration_ms = Some(tagged_file.properties().duration().as_millis() as u64);
    let mut meta = AudioMetadata {
        duration_ms,
        ..AudioMetadata::default()
    };

    if let Some(tag) = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag())
    {
        meta.title = tag.title().and_then(non_empty_trimmed);
        meta.artist = tag.artist().and_then(non_empty_trimmed);
        meta.album = tag.album().and_then(non_empty_trimmed);
        meta.genre = tag.genre().and_then(non_empty_trimmed);
        meta.has_cover_art = !tag.pictures().is_empty();
    }

    meta
}

/// Reads metadata from a `yt-dlp` `<audio_stem>.info.json` sidecar file.
///
/// The sidecar is kept on disk so rescans preserve real titles/artists even
/// when the audio container has no embedded tags. Missing or invalid sidecars
/// are ignored.
pub fn read_yt_dlp_sidecar_metadata(audio_path: &Path) -> Option<AudioMetadata> {
    let stem = audio_path.file_stem()?;
    let info_path = audio_path
        .parent()?
        .join(format!("{}.info.json", stem.to_string_lossy()));
    let raw = fs::read_to_string(info_path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;

    let title = value
        .get("track")
        .or_else(|| value.get("title"))
        .and_then(|v| v.as_str())
        .and_then(non_empty_trimmed);
    let artist = value
        .get("artist")
        .or_else(|| value.get("creator"))
        .or_else(|| value.get("uploader"))
        .or_else(|| value.get("channel"))
        .and_then(|v| v.as_str())
        .and_then(non_empty_trimmed)
        .map(|s| {
            s.strip_suffix(" - Topic")
                .map(str::trim)
                .filter(|trimmed| !trimmed.is_empty())
                .unwrap_or(&s)
                .to_string()
        });
    let album = value
        .get("album")
        .and_then(|v| v.as_str())
        .and_then(non_empty_trimmed);
    let duration_ms = value
        .get("duration")
        .and_then(|v| v.as_f64())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| (d * 1000.0) as u64);

    Some(AudioMetadata {
        title,
        artist,
        album,
        genre: None,
        duration_ms,
        has_cover_art: false,
    })
}

/// Writes `title`, `artist`, `album`, and `genre` tags into `path` using `lofty` (F-15).
///
/// Preserves any existing tag container on the file when possible, or creates
/// the file type's primary tag type when none exists yet.
pub fn write_audio_metadata(path: &Path, meta: &AudioMetadata) -> Result<(), String> {
    let probe = Probe::open(path)
        .map_err(|err| format!("Could not open {} for tagging: {err}", path.display()))?
        .options(ParseOptions::new().read_properties(false).read_tags(true));
    let mut tagged_file = probe
        .read()
        .map_err(|err| format!("Could not parse {} for tagging: {err}", path.display()))?;

    let tag_type = tagged_file.primary_tag_type();
    if tagged_file.primary_tag().is_none() {
        tagged_file.insert_tag(Tag::new(tag_type));
    }

    let Some(tag) = tagged_file.primary_tag_mut() else {
        return Err(format!("No writable tag container for {}", path.display()));
    };

    if let Some(title) = meta.title.as_deref().filter(|s| !s.trim().is_empty()) {
        tag.set_title(title.trim().to_string());
    }
    if let Some(artist) = meta.artist.as_deref().filter(|s| !s.trim().is_empty()) {
        tag.set_artist(artist.trim().to_string());
    }
    if let Some(album) = meta.album.as_deref().filter(|s| !s.trim().is_empty()) {
        tag.set_album(album.trim().to_string());
    }
    if let Some(genre) = meta.genre.as_deref().filter(|s| !s.trim().is_empty()) {
        tag.set_genre(genre.trim().to_string());
    }

    tag.save_to_path(path, WriteOptions::default())
        .map_err(|err| format!("Could not save tags to {}: {err}", path.display()))
}

fn non_empty_trimmed(val: impl AsRef<str>) -> Option<String> {
    let trimmed = val.as_ref().trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_empty_file_returns_default_metadata() {
        let missing = read_audio_metadata(Path::new("/nonexistent/rustune_no_such_track.flac"));
        assert_eq!(missing, AudioMetadata::default());
    }
}
