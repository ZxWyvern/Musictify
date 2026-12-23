//! Audio tag & duration reader backed by `lofty` (PRD §3.1, F-05, F-15).
//!
//! Safely extracts `title`, `artist`, `album`, `genre`, `duration_ms`, and
//! embedded cover-art presence from MP3 (ID3), FLAC/Ogg (Vorbis Comments),
//! M4A/AAC (MP4 atoms), and Opus containers. Returns [`AudioMetadata::default`]
//! when a file has no readable tags so scanning never fails on minimal files.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt};
use sha2::{Digest, Sha256};

use crate::error::LibraryError;

/// Fixed read buffer size (64 KiB) used when streaming files for SHA-256 hashing.
const HASH_BUFFER_BYTES: usize = 64 * 1024;
/// Maximum allowed `.info.json` sidecar file size (4 MiB).
const MAX_SIDECAR_JSON_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum plausible track duration accepted from untrusted sidecar JSON (24 hours).
const MAX_SIDECAR_DURATION_SECS: f64 = 86_400.0;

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

/// Optional ReplayGain track loudness normalization tags extracted from an audio file.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ReplayGainTags {
    /// Track gain adjustment in decibels (`REPLAYGAIN_TRACK_GAIN`), e.g. `-6.50`.
    pub track_gain_db: Option<f32>,
    /// Linear peak sample amplitude (`REPLAYGAIN_TRACK_PEAK`), e.g. `0.985`.
    pub track_peak: Option<f32>,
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

    let duration_ms =
        Some(u64::try_from(tagged_file.properties().duration().as_millis()).unwrap_or(u64::MAX));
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
    let mut info_name = stem.to_os_string();
    info_name.push(".info.json");
    let info_path = audio_path.parent()?.join(info_name);
    let meta = fs::symlink_metadata(&info_path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_SIDECAR_JSON_BYTES {
        return None;
    }
    let mut raw = String::new();
    File::open(&info_path)
        .ok()?
        .take(MAX_SIDECAR_JSON_BYTES + 1)
        .read_to_string(&mut raw)
        .ok()?;
    if raw.len() as u64 > MAX_SIDECAR_JSON_BYTES {
        return None;
    }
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
        .map(|d| (d.min(MAX_SIDECAR_DURATION_SECS) * 1000.0) as u64);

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

/// Reads optional `REPLAYGAIN_TRACK_GAIN` (dB) and `REPLAYGAIN_TRACK_PEAK` (linear)
/// tags from `path` via `lofty`.
///
/// Returns `None` when the file is unreadable or neither ReplayGain tag is present
/// with a valid finite numeric value.
pub fn read_replaygain_tags(path: &Path) -> Option<ReplayGainTags> {
    let probe = Probe::open(path).ok()?;
    let tagged_file = probe
        .options(ParseOptions::new().read_properties(false).read_tags(true))
        .read()
        .ok()?;

    let mut gain_db = None;
    let mut peak = None;

    if let Some(primary) = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag())
    {
        (gain_db, peak) = extract_replaygain_from_tag(primary);
    }

    if gain_db.is_none() || peak.is_none() {
        for tag in tagged_file.tags() {
            let (tag_gain, tag_peak) = extract_replaygain_from_tag(tag);
            if gain_db.is_none() {
                gain_db = tag_gain;
            }
            if peak.is_none() {
                peak = tag_peak;
            }
            if gain_db.is_some() && peak.is_some() {
                break;
            }
        }
    }

    if gain_db.is_none() && peak.is_none() {
        None
    } else {
        Some(ReplayGainTags {
            track_gain_db: gain_db,
            track_peak: peak,
        })
    }
}

/// Computes a bounded-memory streaming SHA-256 hex digest for `path`.
///
/// Reads the file through a fixed 64 KiB buffer so large lossless audio files
/// never materialize into memory during library scanning.
///
/// # Errors
///
/// Returns [`LibraryError::Io`] if `path` cannot be opened or read.
pub fn compute_file_content_hash(path: &Path) -> Result<String, LibraryError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; HASH_BUFFER_BYTES];

    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn extract_replaygain_from_tag(tag: &Tag) -> (Option<f32>, Option<f32>) {
    let gain_raw = tag.get_string(ItemKey::ReplayGainTrackGain);
    let peak_raw = tag.get_string(ItemKey::ReplayGainTrackPeak);

    (
        gain_raw.and_then(parse_replaygain_gain_db),
        peak_raw.and_then(parse_replaygain_peak),
    )
}

