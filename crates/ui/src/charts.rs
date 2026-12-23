//! Crisp vector SVG chart generators for the Stats dashboard and Recap Card.
//!
//! All helpers are pure, zero-dependency, XML-escaped, and available even when
//! compiling without the `gui` feature so tests cover every chart path cleanly.

use std::f64::consts::PI;
use std::fmt::Write as _;

use rustune_stats::{DailyActivityBucket, ListeningSummary};

use crate::recap::escape_xml;
use crate::theme::parse_hex_rgb;

/// Single slice rendered inside [`render_donut_comparison_svg`].
#[derive(Debug, Clone, PartialEq)]
pub struct DonutSegment {
    pub label: String,
    pub value: f64,
    pub color_hex: String,
}

fn sanitize_hex(hex: &str, fallback: &str) -> String {
    match parse_hex_rgb(hex) {
        Some((r, g, b)) => format!("#{r:02X}{g:02X}{b:02X}"),
        None => fallback.to_string(),
    }
}

/// Renders a 14-day listening area + trend line graph (`460 x 180` viewBox).
pub fn render_daily_trend_svg(daily_14d: &[DailyActivityBucket], accent_hex: &str) -> String {
    let accent = sanitize_hex(accent_hex, "#1ED760");
    let width = 460.0_f64;
    let height = 180.0_f64;
    let left = 36.0_f64;
    let right = 442.0_f64;
    let top = 22.0_f64;
    let bottom = 148.0_f64;
    let plot_w = right - left;
    let plot_h = bottom - top;

    let minutes: Vec<f64> = if daily_14d.is_empty() {
        vec![0.0; 14]
    } else {
        daily_14d
            .iter()
            .map(|b| b.listened_ms as f64 / 60_000.0)
            .collect()
    };
    let max_min = minutes.iter().copied().fold(0.0_f64, f64::max).max(10.0);
    let count = minutes.len().max(2);
    let peak_idx = minutes
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(i, _)| i)
        .unwrap_or(0);

    let mut line_pts = String::new();
    let mut area_pts = format!("{left:.1},{bottom:.1} ");
    let mut dots_svg = String::new();
    for (i, &val) in minutes.iter().enumerate() {
        let x = left + (i as f64 / (count - 1) as f64) * plot_w;
        let y = bottom - (val / max_min).clamp(0.0, 1.0) * plot_h;
        let _ = write!(line_pts, "{x:.1},{y:.1} ");
        let _ = write!(area_pts, "{x:.1},{y:.1} ");
        if val > 0.0 || i == count - 1 {
            let r = if i == peak_idx && val > 0.0 { 4.2 } else { 2.8 };
            let _ = writeln!(
                dots_svg,
                r##"<circle cx="{x:.1}" cy="{y:.1}" r="{r}" fill="{accent}" stroke="#0D0F14" stroke-width="1.5"/>"##
            );
        }
    }
    let _ = write!(area_pts, "{right:.1},{bottom:.1}");

    let mid_label = format!("{:.0}m", max_min * 0.5);
    let top_label = format!("{:.0}m", max_min);

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}">
  <defs>
    <linearGradient id="trendArea" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="{accent}" stop-opacity="0.42"/>
      <stop offset="100%" stop-color="{accent}" stop-opacity="0.02"/>
    </linearGradient>
  </defs>
  <line x1="{left}" y1="{top}" x2="{right}" y2="{top}" stroke="rgba(255,255,255,0.08)" stroke-dasharray="3 4"/>
  <line x1="{left}" y1="{mid_y:.1}" x2="{right}" y2="{mid_y:.1}" stroke="rgba(255,255,255,0.08)" stroke-dasharray="3 4"/>
  <line x1="{left}" y1="{bottom}" x2="{right}" y2="{bottom}" stroke="rgba(255,255,255,0.14)"/>
  <text x="4" y="26" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">{top_label}</text>
  <text x="4" y="{mid_text_y:.1}" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">{mid_label}</text>
  <text x="4" y="151" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">0m</text>
  <polygon points="{area_pts}" fill="url(#trendArea)"/>
  <polyline points="{line_pts}" fill="none" stroke="{accent}" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>
  {dots_svg}
  <text x="{left}" y="169" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">14d ago</text>
  <text x="235" y="169" text-anchor="middle" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">7d ago</text>
  <text x="{right}" y="169" text-anchor="end" fill="#F5F5F7" font-size="10" font-weight="600" font-family="Segoe UI, Inter, sans-serif">Today</text>
