//! Offline-first synced & plain lyrics engine backed by local `.lrc` files,
//! SQLite caching, and multi-provider HTTPS fallback (LRCLIB -> NetEase ->
//! Karalyr -> Lyrics.ovh).
//!
//! - Offline Strict mode (`offline_strict == true`) blocks all network calls.
//! - Uses `curl` / `curl.exe` via argv with `--proto =https` (never a shell).

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use rustune_core::Track;
use serde::Deserialize;

use crate::net::{base_https_curl_args, is_symlink_or_reparse, run_curl_bounded};

/// Official LRCLIB endpoints.
const LRCLIB_GET_ENDPOINT: &str = "https://lrclib.net/api/get";
const LRCLIB_SEARCH_ENDPOINT: &str = "https://lrclib.net/api/search";
const KARALYR_SEARCH_ENDPOINT: &str = "https://www.karalyr.com/api/search";
const NETEASE_SEARCH_ENDPOINT: &str = "https://music.163.com/api/search/get";
const NETEASE_LYRIC_ENDPOINT: &str = "https://music.163.com/api/song/lyric";
const LYRICS_OVH_BASE: &str = "https://api.lyrics.ovh/v1";

/// Maximum bytes read from any lyrics HTTP API response or local `.lrc` sidecar.
const MAX_LYRICS_BYTES: usize = 2 * 1024 * 1024;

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

#[derive(Debug, Deserialize)]
struct NetEaseSearchResponse {
    #[serde(default)]
    result: Option<NetEaseSearchResult>,
}

#[derive(Debug, Deserialize)]
struct NetEaseSearchResult {
    #[serde(default)]
    songs: Vec<NetEaseSong>,
}

#[derive(Debug, Deserialize)]
struct NetEaseSong {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    artists: Vec<NetEaseArtist>,
}

