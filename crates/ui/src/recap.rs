//! Exportable SVG Recap Card generator for Rustune listening stats.
//!
//! Always available regardless of GUI feature flags so CLI, tests, and desktop
//! UI share the same deterministic, XML-escaped card renderer.

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use rustune_core::{PlayEvent, Track};
use rustune_stats::{compute_patterns, compute_summary, is_valid_scrobble, top_tracks};

use crate::theme::parse_hex_rgb;

/// Aggregated summary metrics rendered onto an exportable Recap Card.
#[derive(Debug, Clone, PartialEq)]
pub struct RecapCardData {
    pub period_label: String,
    pub total_hours: f64,
    pub total_plays: u64,
    pub current_streak_days: u32,
    pub longest_streak_days: u32,
    pub peak_hour_utc: Option<usize>,
    pub top_artists: Vec<(String, u64)>,
    pub top_tracks: Vec<(String, String, u64)>,
    pub accent_hex: String,
}

/// Escapes XML/SVG text and attribute metacharacters and strips invalid
/// control characters so untrusted track/artist names can never inject markup.
pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Builds a [`RecapCardData`] snapshot from play events and indexed tracks.
pub fn build_recap_data(
    events: &[PlayEvent],
    tracks: &[Track],
    now_ms: i64,
    accent_hex: &str,
) -> RecapCardData {
    let summary = compute_summary(events, now_ms);
    let patterns = compute_patterns(events, now_ms);
    let ranked_tracks = top_tracks(events, 5);

    let mut artist_totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for ev in events {
        if is_valid_scrobble(ev.listened_ms, ev.duration_ms) {
            let entry = artist_totals.entry(ev.artist.clone()).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(1);
            entry.1 = entry.1.saturating_add(ev.listened_ms);
        }
    }

    let mut ranked_artists: Vec<(String, u64, u64)> = artist_totals
        .into_iter()
        .map(|(name, (plays, ms))| (name, plays, ms))
        .collect();
    ranked_artists.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked_artists.truncate(5);

    let top_artists = ranked_artists
        .into_iter()
        .map(|(name, plays, _)| (name, plays))
        .collect();

    let top_tracks = ranked_tracks
        .into_iter()
        .map(|entry| {
            let title = tracks
                .iter()
                .find(|t| t.id == entry.track_id)
                .map(|t| t.title.clone())
                .unwrap_or(entry.track_id);
            (title, entry.artist, entry.play_count)
        })
        .collect();

    let valid_accent = match parse_hex_rgb(accent_hex) {
        Some((r, g, b)) => format!("#{r:02X}{g:02X}{b:02X}"),
        None => "#1ED760".to_string(),
    };

    RecapCardData {
        period_label: "All-Time Listening Recap".to_string(),
        total_hours: summary.all_time.listened_ms as f64 / 3_600_000.0,
        total_plays: summary.all_time.play_count,
        current_streak_days: patterns.current_streak_days,
        longest_streak_days: patterns.longest_streak_days,
        peak_hour_utc: patterns.peak_hour_utc,
        top_artists,
        top_tracks,
        accent_hex: valid_accent,
    }
}