</svg>"##,
        mid_y = top + plot_h * 0.5,
        mid_text_y = top + plot_h * 0.5 + 3.0,
    )
}

/// Renders a 14-day grouped Valid Plays vs Quick Skips bar chart (`460 x 180`).
pub fn render_play_vs_skip_bars_svg(daily_14d: &[DailyActivityBucket], accent_hex: &str) -> String {
    let accent = sanitize_hex(accent_hex, "#1ED760");
    let width = 460.0_f64;
    let height = 180.0_f64;
    let left = 32.0_f64;
    let right = 442.0_f64;
    let top = 24.0_f64;
    let bottom = 148.0_f64;
    let plot_w = right - left;
    let plot_h = bottom - top;

    let buckets: Vec<DailyActivityBucket> = if daily_14d.is_empty() {
        vec![DailyActivityBucket::default(); 14]
    } else {
        daily_14d.to_vec()
    };

    let max_count = buckets
        .iter()
        .map(|b| b.valid_plays.max(b.skipped_plays))
        .max()
        .unwrap_or(0)
        .max(4) as f64;
    let slot_w = plot_w / buckets.len().max(1) as f64;
    let bar_w = (slot_w * 0.34).clamp(4.0, 12.0);

    let mut bars_svg = String::new();
    for (i, b) in buckets.iter().enumerate() {
        let base_x = left + i as f64 * slot_w + (slot_w - bar_w * 2.1) * 0.5;
        let vh = (b.valid_plays as f64 / max_count) * plot_h;
        let vy = bottom - vh;
        if b.valid_plays > 0 {
            let _ = writeln!(
                bars_svg,
                r##"<rect x="{base_x:.1}" y="{vy:.1}" width="{bar_w:.1}" height="{vh:.1}" rx="2.5" fill="{accent}"/>"##
            );
        } else {
            let _ = writeln!(
                bars_svg,
                r##"<rect x="{base_x:.1}" y="{y:.1}" width="{bar_w:.1}" height="2" rx="1" fill="rgba(255,255,255,0.10)"/>"##,
                y = bottom - 2.0
            );
        }

        let sx = base_x + bar_w + 1.5;
        let sh = (b.skipped_plays as f64 / max_count) * plot_h;
        let sy = bottom - sh;
        if b.skipped_plays > 0 {
            let _ = writeln!(
                bars_svg,
                r##"<rect x="{sx:.1}" y="{sy:.1}" width="{bar_w:.1}" height="{sh:.1}" rx="2.5" fill="#FF6961"/>"##
            );
        }
    }

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}">
  <line x1="{left}" y1="{top}" x2="{right}" y2="{top}" stroke="rgba(255,255,255,0.08)" stroke-dasharray="3 4"/>
  <line x1="{left}" y1="{mid_y:.1}" x2="{right}" y2="{mid_y:.1}" stroke="rgba(255,255,255,0.08)" stroke-dasharray="3 4"/>
  <line x1="{left}" y1="{bottom}" x2="{right}" y2="{bottom}" stroke="rgba(255,255,255,0.14)"/>
  <text x="4" y="27" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">{max_lbl}</text>
  <text x="4" y="{mid_text_y:.1}" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">{mid_lbl}</text>
  <text x="4" y="151" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">0</text>
  {bars_svg}
  <rect x="{left}" y="160" width="9" height="9" rx="2" fill="{accent}"/>
  <text x="45" y="168" fill="#B3B3BC" font-size="10" font-family="Segoe UI, Inter, sans-serif">Valid plays</text>
  <rect x="116" y="160" width="9" height="9" rx="2" fill="#FF6961"/>
  <text x="129" y="168" fill="#B3B3BC" font-size="10" font-family="Segoe UI, Inter, sans-serif">Quick skips (&lt;30s)</text>
  <text x="{right}" y="168" text-anchor="end" fill="#F5F5F7" font-size="10" font-weight="600" font-family="Segoe UI, Inter, sans-serif">14-Day Comparison</text>
