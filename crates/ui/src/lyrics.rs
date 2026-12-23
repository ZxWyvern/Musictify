//! Offline-first synced & plain lyrics engine backed by local `.lrc` files,
//! SQLite caching, and LRCLIB (`https://lrclib.net/api`).
//!
//! - Offline Strict mode (`offline_strict == true`) blocks all network calls.
//! - Uses `curl` / `curl.exe` via argv with `--proto =https` (never a shell).

use std::fs;
use std::path::Path;
use std::process::Command;

use rustune_core::Track;
use serde::Deserialize;

/// Official LRCLIB endpoints.
const LRCLIB_GET_ENDPOINT: &str = "https://lrclib.net/api/get";
const LRCLIB_SEARCH_ENDPOINT: &str = "https://lrclib.net/api/search";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Single timestamped line parsed from an LRC file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LrcLine {
    pub time_ms: u64,
    pub text: String,
}

/// Resolved lyrics payload ready for rendering in the GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsData {
    pub track_id: String,
    pub synced_lines: Vec<LrcLine>,
    pub plain_lines: Vec<String>,
    pub source: String,
}

/// Raw lyrics returned by LRCLIB or a local `.lrc` sidecar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedLyrics {
    pub synced_lrc: Option<String>,
    pub plain_lyrics: Option<String>,
    pub source: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibRecord {
    #[serde(default)]
    synced_lyrics: Option<String>,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    duration: Option<f64>,
}

/// Builds a [`LyricsData`] from raw synced/plain text fields.
pub fn build_lyrics_data(
    track_id: impl Into<String>,
    synced_lrc: Option<&str>,
    plain_lyrics: Option<&str>,
    source: impl Into<String>,
) -> LyricsData {
    let synced_lines = synced_lrc.map(parse_lrc).unwrap_or_default();
    let plain_lines = plain_lyrics
        .map(|raw| raw.lines().map(|l| l.trim_end().to_string()).collect())
        .unwrap_or_default();

    LyricsData {
        track_id: track_id.into(),
        synced_lines,
        plain_lines,
        source: source.into(),
    }
}

/// Parses an LRC string into timestamp-sorted [`LrcLine`] entries.
///
/// Supports `[mm:ss.xx]`, `[mm:ss.xxx]`, `[mm:ss]`, and multi-timestamp lines
/// such as `[00:12.00][01:05.00]Chorus`. Metadata tags (`[ar:...]`, `[ti:...]`)
/// are ignored.
pub fn parse_lrc(raw: &str) -> Vec<LrcLine> {
    let mut lines = Vec::new();

    for raw_line in raw.lines() {
        let mut rest = raw_line.trim();
        let mut timestamps = Vec::new();

        while rest.starts_with('[') {
            let Some(close_idx) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close_idx];
            if let Some(ms) = parse_lrc_timestamp(tag) {
                timestamps.push(ms);
                rest = rest[close_idx + 1..].trim_start();
            } else {
                // Metadata tag like [ar:Artist] or non-timestamp bracket.
                timestamps.clear();
                break;
            }
        }

        if timestamps.is_empty() {
            continue;
        }

        let text = rest.trim().to_string();
        for time_ms in timestamps {
            lines.push(LrcLine {
                time_ms,
                text: text.clone(),
            });
        }
    }

    lines.sort_by_key(|line| line.time_ms);
    lines
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (mins_raw, sec_raw) = tag.trim().split_once(':')?;
    let mins: u64 = mins_raw.trim().parse().ok()?;
    let (secs_part, frac_part) = match sec_raw.trim().split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (sec_raw.trim(), None),
    };
    let secs: u64 = secs_part.parse().ok()?;
    if secs >= 60 {
        return None;
    }

    let millis = match frac_part {
        None | Some("") => 0,
        Some(frac) => {
            let digits: String = frac.chars().take(3).collect();
            let val: u64 = digits.parse().ok()?;
            match digits.len() {
                1 => val * 100,
                2 => val * 10,
                _ => val,
            }
        }
    };

    Some(mins * 60_000 + secs * 1_000 + millis)
}

/// Returns the index of the currently active synced lyric line for `position_ms`.
pub fn active_lrc_index(lines: &[LrcLine], position_ms: u64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let idx = lines.partition_point(|line| line.time_ms <= position_ms);
    if idx == 0 {
        None
    } else {
        Some(idx - 1)
    }
}