/// Renders a standalone, WCAG-contrast-safe SVG Recap Card from `data`.
pub fn render_recap_svg(data: &RecapCardData) -> String {
    let accent = match parse_hex_rgb(&data.accent_hex) {
        Some((r, g, b)) => format!("#{r:02X}{g:02X}{b:02X}"),
        None => "#1ED760".to_string(),
    };
    let period = escape_xml(&data.period_label);
    let hours_label = format!("{:.1} hrs", data.total_hours.max(0.0));
    let peak_label = data
        .peak_hour_utc
        .map(|h| format!("{h:02}:00 UTC"))
        .unwrap_or_else(|| "--".to_string());

    let mut artists_svg = String::new();
    if data.top_artists.is_empty() {
        artists_svg.push_str(
            r##"<text x="56" y="328" fill="#8A8A94" font-size="15" font-family="Segoe UI, Inter, Arial, sans-serif">No scrobbles recorded yet.</text>"##,
        );
    } else {
        for (idx, (artist, plays)) in data.top_artists.iter().take(5).enumerate() {
            let y = 328 + idx * 34;
            let safe_name = escape_xml(artist);
            let _ = writeln!(
                artists_svg,
                r##"<text x="56" y="{y}" fill="#F5F5F7" font-size="15" font-weight="600" font-family="Segoe UI, Inter, Arial, sans-serif">{}. {safe_name}</text>"##,
                idx + 1,
            );
            let _ = writeln!(
                artists_svg,
                r##"<text x="412" y="{y}" text-anchor="end" fill="#A19FA8" font-size="13" font-family="Segoe UI, Inter, Arial, sans-serif">{plays} plays</text>"##,
            );
        }
    }

    let mut tracks_svg = String::new();
    if data.top_tracks.is_empty() {
        tracks_svg.push_str(
            r##"<text x="476" y="328" fill="#8A8A94" font-size="15" font-family="Segoe UI, Inter, Arial, sans-serif">No top tracks yet.</text>"##,
        );
    } else {
        for (idx, (title, artist, plays)) in data.top_tracks.iter().take(5).enumerate() {
            let y = 328 + idx * 34;
            let safe_entry = escape_xml(&format!("{title} — {artist}"));
            let _ = writeln!(
                tracks_svg,
                r##"<text x="476" y="{y}" fill="#F5F5F7" font-size="15" font-weight="600" font-family="Segoe UI, Inter, Arial, sans-serif">{}. {safe_entry}</text>"##,
                idx + 1,
            );
            let _ = writeln!(
                tracks_svg,
                r##"<text x="844" y="{y}" text-anchor="end" fill="#A19FA8" font-size="13" font-family="Segoe UI, Inter, Arial, sans-serif">{plays} plays</text>"##,
            );
        }
    }

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="900" height="540" viewBox="0 0 900 540" role="img" aria-label="Rustune Listening Recap Card">
  <defs>
    <linearGradient id="bg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#161820"/>
      <stop offset="55%" stop-color="#101218"/>
      <stop offset="100%" stop-color="#0B0C10"/>
    </linearGradient>
    <radialGradient id="glow" cx="15%" cy="15%" r="65%">
      <stop offset="0%" stop-color="{accent}" stop-opacity="0.24"/>
      <stop offset="100%" stop-color="{accent}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="900" height="540" rx="24" fill="url(#bg)"/>
  <rect width="900" height="540" rx="24" fill="url(#glow)"/>
  <rect x="1" y="1" width="898" height="538" rx="23" fill="none" stroke="rgba(255,255,255,0.12)" stroke-width="1"/>
  <text x="56" y="64" fill="{accent}" font-size="13" font-weight="700" letter-spacing="2" font-family="Segoe UI, Inter, Arial, sans-serif">RUSTUNE // {period}</text>
  <text x="56" y="122" fill="#FFFFFF" font-size="48" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{hours_label}</text>
  <text x="56" y="152" fill="#B3B3BC" font-size="16" font-family="Segoe UI, Inter, Arial, sans-serif">{plays} valid plays recorded locally</text>
  <rect x="56" y="182" width="246" height="68" rx="14" fill="rgba(255,255,255,0.06)"/>
  <text x="74" y="208" fill="#9A9AA4" font-size="12" font-family="Segoe UI, Inter, Arial, sans-serif">CURRENT STREAK</text>
  <text x="74" y="236" fill="{accent}" font-size="22" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{cur_streak} day(s)</text>
  <rect x="322" y="182" width="246" height="68" rx="14" fill="rgba(255,255,255,0.06)"/>
  <text x="340" y="208" fill="#9A9AA4" font-size="12" font-family="Segoe UI, Inter, Arial, sans-serif">LONGEST STREAK</text>
  <text x="340" y="236" fill="#FFFFFF" font-size="22" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{long_streak} day(s)</text>
  <rect x="588" y="182" width="256" height="68" rx="14" fill="rgba(255,255,255,0.06)"/>
  <text x="606" y="208" fill="#9A9AA4" font-size="12" font-family="Segoe UI, Inter, Arial, sans-serif">PEAK LISTENING HOUR</text>
  <text x="606" y="236" fill="#FFFFFF" font-size="22" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{peak_label}</text>
  <text x="56" y="294" fill="#9A9AA4" font-size="13" font-weight="700" letter-spacing="1.2" font-family="Segoe UI, Inter, Arial, sans-serif">TOP ARTISTS</text>
  {artists_svg}
  <text x="476" y="294" fill="#9A9AA4" font-size="13" font-weight="700" letter-spacing="1.2" font-family="Segoe UI, Inter, Arial, sans-serif">TOP TRACKS</text>
  {tracks_svg}
  <line x1="56" y1="490" x2="844" y2="490" stroke="rgba(255,255,255,0.08)" stroke-width="1"/>
  <text x="56" y="516" fill="#8A8A94" font-size="12" font-family="Segoe UI, Inter, Arial, sans-serif">Offline-first local analytics · Zero telemetry</text>
</svg>
"##,
        plays = data.total_plays,
        cur_streak = data.current_streak_days,
        long_streak = data.longest_streak_days,
    )
}

