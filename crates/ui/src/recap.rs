//! Exportable SVG Recap Card generator for Rustune listening stats.
//!
//! Always available regardless of GUI feature flags so CLI, tests, and desktop
//! UI share the same deterministic, XML-escaped card renderer.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use rustune_core::{PlayEvent, Track};
use rustune_stats::{
    compute_listening_analytics, compute_patterns, compute_summary, top_tracks, DailyActivityBucket,
};

use crate::charts::{render_daily_trend_svg, render_hourly_clock_svg};
use crate::net::is_symlink_or_reparse;
use crate::theme::parse_hex_rgb;

/// Aggregated summary metrics rendered onto an exportable Recap Card.
#[derive(Debug, Clone, PartialEq)]
pub struct RecapCardData {
    pub period_label: String,
    pub persona_title: String,
    pub persona_subtitle: String,
    pub total_hours: f64,
    pub total_plays: u64,
    pub completion_rate_pct: f32,
    pub library_explored_pct: f32,
    pub unique_artists_played: usize,
    pub week_over_week_pct: Option<f32>,
    pub current_streak_days: u32,
    pub longest_streak_days: u32,
    pub peak_hour_utc: Option<usize>,
    pub hourly_plays: [u64; 24],
    pub daily_14d: Vec<DailyActivityBucket>,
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
            c if c.is_control() || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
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
    let analytics = compute_listening_analytics(events, tracks, now_ms);
    let ranked_tracks = top_tracks(events, 5);