/// Formats milliseconds as `[mm:ss]` for subtle lyric timestamp badges.
pub fn format_lrc_timestamp(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

/// Looks for a local `.lrc` sidecar file next to `audio_path` (100% offline).
pub fn load_sidecar_lrc(audio_path: &Path) -> Option<FetchedLyrics> {
    let lrc_path = audio_path.with_extension("lrc");
    let raw = fs::read_to_string(lrc_path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_synced = !parse_lrc(trimmed).is_empty();
    Some(FetchedLyrics {
        synced_lrc: has_synced.then(|| trimmed.to_string()),
        plain_lyrics: (!has_synced).then(|| trimmed.to_string()),
        source: "local .lrc".to_string(),
    })
}

#[cfg(windows)]
fn quiet_command(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(windows))]
fn quiet_command(program: &str) -> Command {
    Command::new(program)
}

/// Fetches synced/plain lyrics from LRCLIB over HTTPS (`curl` via argv).
///
/// Immediately returns an error when `offline_strict` is `true`.
pub fn fetch_lrclib_lyrics(
    track: &Track,
    offline_strict: bool,
) -> Result<Option<FetchedLyrics>, String> {
    if offline_strict {
        return Err("Offline strict mode is enabled; lyrics fetch skipped.".to_string());
    }

    let artist = track.artist.trim();
    let title = track.title.trim();
    if title.is_empty() {
        return Ok(None);
    }

    let duration_secs = (track.duration_ms / 1000).max(1).to_string();
    let mut get_args = vec![
        "--fail".to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--location".to_string(),
        "--proto".to_string(),
        "=https".to_string(),
        "--max-time".to_string(),
        "10".to_string(),
        "--get".to_string(),
        "-H".to_string(),
        format!("User-Agent: Rustune/{}", env!("CARGO_PKG_VERSION")),
        "--data-urlencode".to_string(),
        format!("track_name={title}"),
        "--data-urlencode".to_string(),
        format!("artist_name={artist}"),
        "--data-urlencode".to_string(),
        format!("duration={duration_secs}"),
    ];
    if let Some(album) = track
        .album
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        get_args.push("--data-urlencode".to_string());
        get_args.push(format!("album_name={album}"));
    }
    get_args.push("--".to_string());
    get_args.push(LRCLIB_GET_ENDPOINT.to_string());

    if let Ok(bytes) = run_curl(&get_args) {
        if let Some(found) = parse_lrclib_get_json(&bytes)? {
            return Ok(Some(found));
        }
    }

    let query = if artist.is_empty() || artist.eq_ignore_ascii_case("Unknown Artist") {
        title.to_string()
    } else {
        format!("{artist} {title}")
    };
    let search_args = vec![
        "--fail".to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--location".to_string(),
        "--proto".to_string(),
        "=https".to_string(),
        "--max-time".to_string(),
        "10".to_string(),
        "--get".to_string(),
        "-H".to_string(),
        format!("User-Agent: Rustune/{}", env!("CARGO_PKG_VERSION")),
        "--data-urlencode".to_string(),
        format!("q={query}"),
        "--".to_string(),
        LRCLIB_SEARCH_ENDPOINT.to_string(),
    ];

    let search_bytes = run_curl(&search_args)?;
    parse_lrclib_search_json(&search_bytes, track.duration_ms)
}

fn run_curl(args: &[String]) -> Result<Vec<u8>, String> {
    let curl_bin = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };
    let output = quiet_command(curl_bin)
        .args(args)
        .output()
        .map_err(|err| format!("Could not run {curl_bin}: {err}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.lines().last().unwrap_or("request failed").trim();
        return Err(format!("LRCLIB request failed: {msg}"));
    }
    Ok(output.stdout)
}

/// Parses a single `/api/get` JSON object from LRCLIB.
pub fn parse_lrclib_get_json(json_bytes: &[u8]) -> Result<Option<FetchedLyrics>, String> {
    let record: LrcLibRecord = serde_json::from_slice(json_bytes)
        .map_err(|err| format!("Invalid LRCLIB response: {err}"))?;
    Ok(record_to_fetched(record))
}