/// Resolves the preferred export folder (`Pictures` or `Downloads`, falling back
/// to `fallback_dir`).
pub fn default_recap_export_dir(fallback_dir: &Path) -> PathBuf {
    let candidates = user_export_candidates();
    for dir in candidates {
        if dir.is_dir() {
            return dir;
        }
    }
    fallback_dir.to_path_buf()
}

fn user_export_candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(unix)]
    {
        if let Some(pic) = env::var_os("XDG_PICTURES_DIR").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(pic));
        }
        if let Some(dl) = env::var_os("XDG_DOWNLOAD_DIR").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(dl));
        }
    }
    if let Some(home) = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .filter(|v| !v.is_empty())
    {
        let home_path = PathBuf::from(home);
        dirs.push(home_path.join("Pictures"));
        dirs.push(home_path.join("Downloads"));
    }
    dirs
}

/// Renders and writes an SVG Recap Card inside `target_dir` and returns the
/// resulting file path.
pub fn export_recap_svg(
    data: &RecapCardData,
    target_dir: &Path,
    timestamp_ms: i64,
) -> Result<PathBuf, String> {
    fs::create_dir_all(target_dir).map_err(|err| {
        format!(
            "Could not create recap directory {}: {err}",
            target_dir.display()
        )
    })?;
    let safe_ts = timestamp_ms.max(0);
    let out_path = target_dir.join(format!("rustune-recap-{safe_ts}.svg"));
    let svg = render_recap_svg(data);
    fs::write(&out_path, svg)
        .map_err(|err| format!("Could not write {}: {err}", out_path.display()))?;
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: i64 = 86_400_000;
    const HOUR_MS: i64 = 3_600_000;

    fn sample_track(id: &str, title: &str, artist: &str) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            artists: vec![artist.to_string()],
            album: None,
            genre: None,
            file_path: format!("{id}.flac"),
            duration_ms: 200_000,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms: 0,
        }
    }

    #[test]
    fn escape_xml_handles_markup_and_quotes() {
        let raw = r#"<script>alert("x")</script> & 'Co'"#;
        let escaped = escape_xml(raw);
        assert_eq!(
            escaped,
            "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &apos;Co&apos;"
        );
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
    }

    #[test]
    fn render_recap_svg_contains_stats_and_escapes_untrusted_text() {
        let now = 50 * DAY_MS + 12 * HOUR_MS;
        let tracks = vec![sample_track("t1", "Track <One> & \"Two\"", "Artist & <Co>")];
        let events = vec![
            PlayEvent {
                id: "e1".to_string(),
                track_id: "t1".to_string(),
                artist: "Artist & <Co>".to_string(),
                started_at_ms: now - DAY_MS,
                listened_ms: 1_800_000,
                duration_ms: 200_000,
                completed: true,
                skipped: false,
            },
            PlayEvent {
                id: "e2".to_string(),
                track_id: "t1".to_string(),
                artist: "Artist & <Co>".to_string(),
                started_at_ms: now - HOUR_MS,
                listened_ms: 1_800_000,
                duration_ms: 200_000,
                completed: true,
                skipped: false,
            },
        ];

        let data = build_recap_data(&events, &tracks, now, "not-a-color");
        assert_eq!(data.accent_hex, "#1ED760");
        assert_eq!(data.current_streak_days, 2);
        assert!((data.total_hours - 1.0).abs() < 1e-6);

        let svg = render_recap_svg(&data);
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("</svg>"));
        assert!(svg.contains("1.0 hrs"));
        assert!(svg.contains("2 day(s)"));
        assert!(svg.contains("Artist &amp; &lt;Co&gt;"));
        assert!(svg.contains("Track &lt;One&gt; &amp; &quot;Two&quot;"));
        assert!(!svg.contains("<Co>"));
        assert!(!svg.contains("<One>"));
    }

    #[test]
    fn export_recap_svg_writes_file_to_target_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data = build_recap_data(&[], &[], 10_000, "#38BDF8");
        let path = export_recap_svg(&data, dir.path(), 1_700_000_000).expect("export svg");
        assert!(path.is_file());
        let contents = fs::read_to_string(&path).expect("read exported svg");
        assert_eq!(contents, render_recap_svg(&data));
    }
}