</svg>"##,
        mid_y = top + plot_h * 0.5,
        mid_text_y = top + plot_h * 0.5 + 3.0,
        max_lbl = max_count as u64,
        mid_lbl = (max_count * 0.5).round() as u64,
    )
}

/// Renders a 24-hour polar radial Listening Clock dial (`230 x 230`).
pub fn render_hourly_clock_svg(
    hourly_plays: &[u64; 24],
    peak_hour_utc: Option<usize>,
    accent_hex: &str,
) -> String {
    let accent = sanitize_hex(accent_hex, "#1ED760");
    let size = 230.0_f64;
    let cx = 115.0_f64;
    let cy = 115.0_f64;
    let inner_r = 40.0_f64;
    let max_bar_r = 48.0_f64;
    let max_plays = hourly_plays.iter().copied().max().unwrap_or(0).max(1) as f64;

    let valid_peak = peak_hour_utc.filter(|&h| h < 24);
    let mut spokes = String::new();
    for (hour, &plays) in hourly_plays.iter().enumerate() {
        let angle = (hour as f64 / 24.0) * 2.0 * PI - PI / 2.0;
        let ratio = plays as f64 / max_plays;
        let bar_len = if plays > 0 {
            8.0 + ratio * max_bar_r
        } else {
            4.0
        };
        let x1 = cx + inner_r * angle.cos();
        let y1 = cy + inner_r * angle.sin();
        let x2 = cx + (inner_r + bar_len) * angle.cos();
        let y2 = cy + (inner_r + bar_len) * angle.sin();
        let is_peak = valid_peak == Some(hour) && plays > 0;
        let stroke = if is_peak {
            accent.as_str()
        } else if plays > 0 {
            "#5DE4A0"
        } else {
            "rgba(255,255,255,0.12)"
        };
        let sw = if is_peak { 6.5 } else { 4.8 };
        let opacity = if is_peak {
            1.0
        } else if plays > 0 {
            0.35 + ratio * 0.55
        } else {
            0.5
        };
        let _ = writeln!(
            spokes,
            r##"<line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{stroke}" stroke-width="{sw}" stroke-opacity="{opacity:.2}" stroke-linecap="round"/>"##
        );
    }

    let center_top = valid_peak
        .map(|h| format!("{h:02}:00"))
        .unwrap_or_else(|| "--:--".to_string());
    let peak_plays = valid_peak.map(|h| hourly_plays[h]).unwrap_or(0);

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{size}" height="{size}">
  <circle cx="{cx}" cy="{cy}" r="90" fill="none" stroke="rgba(255,255,255,0.06)" stroke-width="1"/>
  <circle cx="{cx}" cy="{cy}" r="{inner_r}" fill="rgba(255,255,255,0.04)" stroke="rgba(255,255,255,0.10)" stroke-width="1"/>
  {spokes}
  <text x="{cx}" y="16" text-anchor="middle" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">00h</text>
  <text x="215" y="{cy}" text-anchor="middle" dominant-baseline="middle" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">06h</text>
  <text x="{cx}" y="220" text-anchor="middle" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">12h</text>
  <text x="15" y="{cy}" text-anchor="middle" dominant-baseline="middle" fill="#8A8A94" font-size="10" font-family="Segoe UI, Inter, sans-serif">18h</text>
  <text x="{cx}" y="110" text-anchor="middle" fill="#FFFFFF" font-size="16" font-weight="700" font-family="Segoe UI, Inter, sans-serif">{center_top}</text>
  <text x="{cx}" y="126" text-anchor="middle" fill="#9A9AA4" font-size="10" font-family="Segoe UI, Inter, sans-serif">{peak_plays} plays peak</text>
</svg>"##
    )
}