    let top_artists = analytics
        .top_artists
        .into_iter()
        .take(5)
        .map(|a| (a.artist, a.play_count))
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
        persona_title: analytics.persona_title,
        persona_subtitle: analytics.persona_subtitle,
        total_hours: summary.all_time.listened_ms as f64 / 3_600_000.0,
        total_plays: summary.all_time.play_count,
        completion_rate_pct: analytics.completion_rate_pct,
        library_explored_pct: analytics.library_explored_pct,
        unique_artists_played: analytics.unique_artists_played,
        week_over_week_pct: analytics.week_over_week_pct,
        current_streak_days: patterns.current_streak_days,
        longest_streak_days: patterns.longest_streak_days,
        peak_hour_utc: patterns.peak_hour_utc,
        hourly_plays: patterns.hourly_plays,
        daily_14d: analytics.daily_14d,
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
    let persona_title = escape_xml(&data.persona_title);
    let persona_subtitle = escape_xml(&data.persona_subtitle);
    let safe_hours = if data.total_hours.is_finite() {
        data.total_hours.max(0.0)
    } else {
        0.0
    };
    let hours_label = format!("{safe_hours:.1} hrs");
    let valid_peak = data.peak_hour_utc.filter(|&h| h < 24);
    let peak_label = valid_peak
        .map(|h| format!("{h:02}:00 UTC"))
        .unwrap_or_else(|| "--".to_string());
    let safe_completion = if data.completion_rate_pct.is_finite() {
        data.completion_rate_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let completion_label = format!("{safe_completion:.0}%");
    let safe_explored = if data.library_explored_pct.is_finite() {
        data.library_explored_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let explored_label = format!("{safe_explored:.0}%");
    let wow_label = match data.week_over_week_pct {
        Some(pct) if pct.is_finite() && pct >= 0.0 => format!("+{pct:.0}% vs prev 7d"),
        Some(pct) if pct.is_finite() => format!("{pct:.0}% vs prev 7d"),
        _ => format!("{} artists spun", data.unique_artists_played),
    };

    let mut artists_svg = String::new();
    if data.top_artists.is_empty() {
        artists_svg.push_str(
            r##"<text x="56" y="556" fill="#8A8A94" font-size="14" font-family="Segoe UI, Inter, Arial, sans-serif">No scrobbles recorded yet.</text>"##,
        );
    } else {
        let max_plays = data
            .top_artists
            .iter()
            .map(|(_, p)| *p)
            .max()
            .unwrap_or(1)
            .max(1) as f64;
        for (idx, (artist, plays)) in data.top_artists.iter().take(5).enumerate() {
            let y = 548 + idx * 34;
            let bar_y = y + 7;
            let bar_w = ((*plays as f64 / max_plays) * 356.0).max(12.0);
            let bar_color = if idx == 0 {
                accent.as_str()
            } else {
                "rgba(255,255,255,0.28)"
            };
            let safe_name = escape_xml(artist);
            let _ = writeln!(
                artists_svg,
                r##"<text x="56" y="{y}" fill="#F5F5F7" font-size="14" font-weight="600" font-family="Segoe UI, Inter, Arial, sans-serif">{}. {safe_name}</text>
  <text x="412" y="{y}" text-anchor="end" fill="#A19FA8" font-size="12" font-family="Segoe UI, Inter, sans-serif">{plays} plays</text>
  <rect x="56" y="{bar_y}" width="356" height="5" rx="2.5" fill="rgba(255,255,255,0.06)"/>
  <rect x="56" y="{bar_y}" width="{bar_w:.1}" height="5" rx="2.5" fill="{bar_color}"/>"##,
                idx + 1,
            );
        }
    }

    let mut tracks_svg = String::new();
    if data.top_tracks.is_empty() {
        tracks_svg.push_str(
            r##"<text x="488" y="556" fill="#8A8A94" font-size="14" font-family="Segoe UI, Inter, Arial, sans-serif">No top tracks yet.</text>"##,
        );
    } else {
        let max_plays = data
            .top_tracks
            .iter()
            .map(|(_, _, p)| *p)
            .max()
            .unwrap_or(1)
            .max(1) as f64;
        for (idx, (title, artist, plays)) in data.top_tracks.iter().take(5).enumerate() {
            let y = 548 + idx * 34;
            let bar_y = y + 7;
            let bar_w = ((*plays as f64 / max_plays) * 416.0).max(12.0);
            let bar_color = if idx == 0 {
                accent.as_str()
            } else {
                "rgba(255,255,255,0.28)"
            };
            let safe_entry = escape_xml(&format!("{title} — {artist}"));
            let _ = writeln!(
                tracks_svg,
                r##"<text x="488" y="{y}" fill="#F5F5F7" font-size="14" font-weight="600" font-family="Segoe UI, Inter, Arial, sans-serif">{}. {safe_entry}</text>
  <text x="904" y="{y}" text-anchor="end" fill="#A19FA8" font-size="12" font-family="Segoe UI, Inter, sans-serif">{plays} plays</text>
  <rect x="488" y="{bar_y}" width="416" height="5" rx="2.5" fill="rgba(255,255,255,0.06)"/>
  <rect x="488" y="{bar_y}" width="{bar_w:.1}" height="5" rx="2.5" fill="{bar_color}"/>"##,
                idx + 1,
            );
        }
    }

    let trend_svg = render_daily_trend_svg(&data.daily_14d, &accent);
    let trend_inner = strip_outer_svg_tag(&trend_svg);
    let clock_svg = render_hourly_clock_svg(&data.hourly_plays, valid_peak, &accent);
    let clock_inner = strip_outer_svg_tag(&clock_svg);

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="960" height="780" viewBox="0 0 960 780" role="img" aria-label="Rustune Listening Recap Card">
  <defs>
    <linearGradient id="recapBg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#171B24"/>
      <stop offset="52%" stop-color="#10131A"/>
      <stop offset="100%" stop-color="#0A0C10"/>
    </linearGradient>
    <radialGradient id="recapGlow" cx="14%" cy="10%" r="65%">
      <stop offset="0%" stop-color="{accent}" stop-opacity="0.28"/>
      <stop offset="100%" stop-color="{accent}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="960" height="780" rx="26" fill="url(#recapBg)"/>
  <rect width="960" height="780" rx="26" fill="url(#recapGlow)"/>
  <rect x="1" y="1" width="958" height="778" rx="25" fill="none" stroke="rgba(255,255,255,0.13)" stroke-width="1"/>
  <text x="56" y="54" fill="{accent}" font-size="12" font-weight="700" letter-spacing="2" font-family="Segoe UI, Inter, Arial, sans-serif">RUSTUNE // {period}</text>
  <text x="904" y="54" text-anchor="end" fill="#B3B3BC" font-size="12" font-weight="600" font-family="Segoe UI, Inter, Arial, sans-serif">{persona_title}</text>
  <text x="56" y="108" fill="#FFFFFF" font-size="48" font-weight="800" font-family="Segoe UI, Inter, Arial, sans-serif">{hours_label}</text>
  <text x="56" y="134" fill="#B3B3BC" font-size="15" font-family="Segoe UI, Inter, Arial, sans-serif">{plays} valid plays recorded · {wow_label}</text>
  <text x="56" y="156" fill="#8A8A94" font-size="12" font-family="Segoe UI, Inter, Arial, sans-serif">{persona_subtitle}</text>

  <rect x="56" y="176" width="160" height="68" rx="14" fill="rgba(255,255,255,0.06)" stroke="rgba(255,255,255,0.08)" stroke-width="1"/>
  <text x="72" y="200" fill="#9A9AA4" font-size="11" font-family="Segoe UI, Inter, Arial, sans-serif">CURRENT STREAK</text>
  <text x="72" y="228" fill="{accent}" font-size="21" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{cur_streak} day(s)</text>

  <rect x="228" y="176" width="160" height="68" rx="14" fill="rgba(255,255,255,0.06)" stroke="rgba(255,255,255,0.08)" stroke-width="1"/>
  <text x="244" y="200" fill="#9A9AA4" font-size="11" font-family="Segoe UI, Inter, Arial, sans-serif">LONGEST STREAK</text>
  <text x="244" y="228" fill="#FFFFFF" font-size="21" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{long_streak} day(s)</text>

  <rect x="400" y="176" width="160" height="68" rx="14" fill="rgba(255,255,255,0.06)" stroke="rgba(255,255,255,0.08)" stroke-width="1"/>
  <text x="416" y="200" fill="#9A9AA4" font-size="11" font-family="Segoe UI, Inter, Arial, sans-serif">COMPLETION</text>
  <text x="416" y="228" fill="#30D158" font-size="21" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{completion_label}</text>

  <rect x="572" y="176" width="160" height="68" rx="14" fill="rgba(255,255,255,0.06)" stroke="rgba(255,255,255,0.08)" stroke-width="1"/>
  <text x="588" y="200" fill="#9A9AA4" font-size="11" font-family="Segoe UI, Inter, Arial, sans-serif">LIBRARY SPUN</text>
  <text x="588" y="228" fill="#38BDF8" font-size="21" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{explored_label}</text>

  <rect x="744" y="176" width="160" height="68" rx="14" fill="rgba(255,255,255,0.06)" stroke="rgba(255,255,255,0.08)" stroke-width="1"/>
  <text x="760" y="200" fill="#9A9AA4" font-size="11" font-family="Segoe UI, Inter, Arial, sans-serif">PEAK HOUR</text>
  <text x="760" y="228" fill="#FFFFFF" font-size="21" font-weight="700" font-family="Segoe UI, Inter, Arial, sans-serif">{peak_label}</text>

  <rect x="56" y="264" width="540" height="222" rx="16" fill="rgba(255,255,255,0.04)" stroke="rgba(255,255,255,0.07)" stroke-width="1"/>
  <text x="74" y="290" fill="#9A9AA4" font-size="12" font-weight="700" letter-spacing="1.2" font-family="Segoe UI, Inter, Arial, sans-serif">14-DAY LISTENING TREND</text>
  <svg x="74" y="298" width="504" height="182" viewBox="0 0 460 180">{trend_inner}</svg>

  <rect x="614" y="264" width="290" height="222" rx="16" fill="rgba(255,255,255,0.04)" stroke="rgba(255,255,255,0.07)" stroke-width="1"/>
  <text x="632" y="290" fill="#9A9AA4" font-size="12" font-weight="700" letter-spacing="1.2" font-family="Segoe UI, Inter, Arial, sans-serif">24H LISTENING CLOCK</text>
  <svg x="664" y="296" width="190" height="186" viewBox="0 0 230 230">{clock_inner}</svg>

  <text x="56" y="520" fill="#9A9AA4" font-size="12" font-weight="700" letter-spacing="1.2" font-family="Segoe UI, Inter, Arial, sans-serif">TOP ARTISTS</text>
  {artists_svg}
  <text x="488" y="520" fill="#9A9AA4" font-size="12" font-weight="700" letter-spacing="1.2" font-family="Segoe UI, Inter, Arial, sans-serif">TOP TRACKS</text>
  {tracks_svg}
  <line x1="56" y1="734" x2="904" y2="734" stroke="rgba(255,255,255,0.08)" stroke-width="1"/>
  <text x="56" y="756" fill="#8A8A94" font-size="12" font-family="Segoe UI, Inter, Arial, sans-serif">Offline-first local analytics · Zero telemetry</text>
  <text x="904" y="756" text-anchor="end" fill="#8A8A94" font-size="12" font-family="Segoe UI, Inter, Arial, sans-serif">Generated by Rustune</text>
</svg>
"##,
        plays = data.total_plays,
        cur_streak = data.current_streak_days,
        long_streak = data.longest_streak_days,
    )
}

fn strip_outer_svg_tag(svg: &str) -> &str {
    let after_open = svg.find('>').map(|idx| &svg[idx + 1..]).unwrap_or(svg);
    after_open
        .rsplit_once("</svg>")
        .map(|(inner, _)| inner)
        .unwrap_or(after_open)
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
///
/// # Errors
/// Returns an error if `target_dir` or the output file is a symlink/reparse
/// point, if the directory cannot be created, or if writing fails.
pub fn export_recap_svg(
    data: &RecapCardData,
    target_dir: &Path,
    timestamp_ms: i64,
) -> Result<PathBuf, String> {
    if is_symlink_or_reparse(target_dir) {
        return Err(format!(
            "Refusing to write recap into symlink directory {}",
            target_dir.display()
        ));
    }
    fs::create_dir_all(target_dir).map_err(|err| {
        format!(
            "Could not create recap directory {}: {err}",
            target_dir.display()
        )
    })?;
    let safe_ts = timestamp_ms.max(0);
    let out_path = target_dir.join(format!("rustune-recap-{safe_ts}.svg"));
    if is_symlink_or_reparse(&out_path) {
        return Err(format!(
            "Refusing to overwrite symlink {}",
            out_path.display()
        ));
    }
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

    #[test]
    fn render_recap_svg_sanitizes_non_finite_floats() {
        let mut data = build_recap_data(&[], &[], 10_000, "#1ED760");
        data.total_hours = f64::NAN;
        data.completion_rate_pct = f32::INFINITY;
        data.library_explored_pct = f32::NEG_INFINITY;
        data.week_over_week_pct = Some(f32::NAN);
        data.peak_hour_utc = Some(99);

        let svg = render_recap_svg(&data);
        assert!(svg.contains("0.0 hrs"));
        assert!(!svg.contains("NaN"));
        assert!(!svg.contains("inf"));
    }
}