fn parse_replaygain_gain_db(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    let without_unit = if trimmed.len() >= 2
        && trimmed.as_bytes()[trimmed.len() - 2..].eq_ignore_ascii_case(b"db")
    {
        trimmed[..trimmed.len() - 2].trim()
    } else {
        trimmed
    };
    without_unit.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_replaygain_peak(raw: &str) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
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
    use lofty::tag::TagType;
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn missing_or_empty_file_returns_default_metadata() {
        let missing = read_audio_metadata(Path::new("/nonexistent/rustune_no_such_track.flac"));
        assert_eq!(missing, AudioMetadata::default());
        assert_eq!(
            read_replaygain_tags(Path::new("/nonexistent/rustune_no_such_track.flac")),
            None
        );
    }

    #[test]
    fn parses_replaygain_gain_and_peak_strings() {
        assert_eq!(parse_replaygain_gain_db("-6.43 dB"), Some(-6.43));
        assert_eq!(parse_replaygain_gain_db("+1.25dB"), Some(1.25));
        assert_eq!(parse_replaygain_gain_db("  -3.5 DB  "), Some(-3.5));
        assert_eq!(parse_replaygain_gain_db("0.0"), Some(0.0));
        assert_eq!(parse_replaygain_gain_db("NaN dB"), None);
        assert_eq!(parse_replaygain_gain_db("invalid"), None);

        assert_eq!(parse_replaygain_peak(" 0.9851 "), Some(0.9851));
        assert_eq!(parse_replaygain_peak("1.0"), Some(1.0));
        assert_eq!(parse_replaygain_peak("-0.1"), None);
        assert_eq!(parse_replaygain_peak("inf"), None);
    }

    #[test]
    fn reads_replaygain_tags_from_tagged_audio_file() {
        let dir = tempdir().unwrap();
        let mp3_path = dir.path().join("gain_test.mp3");

        // Single valid MPEG1 Layer III 128kbps 44.1kHz frame (417 bytes).
        let mut frame = vec![0u8; 417];
        frame[0] = 0xFF;
        frame[1] = 0xFB;
        frame[2] = 0x90;
        frame[3] = 0x00;
        fs::write(&mp3_path, &frame).unwrap();

        assert_eq!(read_replaygain_tags(&mp3_path), None);

        let mut tag = Tag::new(TagType::Id3v2);
        tag.insert_text(ItemKey::ReplayGainTrackGain, "-6.42 dB".to_string());
        tag.insert_text(ItemKey::ReplayGainTrackPeak, "0.9851".to_string());
        tag.save_to_path(&mp3_path, WriteOptions::default())
            .unwrap();

        let tags = read_replaygain_tags(&mp3_path).expect("replaygain tags");
        assert_eq!(tags.track_gain_db, Some(-6.42));
        assert_eq!(tags.track_peak, Some(0.9851));
    }

    #[test]
    fn computes_bounded_streaming_sha256_content_hash() {
        let dir = tempdir().unwrap();
        let path_a = dir.path().join("a.flac");
        let path_b = dir.path().join("b.flac");

        // Exceed HASH_BUFFER_BYTES (64 KiB) to verify multi-chunk streaming.
        let payload_a = vec![0x5Au8; 150_000];
        let mut payload_b = payload_a.clone();
        payload_b[100_000] ^= 0x01;

        fs::write(&path_a, &payload_a).unwrap();
        fs::write(&path_b, &payload_b).unwrap();

        let hash_a = compute_file_content_hash(&path_a).unwrap();
        let hash_b = compute_file_content_hash(&path_b).unwrap();

        let expected_a = format!("{:x}", Sha256::digest(&payload_a));
        assert_eq!(hash_a, expected_a);
        assert_eq!(hash_a.len(), 64);
        assert_ne!(hash_a, hash_b);
    }

    #[test]
    fn sidecar_metadata_clamps_huge_durations_and_ignores_invalid_json() {
        let dir = tempdir().unwrap();
        let audio = dir.path().join("track.m4a");
        fs::write(&audio, b"fake").unwrap();

        fs::write(
            dir.path().join("track.info.json"),
            r#"{"title":"Test","duration":1e30}"#,
        )
        .unwrap();
        let meta = read_yt_dlp_sidecar_metadata(&audio).unwrap();
        assert_eq!(meta.duration_ms, Some(86_400_000));

        fs::write(dir.path().join("track.info.json"), b"{not json").unwrap();
        assert_eq!(read_yt_dlp_sidecar_metadata(&audio), None);
    }
}