/// Renders a ring/donut chart with a centered metric (`180 x 180`).
pub fn render_donut_comparison_svg(
    segments: &[DonutSegment],
    center_value: &str,
    center_label: &str,
) -> String {
    let size = 180.0_f64;
    let cx = 90.0_f64;
    let cy = 90.0_f64;
    let radius = 64.0_f64;
    let stroke_w = 18.0_f64;
    let circumference = 2.0 * PI * radius;

    let total: f64 = segments
        .iter()
        .filter(|s| s.value.is_finite() && s.value > 0.0)
        .map(|s| s.value)
        .sum();

    let mut arcs = String::new();
    if total.is_finite() && total > 0.0 {
        let mut offset = 0.0_f64;
        for seg in segments {
            if !seg.value.is_finite() || seg.value <= 0.0 {
                continue;
            }
            let frac = seg.value / total;
            if !frac.is_finite() {
                continue;
            }
            let dash = frac * circumference;
            let color = sanitize_hex(&seg.color_hex, "#1ED760");
            let gap = (circumference - dash).max(0.0);
            let _ = writeln!(
                arcs,
                r##"<circle cx="{cx}" cy="{cy}" r="{radius}" fill="none" stroke="{color}" stroke-width="{stroke_w}" stroke-dasharray="{dash:.2} {gap:.2}" stroke-dashoffset="-{offset:.2}" transform="rotate(-90 {cx} {cy})"/>"##
            );
            offset += dash;
        }
    }

    let safe_val = escape_xml(center_value);
    let safe_lbl = escape_xml(center_label);

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{size}" height="{size}">
  <circle cx="{cx}" cy="{cy}" r="{radius}" fill="none" stroke="rgba(255,255,255,0.08)" stroke-width="{stroke_w}"/>
  {arcs}
  <text x="{cx}" y="87" text-anchor="middle" fill="#FFFFFF" font-size="22" font-weight="700" font-family="Segoe UI, Inter, sans-serif">{safe_val}</text>
  <text x="{cx}" y="106" text-anchor="middle" fill="#9A9AA4" font-size="11" font-family="Segoe UI, Inter, sans-serif">{safe_lbl}</text>
</svg>"##
    )
}

/// Renders a multi-horizon bar comparison (`Today` / `7d` / `30d` / `1y` / `All`) (`460 x 176`).
pub fn render_period_comparison_svg(summary: &ListeningSummary, accent_hex: &str) -> String {
    let accent = sanitize_hex(accent_hex, "#1ED760");
    let width = 460.0_f64;
    let height = 176.0_f64;
    let label_x = 8.0_f64;
    let bar_x = 86.0_f64;
    let max_bar_w = 248.0_f64;

    let rows = [
        ("Today", summary.today),
        ("7 Days", summary.last_7d),
        ("30 Days", summary.last_30d),
        ("1 Year", summary.last_year),
        ("All Time", summary.all_time),
    ];
    let max_ms = rows
        .iter()
        .map(|(_, s)| s.listened_ms)
        .max()
        .unwrap_or(0)
        .max(1) as f64;

    let mut rows_svg = String::new();
    for (idx, (label, stat)) in rows.iter().enumerate() {
        let y = 18.0 + idx as f64 * 31.0;
        let ratio = (stat.listened_ms as f64 / max_ms).clamp(0.0, 1.0);
        let bw = if stat.listened_ms > 0 {
            (ratio * max_bar_w).max(6.0)
        } else {
            0.0
        };
        let duration_lbl = format_compact_duration(stat.listened_ms);
        let bar_color = match idx {
            0 => accent.as_str(),
            1 => "#38BDF8",
            2 => "#A78BFA",
            3 => "#F59E0B",
            _ => "#F472B6",
        };
        let _ = writeln!(
            rows_svg,
            r##"<text x="{label_x}" y="{ty:.1}" fill="#B3B3BC" font-size="11" font-family="Segoe UI, Inter, sans-serif">{label}</text>
  <rect x="{bar_x}" y="{y:.1}" width="{max_bar_w}" height="14" rx="7" fill="rgba(255,255,255,0.06)"/>
  <rect x="{bar_x}" y="{y:.1}" width="{bw:.1}" height="14" rx="7" fill="{bar_color}"/>
  <text x="452" y="{ty:.1}" text-anchor="end" fill="#F5F5F7" font-size="11" font-family="Segoe UI, Inter, sans-serif">{duration_lbl} · {} plays</text>"##,
            stat.play_count,
            ty = y + 11.0
        );
    }

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}">
  {rows_svg}