#[derive(Debug, Deserialize)]
struct NetEaseArtist {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct NetEaseLyricResponse {
    #[serde(default)]
    lrc: Option<NetEaseLyricBody>,
    #[serde(default)]
    tlyric: Option<NetEaseLyricBody>,
}

#[derive(Debug, Deserialize)]
struct NetEaseLyricBody {
    #[serde(default)]
    lyric: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LyricsOvhResponse {
    #[serde(default)]
    lyrics: Option<String>,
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

    let mins_ms = mins.checked_mul(60_000)?;
    let secs_ms = secs.checked_mul(1_000)?;
    mins_ms.checked_add(secs_ms)?.checked_add(millis)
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
    if is_symlink_or_reparse(&lrc_path) {
        return None;
    }
    let meta = fs::metadata(&lrc_path).ok()?;
    if !meta.is_file() || meta.len() > MAX_LYRICS_BYTES as u64 {
        return None;
    }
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

/// Fetches synced/plain lyrics over HTTPS using free keyless providers in order:
/// 1. LRCLIB (`/api/get` + cleaned `/api/search`)
/// 2. NetEase Cloud Music (`music.163.com` search + synced LRC)
/// 3. Karalyr (`karalyr.com` LRCLIB-compatible search)
/// 4. Lyrics.ovh (`api.lyrics.ovh/v1` plain lyrics)
///
/// Immediately returns an error when `offline_strict` is `true`.
///
/// # Errors
/// Returns an error if `offline_strict` is enabled or if all attempted network
/// requests fail.
pub fn fetch_lrclib_lyrics(
    track: &Track,
    offline_strict: bool,
) -> Result<Option<FetchedLyrics>, String> {
    if offline_strict {
        return Err("Offline strict mode is enabled; lyrics fetch skipped.".to_string());
    }

    let queries = build_lyrics_query_candidates(track);
    if queries.is_empty() {
        return Ok(None);
    }

    let mut last_error: Option<String> = None;
    let duration_secs = (track.duration_ms / 1000).max(1).to_string();
    let album_trimmed = track
        .album
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());

    // 1. LRCLIB exact + normalized search passes
    for (idx, (artist, title)) in queries.iter().enumerate() {
        if !artist.is_empty() && track.duration_ms > 0 && idx < 2 {
            let mut get_args = base_curl_args();
            get_args.extend([
                "--get".to_string(),
                "-H".to_string(),
                format!("User-Agent: Rustune/{}", env!("CARGO_PKG_VERSION")),
                "--data-urlencode".to_string(),
                format!("track_name={title}"),
                "--data-urlencode".to_string(),
                format!("artist_name={artist}"),
                "--data-urlencode".to_string(),
                format!("duration={duration_secs}"),
            ]);
            if idx == 0 {
                if let Some(album) = album_trimmed {
                    get_args.push("--data-urlencode".to_string());
                    get_args.push(format!("album_name={album}"));
                }
            }
            get_args.push("--".to_string());
            get_args.push(LRCLIB_GET_ENDPOINT.to_string());

            if let Ok(bytes) = run_curl(&get_args) {
                if let Ok(Some(found)) = parse_lrclib_get_json(&bytes) {
                    return Ok(Some(found));
                }
            }
        }

        let query = format_search_query(artist, title);
        let mut search_args = base_curl_args();
        search_args.extend([
            "--get".to_string(),
            "-H".to_string(),
            format!("User-Agent: Rustune/{}", env!("CARGO_PKG_VERSION")),
            "--data-urlencode".to_string(),
            format!("q={query}"),
            "--".to_string(),
            LRCLIB_SEARCH_ENDPOINT.to_string(),
        ]);

        match run_curl(&search_args) {
            Ok(bytes) => {
                if let Ok(Some(found)) = parse_lrclib_search_json(&bytes, track.duration_ms) {
                    return Ok(Some(found));
                }
            }
            Err(err) => last_error = Some(err),
        }
    }

    // 2. NetEase Cloud Music fallback (often provides synced Japanese/indie/pop LRC)
    for (artist, title) in queries.iter().take(2) {
        match fetch_netease_lyrics(artist, title, track.duration_ms) {
            Ok(Some(found)) => return Ok(Some(found)),
            Ok(None) => {}
            Err(err) => last_error = Some(err),
        }
    }

    // 3. Karalyr fallback (LRCLIB-compatible endpoint)
    if let Some((artist, title)) = queries.first() {
        let query = format_search_query(artist, title);
        let mut karalyr_args = base_curl_args();
        karalyr_args.extend([
            "--get".to_string(),
            "-H".to_string(),
            format!("User-Agent: Rustune/{}", env!("CARGO_PKG_VERSION")),
            "--data-urlencode".to_string(),
            format!("q={query}"),
            "--".to_string(),
            KARALYR_SEARCH_ENDPOINT.to_string(),
        ]);
        if let Ok(bytes) = run_curl(&karalyr_args) {
            if let Ok(Some(mut found)) = parse_lrclib_search_json(&bytes, track.duration_ms) {
                found.source = "karalyr".to_string();
                return Ok(Some(found));
            }
        }
    }

    // 4. Lyrics.ovh fallback (plain lyrics)
    for (artist, title) in queries.iter().take(2) {
        if artist.is_empty() {
            continue;
        }
        let url = format!(
            "{LYRICS_OVH_BASE}/{}/{}",
            percent_encode_path_segment(artist),
            percent_encode_path_segment(title)
        );
        let mut ovh_args = base_curl_args();
        ovh_args.extend(["--".to_string(), url]);
        if let Ok(bytes) = run_curl(&ovh_args) {
            if let Some(found) = parse_lyrics_ovh_json(&bytes) {
                return Ok(Some(found));
            }
        }
    }

    if let Some(err) = last_error {
        Err(err)
    } else {
        Ok(None)
    }
}

fn fetch_netease_lyrics(
    artist: &str,
    title: &str,
    target_duration_ms: u64,
) -> Result<Option<FetchedLyrics>, String> {
    let query = format_search_query(artist, title);
    let mut search_args = base_curl_args();
    search_args.extend([
        "--get".to_string(),
        "-H".to_string(),
        "Referer: https://music.163.com".to_string(),
        "-H".to_string(),
        format!("User-Agent: Rustune/{}", env!("CARGO_PKG_VERSION")),
        "--data-urlencode".to_string(),
        format!("s={query}"),
        "--data-urlencode".to_string(),
        "type=1".to_string(),
        "--data-urlencode".to_string(),
        "limit=5".to_string(),
        "--".to_string(),
        NETEASE_SEARCH_ENDPOINT.to_string(),
    ]);

    let search_bytes = run_curl(&search_args)?;
    let Some(song_id) = pick_netease_song_id(&search_bytes, artist, title, target_duration_ms)
    else {
        return Ok(None);
    };

    let mut lyric_args = base_curl_args();
    lyric_args.extend([
        "--get".to_string(),
        "-H".to_string(),
        "Referer: https://music.163.com".to_string(),
        "-H".to_string(),
        format!("User-Agent: Rustune/{}", env!("CARGO_PKG_VERSION")),
        "--data-urlencode".to_string(),
        format!("id={song_id}"),
        "--data-urlencode".to_string(),
        "lv=-1".to_string(),
        "--data-urlencode".to_string(),
        "tv=-1".to_string(),
        "--".to_string(),
        NETEASE_LYRIC_ENDPOINT.to_string(),
    ]);

    let lyric_bytes = run_curl(&lyric_args)?;
    Ok(parse_netease_lyric_json(&lyric_bytes))
}

fn base_curl_args() -> Vec<String> {
    base_https_curl_args(8, MAX_LYRICS_BYTES)
}

fn sanitize_query_field(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

fn format_search_query(artist: &str, title: &str) -> String {
    if artist.is_empty() || artist.eq_ignore_ascii_case("Unknown Artist") {
        title.to_string()
    } else {
        format!("{artist} {title}")
    }
}

/// Builds ordered `(artist, title)` query candidates by cleaning YouTube/yt-dlp
/// title noise (`Artist - `, `(Lyrics Video)`, `(EP Version)`, `「...」`, etc.).
pub fn build_lyrics_query_candidates(track: &Track) -> Vec<(String, String)> {
    let raw_artist_clean = sanitize_query_field(&track.artist);
    let raw_artist = raw_artist_clean
        .strip_suffix(" - Topic")
        .map(str::trim)
        .unwrap_or(raw_artist_clean.as_str());
    let primary_artist = raw_artist
        .split([',', ';', '&'])
        .next()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .unwrap_or(raw_artist);

    let clean_raw_title = sanitize_query_field(&track.title);
    let clean_title = clean_track_title(&clean_raw_title, primary_artist);
    let mut out = Vec::new();
    let mut push_unique = |a: &str, t: &str| {
        let a = if a.eq_ignore_ascii_case("Unknown Artist") {
            ""
        } else {
            a.trim()
        };
        let t = t.trim();
        if t.is_empty() {
            return;
        }
        let pair = (a.to_string(), t.to_string());
        if !out.contains(&pair) {
            out.push(pair);
        }
    };

    if !clean_title.is_empty() {
        push_unique(primary_artist, &clean_title);
        if primary_artist != raw_artist {
            push_unique(raw_artist, &clean_title);
        }
    }
    push_unique(raw_artist, &clean_raw_title);
    out
}

fn clean_track_title(raw_title: &str, artist_hint: &str) -> String {
    let mut title = raw_title.trim().to_string();

    // Extract Japanese/corner-quoted song title when formatted like `Ado 「夜のピエロ」 Teaser`.
    for (open, close) in [('「', '」'), ('『', '』')] {
        if let Some(start) = title.find(open) {
            let after = &title[start + open.len_utf8()..];
            if let Some(end) = after.find(close) {
                let inner = after[..end].trim();
                if !inner.is_empty() {
                    title = inner.to_string();
                    break;
                }
            }
        }
    }

    // Strip duplicated `Artist - Title` or `Prefix : Title` segments.
    if let Some((left, right)) = title.split_once(" - ") {
        let left_lc = left.trim().to_ascii_lowercase();
        let artist_lc = artist_hint.trim().to_ascii_lowercase();
        if !artist_lc.is_empty()
            && (left_lc == artist_lc
                || left_lc.contains(&artist_lc)
                || artist_lc.contains(&left_lc))
        {
            title = right.trim().to_string();
        }
    }

    // Strip bracketed/parenthesized suffixes such as `(Lyrics Video)` or `[Official MV]`.
    title = strip_bracketed_segments(&title);

    // Trim common recording/teaser tail markers separated by `-` or spaces.
    for suffix in [
        " - LIVE RECORDING",
        " - Live Recording",
        " - Official Video",
        " - Official Audio",
        " - Lyrics Video",
        " - Lyric Video",
        " Teaser",
        " Official Video",
        " Official Audio",
        " Lyrics Video",
        " Lyric Video",
    ] {
        if let Some(stripped) = title.strip_suffix(suffix) {
            title = stripped.trim().to_string();
        }
    }

    for sep in [" feat. ", " ft. ", " Feat. ", " Ft. "] {
        if let Some((head, _)) = title.split_once(sep) {
            title = head.trim().to_string();
        }
    }

    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_bracketed_segments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut paren_depth = 0usize;
    let mut square_depth = 0usize;
    let mut cjk_depth = 0usize;
    for ch in input.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => square_depth += 1,
            ']' => square_depth = square_depth.saturating_sub(1),
            '【' => cjk_depth += 1,
            '】' => cjk_depth = cjk_depth.saturating_sub(1),
            _ if paren_depth == 0 && square_depth == 0 && cjk_depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        input.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn percent_encode_path_segment(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed == "." {
        return "%2E".to_string();
    }
    if trimmed == ".." {
        return "%2E%2E".to_string();
    }
    let mut out = String::with_capacity(trimmed.len());
    for byte in trimmed.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// Selects the best NetEase track ID matching `artist`, `title`, and `target_duration_ms`.
pub fn pick_netease_song_id(
    json_bytes: &[u8],
    artist: &str,
    title: &str,
    target_duration_ms: u64,
) -> Option<u64> {
    let parsed: NetEaseSearchResponse = serde_json::from_slice(json_bytes).ok()?;
    let mut songs = parsed.result?.songs;
    if songs.is_empty() {
        return None;
    }

    let artist_lc = artist.trim().to_ascii_lowercase();
    let title_lc = title.trim().to_ascii_lowercase();

    songs.sort_by(|a, b| {
        let score = |s: &NetEaseSong| -> (u8, u64) {
            let name_match =
                u8::from(!title_lc.is_empty() && s.name.to_ascii_lowercase().contains(&title_lc));
            let artist_match = u8::from(
                !artist_lc.is_empty()
                    && s.artists
                        .iter()
                        .any(|ar| ar.name.to_ascii_lowercase().contains(&artist_lc)),
            );
            let dur_diff = if target_duration_ms > 0 && s.duration > 0 {
                s.duration.abs_diff(target_duration_ms)
            } else {
                0
            };
            (name_match + artist_match, u64::MAX - dur_diff)
        };
        score(b).cmp(&score(a))
    });

    Some(songs[0].id)
}

/// Parses a NetEase `/api/song/lyric` JSON response into synced or plain lyrics.
pub fn parse_netease_lyric_json(json_bytes: &[u8]) -> Option<FetchedLyrics> {
    let parsed: NetEaseLyricResponse = serde_json::from_slice(json_bytes).ok()?;
    let raw = parsed
        .lrc
        .and_then(|l| l.lyric)
        .or_else(|| parsed.tlyric.and_then(|l| l.lyric))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_synced = !parse_lrc(trimmed).is_empty();
    Some(FetchedLyrics {
        synced_lrc: has_synced.then(|| trimmed.to_string()),
        plain_lyrics: (!has_synced).then(|| trimmed.to_string()),
        source: "netease".to_string(),
    })
}

/// Parses a `lyrics.ovh` JSON response (`{"lyrics": "..."}`).
pub fn parse_lyrics_ovh_json(json_bytes: &[u8]) -> Option<FetchedLyrics> {
    let parsed: LyricsOvhResponse = serde_json::from_slice(json_bytes).ok()?;
    let text = parsed.lyrics?.trim().to_string();
    if text.is_empty() {
        return None;
    }
    Some(FetchedLyrics {
        synced_lrc: None,
        plain_lyrics: Some(text),
        source: "lyrics.ovh".to_string(),
    })
}

fn run_curl(args: &[String]) -> Result<Vec<u8>, String> {
    run_curl_bounded(args, MAX_LYRICS_BYTES)
}

/// Parses a single `/api/get` JSON object from LRCLIB.
///
/// # Errors
/// Returns an error if `json_bytes` is not valid LRCLIB JSON.
pub fn parse_lrclib_get_json(json_bytes: &[u8]) -> Result<Option<FetchedLyrics>, String> {
    let record: LrcLibRecord = serde_json::from_slice(json_bytes)
        .map_err(|err| format!("Invalid LRCLIB response: {err}"))?;
    Ok(record_to_fetched(record))
}

/// Parses an `/api/search` JSON array from LRCLIB, preferring synced lyrics
/// and closest duration match.
///
/// # Errors
/// Returns an error if `json_bytes` is not a valid LRCLIB search JSON array.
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

    #[test]
    fn clean_query_candidates_strip_youtube_and_ep_noise() {
        let track = Track {
            id: "t1".to_string(),
            title: "Crayon Case - Surabaya (Lyrics Video)".to_string(),
            artist: "Crayon Case, Aiden Hunter".to_string(),
            artists: vec![],
            album: None,
            genre: None,
            file_path: "song.m4a".to_string(),
            duration_ms: 238_000,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: "m4a".to_string(),
            content_hash: None,
            added_at_ms: 0,
        };
        let candidates = build_lyrics_query_candidates(&track);
        assert_eq!(
            candidates[0],
            ("Crayon Case".to_string(), "Surabaya".to_string())
        );

        let ado = Track {
            id: "t2".to_string(),
            title: "Artist On The Rise : Ado 「夜のピエロ」 Teaser".to_string(),
            artist: "Ado".to_string(),
            ..track
        };
        let ado_candidates = build_lyrics_query_candidates(&ado);
        assert_eq!(
            ado_candidates[0],
            ("Ado".to_string(), "夜のピエロ".to_string())
        );
    }

    #[test]
    fn parses_netease_and_lyrics_ovh_fallbacks() {
        let search_json = r#"{
            "result": {
                "songs": [
                    {"id": 111, "name": "Other Song", "duration": 180000, "artists": [{"name": "Other"}]},
                    {"id": 222, "name": "夜のピエロ", "duration": 201000, "artists": [{"name": "Ado"}]}
                ]
            }
        }"#
        .as_bytes();
        assert_eq!(
            pick_netease_song_id(search_json, "Ado", "夜のピエロ", 201_000),
            Some(222)
        );

        let lyric_json = br#"{"lrc": {"lyric": "[00:01.08]Streetlights fade"}}"#;
        let netease = parse_netease_lyric_json(lyric_json).expect("parsed netease");
        assert_eq!(netease.source, "netease");
        assert_eq!(
            netease.synced_lrc.as_deref(),
            Some("[00:01.08]Streetlights fade")
        );

        let ovh_json = br#"{"lyrics": "Look at the stars\nLook how they shine"}"#;
        let ovh = parse_lyrics_ovh_json(ovh_json).expect("parsed ovh");
        assert_eq!(ovh.source, "lyrics.ovh");
        assert_eq!(
            ovh.plain_lyrics.as_deref(),
            Some("Look at the stars\nLook how they shine")
        );
        assert_eq!(
            percent_encode_path_segment("Ado / Test"),
            "Ado%20%2F%20Test"
        );
        assert_eq!(percent_encode_path_segment(".."), "%2E%2E");
        assert_eq!(percent_encode_path_segment("."), "%2E");
    }

    #[test]
    fn parse_lrc_handles_huge_timestamp_without_overflow() {
        let raw = "[99999999999999999:00.00]Overflow line\n[00:10.00]Valid";
        let parsed = parse_lrc(raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].text, "Valid");
    }
}