/// Parses an `/api/search` JSON array from LRCLIB, preferring synced lyrics
/// and closest duration match.
pub fn parse_lrclib_search_json(
    json_bytes: &[u8],
    target_duration_ms: u64,
) -> Result<Option<FetchedLyrics>, String> {
    let mut records: Vec<LrcLibRecord> = serde_json::from_slice(json_bytes)
        .map_err(|err| format!("Invalid LRCLIB search response: {err}"))?;

    let target_secs = target_duration_ms as f64 / 1000.0;
    records.sort_by(|a, b| {
        let a_synced = a
            .synced_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let b_synced = b
            .synced_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        b_synced.cmp(&a_synced).then_with(|| {
            let da = a
                .duration
                .map(|d| (d - target_secs).abs())
                .unwrap_or(f64::MAX);
            let db = b
                .duration
                .map(|d| (d - target_secs).abs())
                .unwrap_or(f64::MAX);
            da.total_cmp(&db)
        })
    });

    for record in records {
        if let Some(fetched) = record_to_fetched(record) {
            return Ok(Some(fetched));
        }
    }
    Ok(None)
}

fn record_to_fetched(record: LrcLibRecord) -> Option<FetchedLyrics> {
    if record.instrumental {
        return Some(FetchedLyrics {
            synced_lrc: None,
            plain_lyrics: Some("Instrumental".to_string()),
            source: "lrclib".to_string(),
        });
    }

    let synced_lrc = record
        .synced_lyrics
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let plain_lyrics = record
        .plain_lyrics
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if synced_lrc.is_none() && plain_lyrics.is_none() {
        return None;
    }

    Some(FetchedLyrics {
        synced_lrc,
        plain_lyrics,
        source: "lrclib".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_timestamps_and_multi_tags() {
        let raw = "\
[ar:Daft Punk]
[ti:One More Time]
[00:12.50]One more time
[00:20.000][01:05.25]We're gonna celebrate
[00:15]Oh yeah
";
        let parsed = parse_lrc(raw);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].time_ms, 12_500);
        assert_eq!(parsed[0].text, "One more time");
        assert_eq!(parsed[1].time_ms, 15_000);
        assert_eq!(parsed[1].text, "Oh yeah");
        assert_eq!(parsed[2].time_ms, 20_000);
        assert_eq!(parsed[2].text, "We're gonna celebrate");
        assert_eq!(parsed[3].time_ms, 65_250);
        assert_eq!(parsed[3].text, "We're gonna celebrate");
    }

    #[test]
    fn active_lrc_index_tracks_playback_position() {
        let lines = vec![
            LrcLine {
                time_ms: 10_000,
                text: "Line 1".to_string(),
            },
            LrcLine {
                time_ms: 20_000,
                text: "Line 2".to_string(),
            },
            LrcLine {
                time_ms: 35_000,
                text: "Line 3".to_string(),
            },
        ];

        assert_eq!(active_lrc_index(&lines, 5_000), None);
        assert_eq!(active_lrc_index(&lines, 10_000), Some(0));
        assert_eq!(active_lrc_index(&lines, 19_999), Some(0));
        assert_eq!(active_lrc_index(&lines, 20_000), Some(1));
        assert_eq!(active_lrc_index(&lines, 40_000), Some(2));
    }

    #[test]
    fn parses_lrclib_search_preferring_synced_and_closest_duration() {
        let json = br#"[
            {"syncedLyrics": null, "plainLyrics": "Plain only", "instrumental": false, "duration": 180.0},
            {"syncedLyrics": "[00:05.00]Wrong duration", "plainLyrics": "Wrong", "instrumental": false, "duration": 300.0},
            {"syncedLyrics": "[00:05.00]Best match", "plainLyrics": "Best", "instrumental": false, "duration": 181.0}
        ]"#;

        let found = parse_lrclib_search_json(json, 180_000)
            .expect("valid json")
            .expect("match expected");
        assert_eq!(found.synced_lrc.as_deref(), Some("[00:05.00]Best match"));
        assert_eq!(found.source, "lrclib");
    }

    #[test]
    fn offline_strict_blocks_lrclib_fetch() {
        let track = Track {
            id: "t1".to_string(),
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            artists: vec![],
            album: None,
            genre: None,
            file_path: "song.mp3".to_string(),
            duration_ms: 180_000,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: "mp3".to_string(),
            content_hash: None,
            added_at_ms: 0,
        };
        let err = fetch_lrclib_lyrics(&track, true).expect_err("offline strict must block");
        assert!(err.contains("Offline strict"));
    }
}