</svg>"##
    )
}

pub(crate) fn format_compact_duration(ms: u64) -> String {
    let total_mins = ms / 60_000;
    if total_mins >= 60 {
        format!("{:.1}h", ms as f64 / 3_600_000.0)
    } else if total_mins > 0 {
        format!("{total_mins}m")
    } else {
        format!("{}s", ms / 1_000)
    }
}

#[cfg(test)]
mod tests {
    use rustune_stats::PeriodStats;

    use super::*;

    #[test]
    fn renders_all_chart_svgs_with_valid_markup_and_escaped_labels() {
        let daily: Vec<DailyActivityBucket> = (0..14)
            .map(|i| DailyActivityBucket {
                days_ago: 13 - i,
                listened_ms: (i as u64 + 1) * 300_000,
                valid_plays: i as u64 + 1,
                skipped_plays: i as u64 % 3,
            })
            .collect();

        let trend = render_daily_trend_svg(&daily, "#1ED760");
        assert!(trend.starts_with("<svg ") && trend.contains("<polyline "));
        assert!(trend.contains("</svg>"));

        let bars = render_play_vs_skip_bars_svg(&daily, "#38BDF8");
        assert!(bars.starts_with("<svg ") && bars.contains("<rect "));

        let mut hourly = [0u64; 24];
        hourly[21] = 12;
        let clock = render_hourly_clock_svg(&hourly, Some(21), "#1ED760");
        assert!(clock.contains("21:00"));
        assert!(clock.contains("12 plays peak"));

        let donut = render_donut_comparison_svg(
            &[
                DonutSegment {
                    label: "Valid <1>".to_string(),
                    value: 80.0,
                    color_hex: "#1ED760".to_string(),
                },
                DonutSegment {
                    label: "Skipped".to_string(),
                    value: 20.0,
                    color_hex: "#FF6961".to_string(),
                },
            ],
            "80%",
            "Completion & <All>",
        );
        assert!(donut.contains("80%"));
        assert!(donut.contains("Completion &amp; &lt;All&gt;"));
        assert!(!donut.contains("<All>"));

        let summary = ListeningSummary {
            today: PeriodStats {
                listened_ms: 1_800_000,
                play_count: 5,
            },
            last_7d: PeriodStats {
                listened_ms: 7_200_000,
                play_count: 20,
            },
            last_30d: PeriodStats {
                listened_ms: 18_000_000,
                play_count: 50,
            },
            last_year: PeriodStats {
                listened_ms: 36_000_000,
                play_count: 100,
            },
            all_time: PeriodStats {
                listened_ms: 54_000_000,
                play_count: 150,
            },
        };
        let periods = render_period_comparison_svg(&summary, "bad-hex");
        assert!(periods.contains("15.0h"));
        assert!(periods.contains("150 plays"));
    }

    #[test]
    fn charts_handle_out_of_range_peak_hour_and_non_finite_donut_values() {
        let clock = render_hourly_clock_svg(&[0; 24], Some(99), "#1ED760");
        assert!(clock.contains("--:--"));
        assert!(clock.contains("0 plays peak"));

        let donut = render_donut_comparison_svg(
            &[
                DonutSegment {
                    label: "NaN".to_string(),
                    value: f64::NAN,
                    color_hex: "#1ED760".to_string(),
                },
                DonutSegment {
                    label: "Inf".to_string(),
                    value: f64::INFINITY,
                    color_hex: "#FF6961".to_string(),
                },
            ],
            "0%",
            "Safe",
        );
        assert!(donut.starts_with("<svg ") && !donut.contains("NaN"));
    }
}
