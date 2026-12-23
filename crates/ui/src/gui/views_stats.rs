//! Listening analytics, multi-chart comparison graphs, live Recap Card preview,
//! and audio path telemetry dashboard.

use std::collections::HashMap;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::svg::Handle;
use iced::widget::{button, column, container, row, scrollable, text, Svg};
use iced::{Alignment, Color, Element, Length, Padding};
use rustune_core::{PlayEvent, Track};
use rustune_stats::{
    compute_listening_analytics, compute_patterns, compute_summary, top_tracks, ListeningAnalytics,
    ListeningPatterns, ListeningSummary,
};

use crate::charts::{
    render_daily_trend_svg, render_donut_comparison_svg, render_hourly_clock_svg,
    render_period_comparison_svg, render_play_vs_skip_bars_svg, DonutSegment,
};
use crate::gui_helpers::{compute_responsive_layout, format_duration_ms};
use crate::hot_reload::Palette;
use crate::recap::{build_recap_data, render_recap_svg};
use crate::style;

use super::{Message, RustuneApp};

const FORMAT_COLORS: [&str; 5] = ["#1ED760", "#38BDF8", "#A78BFA", "#F59E0B", "#F472B6"];

/// Precomputed stats analytics and vector SVG handles for zero-churn rendering.
pub(super) struct StatsCacheSnapshot {
    pub(super) revision: u64,
    pub(super) accent_hex: String,
    pub(super) utc_day: i64,
    pub(super) summary: ListeningSummary,
    pub(super) patterns: ListeningPatterns,
    pub(super) analytics: ListeningAnalytics,
    pub(super) top_track_rows: Vec<(String, u64, u64)>,
    pub(super) trend_svg: Handle,
    pub(super) skip_bars_svg: Handle,
    pub(super) clock_svg: Handle,
    pub(super) period_svg: Handle,
    pub(super) behavior_donut_svg: Handle,
    pub(super) format_donut_svg: Handle,
    pub(super) recap_preview_svg: Handle,
}

pub(super) fn build_stats_snapshot(
    revision: u64,
    now_ms: i64,
    utc_day: i64,
    accent_hex: &str,
    events: &[PlayEvent],
    active_tracks: &[Track],
    library_tracks_by_id: &HashMap<String, Track>,
) -> StatsCacheSnapshot {
    let summary = compute_summary(events, now_ms);
    let patterns = compute_patterns(events, now_ms);
    let analytics = compute_listening_analytics(events, active_tracks, now_ms);
    let top_tr = top_tracks(events, 5);
    let recap_data = build_recap_data(events, active_tracks, now_ms, accent_hex);

    let behavior_segments = vec![
        DonutSegment {
            label: "Valid / Completed".to_string(),
            value: analytics.completed_or_valid_plays as f64,
            color_hex: accent_hex.to_string(),
        },
        DonutSegment {
            label: "Partial".to_string(),
            value: analytics.partial_plays as f64,
            color_hex: "#38BDF8".to_string(),
        },
        DonutSegment {
            label: "Quick Skips".to_string(),
            value: analytics.quick_skips as f64,
            color_hex: "#FF6961".to_string(),
        },
    ];
    let center_val = format!("{:.0}%", analytics.completion_rate_pct);

    let format_segments: Vec<DonutSegment> = analytics
        .format_shares
        .iter()
        .take(5)
        .enumerate()
        .map(|(i, share)| DonutSegment {
            label: share.format.clone(),
            value: share.track_count as f64,
            color_hex: FORMAT_COLORS[i % FORMAT_COLORS.len()].to_string(),
        })
        .collect();
    let top_fmt = analytics
        .format_shares
        .first()
        .map(|s| s.format.as_str())
        .unwrap_or("—");

    let top_track_rows = top_tr
        .into_iter()
        .map(|item| {
            let resolved = library_tracks_by_id
                .get(&item.track_id)
                .or_else(|| active_tracks.iter().find(|t| t.id == item.track_id));
            let title = resolved
                .map(|t| t.title.clone())
                .unwrap_or_else(|| item.track_id.clone());
            (title, item.play_count, item.total_listened_ms)
        })
        .collect();

    StatsCacheSnapshot {
        revision,
        accent_hex: accent_hex.to_string(),
        utc_day,
        trend_svg: Handle::from_memory(
            render_daily_trend_svg(&analytics.daily_14d, accent_hex).into_bytes(),
        ),
        skip_bars_svg: Handle::from_memory(
            render_play_vs_skip_bars_svg(&analytics.daily_14d, accent_hex).into_bytes(),
        ),
        clock_svg: Handle::from_memory(
            render_hourly_clock_svg(&patterns.hourly_plays, patterns.peak_hour_utc, accent_hex)
                .into_bytes(),
        ),
        period_svg: Handle::from_memory(
            render_period_comparison_svg(&summary, accent_hex).into_bytes(),
        ),
        behavior_donut_svg: Handle::from_memory(
            render_donut_comparison_svg(&behavior_segments, &center_val, "Completion").into_bytes(),
        ),
        format_donut_svg: Handle::from_memory(
            render_donut_comparison_svg(
                &format_segments,
                &format!("{}", analytics.library_track_count),
                &format!("Tracks · {top_fmt}"),
            )
            .into_bytes(),
        ),
        recap_preview_svg: Handle::from_memory(render_recap_svg(&recap_data).into_bytes()),
        summary,
        patterns,
        analytics,
        top_track_rows,
    }
}

impl RustuneApp {
    pub(super) fn view_stats(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let Some(cache) = self.stats_cache.as_ref() else {
            return container(
                text("Preparing listening analytics...")
                    .size(13)
                    .color(p.text_secondary),
            )
            .padding(20)
            .into();
        };
        let summary = &cache.summary;
        let patterns = &cache.patterns;
        let analytics = &cache.analytics;
        let layout = compute_responsive_layout(self.window_size.width, self.show_queue);
        let raw_stage_w = self.window_size.width
            - layout.library_sidebar_width
            - layout.queue_sidebar_width
            - 56.0;
        let stage_width = if raw_stage_w.is_finite() {
            raw_stage_w.max(260.0)
        } else {
            640.0
        };
        let stack_pairs = stage_width < 720.0;
        let compact_hero = stage_width < 660.0;
        let stack_card_inner = stage_width < 460.0;

        let header = row![
            column![
                text("Listening DNA & Analytics")
                    .size(24)
                    .color(p.text_primary),
                text(&analytics.persona_subtitle)
                    .size(12)
                    .color(p.text_secondary),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(text("Export Recap Card").size(12))
                .padding([9, 18])
                .style(move |_, status| style::accent_button(p, status))
                .on_press(Message::ExportRecapCard),
        ]
        .align_y(Alignment::Center);

        let hero_card = build_hero_spotlight(p, summary, patterns, analytics, compact_hero);

        let trend_svg = svg_chart(cache.trend_svg.clone(), 180.0);
        let skip_bars_svg = svg_chart(cache.skip_bars_svg.clone(), 180.0);
        let wow_badge = format_delta_label(analytics.week_over_week_pct, "vs prev 7d");
        let activity_row = pair_or_stack(
            stack_pairs,
            chart_card(p, "14-Day Listening Trend", wow_badge, trend_svg, p.accent),
            chart_card(
                p,
                "Valid Plays vs Quick Skips",
                format!(
                    "{} valid · {} skipped",
                    analytics.completed_or_valid_plays, analytics.quick_skips
                ),
                skip_bars_svg,
                p.text_secondary,
            ),
        );

        let clock_svg = svg_chart_fixed(cache.clock_svg.clone(), 200.0, 200.0);
        let tod_col = build_time_of_day_panel(p, analytics);
        let period_svg = svg_chart(cache.period_svg.clone(), 176.0);
        let rhythm_left_width = if stack_pairs {
            Length::Fill
        } else {
            Length::FillPortion(6)
        };
        let rhythm_right_width = if stack_pairs {
            Length::Fill
        } else {
            Length::FillPortion(5)
        };
        let rhythm_row = pair_or_stack(
            stack_pairs,
            container(
                column![
                    text("24h Listening Clock & Rhythm")
                        .size(14)
                        .color(p.text_primary),
                    pair_or_stack(stack_card_inner, clock_svg, tod_col),
                ]
                .spacing(10),
            )
            .padding([16, 18])
            .width(rhythm_left_width)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
            .into(),
            container(
                column![
                    text("Horizon Comparison").size(14).color(p.text_primary),
                    period_svg,
                ]
                .spacing(10),
            )
            .padding([16, 18])
            .width(rhythm_right_width)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
            .into(),
        );

        let donuts_row = pair_or_stack(
            stack_pairs,
            build_behavior_donut_card(
                p,
                analytics,
                cache.behavior_donut_svg.clone(),
                stack_card_inner,
            ),
            build_format_donut_card(
                p,
                analytics,
                cache.format_donut_svg.clone(),
                stack_card_inner,
            ),
        );

        let rankings_row = pair_or_stack(
            stack_pairs,
            build_top_artists_card(p, analytics),
            build_top_tracks_card(p, &cache.top_track_rows),
        );

        let recap_card = container(
            column![
                row![
                    column![
                        text("Recap Poster Preview").size(14).color(p.text_primary),
                        text("Includes persona stats, 14-day trend, 24h clock, and ranked charts.")
                            .size(11)
                            .color(p.text_secondary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    button(text("Save SVG Poster").size(12))
                        .padding([7, 14])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::ExportRecapCard),
                ]
                .align_y(Alignment::Center),
                container(
                    Svg::new(cache.recap_preview_svg.clone())
                        .width(Length::Fill)
                        .height(Length::Fixed(340.0)),
                )
                .width(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
            ]
            .spacing(12),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)));

        let path_card = self.build_audio_path_card();

        let mut content = column![
            header,
            hero_card,
            activity_row,
            rhythm_row,
            donuts_row,
            rankings_row,
            recap_card,
            path_card,
        ]
        .spacing(14);

        if let Some(path) = &self.last_recap_export_path {
            content = content.push(
                text(format!("Saved Recap Card SVG: {}", path.display()))
                    .size(12)
                    .color(style::STATUS_OK),
            );
        }

        content = content.push(
            text("Stored locally in your database. Zero telemetry.")
                .size(12)
                .color(p.text_tertiary),
        );

        scrollable(container(content).padding(Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Length::Fill)
        .style(move |_, status| style::quiet_scrollable(p, status))
        .into()
    }

    fn build_audio_path_card(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let snap = self.player.snapshot();
        let src_rate = if snap.source_sample_rate > 0 {
            format!("{:.1} kHz", snap.source_sample_rate as f32 / 1000.0)
        } else {
            "Idle".to_string()
        };
        let out_rate = format!("{:.1} kHz", snap.output_sample_rate as f32 / 1000.0);
        let ch_label = match snap.channels {
            1 => "Mono".to_string(),
            2 => "Stereo".to_string(),
            n => format!("{n} ch"),
        };
        let mode_label = if snap.source_sample_rate == 0 {
            "Waiting for track"
        } else if snap.bit_matched {
            "Bit-matched passthrough"
        } else {
            "Hermite 4-point resampled"
        };
        container(
            column![
                text("Audio Path Telemetry").size(14).color(p.text_primary),
                row![
                    stat_cell(p, "Source", src_rate, p.text_primary),
                    stat_cell(p, "Output", out_rate, p.text_primary),
                    stat_cell(p, "Channels", ch_label, p.text_primary),
                    column![
                        text("Resampler").size(11).color(p.text_tertiary),
                        text(mode_label).size(13).color(p.accent),
                    ]
                    .spacing(2)
                    .width(Length::FillPortion(2)),
                    stat_cell(
                        p,
                        "Underruns",
                        format!("{}", snap.underruns),
                        if snap.underruns == 0 {
                            style::STATUS_OK
                        } else {
                            style::STATUS_ERR
                        },
                    ),
                ]
                .spacing(12),
            ]
            .spacing(10),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
        .into()
    }
}

fn pair_or_stack<'a>(
    stack: bool,
    left: Element<'a, Message>,
    right: Element<'a, Message>,
) -> Element<'a, Message> {
    if stack {
        column![left, right].spacing(12).width(Length::Fill).into()
    } else {
        row![left, right].spacing(12).width(Length::Fill).into()
    }
}

fn build_hero_spotlight<'a>(
    p: &'a Palette,
    summary: &ListeningSummary,
    patterns: &ListeningPatterns,
    analytics: &ListeningAnalytics,
    compact_hero: bool,
) -> Element<'a, Message> {
    let total_hours = summary.all_time.listened_ms as f64 / 3_600_000.0;
    let total_mins = summary.all_time.listened_ms / 60_000;
    let top_artist_badge = analytics
        .top_artists
        .first()
        .map(|a| format!("#1 Obsession: {} ({} plays)", a.artist, a.play_count))
        .unwrap_or_else(|| "Play tracks to crown your #1 artist".to_string());
    let today_delta = format_delta_label(analytics.today_vs_7d_avg_pct, "vs 7d daily avg");
    let peak_hour = patterns
        .peak_hour_utc
        .map(|h| format!("{h:02}:00 UTC"))
        .unwrap_or_else(|| "—".to_string());

    let t1 = kpi_tile(
        p,
        "ALL-TIME LISTENED",
        format!("{total_hours:.1} hrs"),
        format!("{total_mins} min total · {today_delta}"),
        p.text_primary,
    );
    let t2 = kpi_tile(
        p,
        "VALID SCROBBLES",
        format!("{}", summary.all_time.play_count),
        format!(
            "{} tracks · {} artists",
            analytics.unique_tracks_played, analytics.unique_artists_played
        ),
        p.accent,
    );
    let t3 = kpi_tile(
        p,
        "COMPLETION RATE",
        format!("{:.0}%", analytics.completion_rate_pct),
        format!(
            "{:.0}% skip rate · avg {}",
            analytics.skip_rate_pct,
            format_duration_ms(analytics.avg_track_listened_ms)
        ),
        style::STATUS_OK,
    );
    let t4 = kpi_tile(
        p,
        "STREAK & EXPLORED",
        format!(
            "{}d / {}d",
            patterns.current_streak_days, patterns.longest_streak_days
        ),
        format!(
            "{:.0}% library spun · peak {peak_hour}",
            analytics.library_explored_pct
        ),
        Color::from_rgb8(56, 189, 248),
    );
    let kpis: Element<'a, Message> = if compact_hero {
        column![row![t1, t2].spacing(10), row![t3, t4].spacing(10)]
            .spacing(10)
            .into()
    } else {
        row![t1, t2, t3, t4].spacing(12).into()
    };

    container(
        column![
            row![
                container(
                    text(analytics.persona_title.clone())
                        .size(11)
                        .color(p.accent)
                )
                .padding([4, 10])
                .style(move |_| style::callout_surface(
                    p,
                    Color::from_rgba(30.0 / 255.0, 215.0 / 255.0, 96.0 / 255.0, 0.14),
                )),
                container(text(top_artist_badge).size(11).color(p.text_primary))
                    .padding([4, 10])
                    .style(move |_| style::callout_surface(
                        p,
                        Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                    )),
            ]
            .spacing(8),
            kpis,
        ]
        .spacing(12),
    )
    .padding([18, 20])
    .width(Length::Fill)
    .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.05)))
    .into()
}

fn kpi_tile<'a>(
    p: &'a Palette,
    eyebrow: &'static str,
    big_number: String,
    sub: String,
    accent_color: Color,
) -> Element<'a, Message> {
    container(
        column![
            text(eyebrow).size(10).color(p.text_tertiary),
            text(big_number).size(28).color(accent_color),
            text(sub).size(11).color(p.text_secondary),
        ]
        .spacing(4),
    )
    .padding([12, 14])
    .width(Length::Fill)
    .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
    .into()
}

fn stat_cell<'a>(
    p: &'a Palette,
    label: &'static str,
    value: String,
    color: Color,
) -> Element<'a, Message> {
    column![
        text(label).size(11).color(p.text_tertiary),
        text(value).size(13).color(color),
    ]
    .spacing(2)
    .width(Length::Fill)
    .into()
}

fn chart_card<'a>(
    p: &'a Palette,
    title: &'static str,
    subtitle: String,
    svg: Element<'a, Message>,
    sub_color: Color,
) -> Element<'a, Message> {
    container(
        column![
            row![
                text(title)
                    .size(14)
                    .color(p.text_primary)
                    .width(Length::Fill),
                text(subtitle).size(11).color(sub_color),
            ]
            .align_y(Alignment::Center),
            svg,
        ]
        .spacing(8),
    )
    .padding([16, 18])
    .width(Length::Fill)
    .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
    .into()
}

fn build_time_of_day_panel<'a>(
    p: &'a Palette,
    analytics: &ListeningAnalytics,
) -> Element<'a, Message> {
    let total_tod_plays: u64 = analytics
        .time_of_day
        .iter()
        .map(|b| b.valid_plays)
        .sum::<u64>()
        .max(1);
    let mut col = column![text("Time-of-Day Share").size(12).color(p.text_secondary)].spacing(8);
    for (idx, bucket) in analytics.time_of_day.iter().enumerate() {
        let pct = bucket.valid_plays as f32 / total_tod_plays as f32 * 100.0;
        let fill_color = match idx {
            0 => Color::from_rgb8(245, 158, 11),
            1 => Color::from_rgb8(56, 189, 248),
            2 => Color::from_rgb8(244, 114, 182),
            _ => p.accent,
        };
        col = col.push(
            column![
                row![
                    text(format!("{} ({})", bucket.label, bucket.hour_range))
                        .size(11)
                        .color(p.text_primary)
                        .width(Length::Fill),
                    text(format!("{pct:.0}% · {} plays", bucket.valid_plays))
                        .size(11)
                        .color(p.text_secondary),
                ],
                ratio_bar(pct / 100.0, fill_color),
            ]
            .spacing(3),
        );
    }
    col.width(Length::Fill).into()
}

fn build_behavior_donut_card<'a>(
    p: &'a Palette,
    analytics: &ListeningAnalytics,
    donut_handle: Handle,
    stack_inner: bool,
) -> Element<'a, Message> {
    let donut = svg_chart_fixed(donut_handle, 156.0, 156.0);

    let legend = column![
        legend_row(
            p,
            "Valid / Completed",
            format!("{} plays", analytics.completed_or_valid_plays),
            p.accent,
        ),
        legend_row(
            p,
            "Partial Listens",
            format!("{} plays", analytics.partial_plays),
            Color::from_rgb8(56, 189, 248),
        ),
        legend_row(
            p,
            "Quick Skips (<30s)",
            format!(
                "{} plays ({:.0}%)",
                analytics.quick_skips, analytics.skip_rate_pct
            ),
            style::STATUS_ERR,
        ),
        legend_row(
            p,
            "Total Recorded Events",
            format!("{}", analytics.total_events_recorded),
            p.text_primary,
        ),
    ]
    .spacing(8)
    .width(Length::Fill);

    container(
        column![
            text("Playback Engagement Ratio")
                .size(14)
                .color(p.text_primary),
            pair_or_stack(stack_inner, donut, legend.into()),
        ]
        .spacing(10),
    )
    .padding([16, 18])
    .width(Length::Fill)
    .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
    .into()
}

fn build_format_donut_card<'a>(
    p: &'a Palette,
    analytics: &ListeningAnalytics,
    donut_handle: Handle,
    stack_inner: bool,
) -> Element<'a, Message> {
    let total_tracks = analytics.library_track_count.max(1);
    let donut = svg_chart_fixed(donut_handle, 156.0, 156.0);

    let mut legend = column![].spacing(8).width(Length::Fill);
    if analytics.format_shares.is_empty() {
        legend = legend.push(
            text("Scan a local folder to visualize codec mix.")
                .size(12)
                .color(p.text_tertiary),
        );
    } else {
        for (idx, share) in analytics.format_shares.iter().take(5).enumerate() {
            let pct = share.track_count as f32 / total_tracks as f32 * 100.0;
            let color = hex_to_color(FORMAT_COLORS[idx % FORMAT_COLORS.len()]);
            legend = legend.push(legend_row(
                p,
                share.format.clone(),
                format!("{} tracks ({pct:.0}%)", share.track_count),
                color,
            ));
        }
    }

    container(
        column![
            text("Library Codec & Hi-Fi Mix")
                .size(14)
                .color(p.text_primary),
            pair_or_stack(stack_inner, donut, legend.into()),
        ]
        .spacing(10),
    )
    .padding([16, 18])
    .width(Length::Fill)
    .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
    .into()
}

fn build_top_artists_card<'a>(
    p: &'a Palette,
    analytics: &ListeningAnalytics,
) -> Element<'a, Message> {
    let mut col = column![text("Top Artists (Ranked Bar Comparison)")
        .size(14)
        .color(p.text_primary)]
    .spacing(8);
    if analytics.top_artists.is_empty() {
        col = col.push(text("No plays yet.").size(12).color(p.text_tertiary));
    } else {
        let max_plays = analytics.top_artists[0].play_count.max(1) as f32;
        for (idx, a) in analytics.top_artists.iter().take(5).enumerate() {
            let bar_color = if idx == 0 {
                p.accent
            } else {
                Color::from_rgb8(56, 189, 248)
            };
            col = col.push(
                column![
                    row![
                        text(format!("{}. {}", idx + 1, a.artist))
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::Fill),
                        text(format!(
                            "{} plays · {}",
                            a.play_count,
                            format_duration_ms(a.total_listened_ms)
                        ))
                        .size(11)
                        .color(p.text_secondary),
                    ]
                    .align_y(Alignment::Center),
                    ratio_bar(a.play_count as f32 / max_plays, bar_color),
                ]
                .spacing(4),
            );
        }
    }
    container(col)
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
        .into()
}

fn build_top_tracks_card<'a>(
    p: &'a Palette,
    top_rows: &[(String, u64, u64)],
) -> Element<'a, Message> {
    let mut col = column![text("Top Tracks (Ranked Bar Comparison)")
        .size(14)
        .color(p.text_primary)]
    .spacing(8);
    if top_rows.is_empty() {
        col = col.push(text("No plays yet.").size(12).color(p.text_tertiary));
    } else {
        let max_plays = top_rows[0].1.max(1) as f32;
        for (idx, (title, play_count, total_listened_ms)) in top_rows.iter().enumerate() {
            let bar_color = if idx == 0 {
                p.accent
            } else {
                Color::from_rgb8(167, 139, 250)
            };
            col = col.push(
                column![
                    row![
                        text(format!("{}. {}", idx + 1, title))
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::Fill),
                        text(format!(
                            "{} plays · {}",
                            play_count,
                            format_duration_ms(*total_listened_ms)
                        ))
                        .size(11)
                        .color(p.text_secondary),
                    ]
                    .align_y(Alignment::Center),
                    ratio_bar(*play_count as f32 / max_plays, bar_color),
                ]
                .spacing(4),
            );
        }
    }
    container(col)
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)))
        .into()
}

fn legend_row<'a>(
    p: &'a Palette,
    label: impl Into<String>,
    value: String,
    dot_color: Color,
) -> Element<'a, Message> {
    row![
        container(text("").size(1))
            .width(Length::Fixed(10.0))
            .height(Length::Fixed(10.0))
            .style(move |_| style::cover_tile(dot_color, 99.0)),
        text(label.into())
            .size(12)
            .color(p.text_primary)
            .width(Length::Fill),
        text(value).size(11).color(p.text_secondary),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn ratio_bar<'a>(ratio: f32, fill_color: Color) -> Element<'a, Message> {
    let pct = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let filled_portion = ((pct * 100.0).round() as u16).max(u16::from(pct > 0.0));
    let empty_portion = 100u16.saturating_sub(filled_portion);

    let mut r = row![].width(Length::Fill).height(Length::Fixed(6.0));
    if filled_portion > 0 {
        r = r.push(
            container(text("").size(1))
                .width(Length::FillPortion(filled_portion))
                .height(Length::Fixed(6.0))
                .style(move |_| style::cover_tile(fill_color, 99.0)),
        );
    }
    if empty_portion > 0 {
        r = r.push(
            container(text("").size(1))
                .width(Length::FillPortion(empty_portion))
                .height(Length::Fixed(6.0)),
        );
    }

    container(r)
        .width(Length::Fill)
        .height(Length::Fixed(6.0))
        .style(|_| iced::widget::container::Style {
            background: Some(iced::Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, 0.08,
            ))),
            border: iced::Border {
                radius: 99.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn svg_chart<'a>(handle: Handle, height_px: f32) -> Element<'a, Message> {
    Svg::new(handle)
        .width(Length::Fill)
        .height(Length::Fixed(height_px))
        .into()
}

fn svg_chart_fixed<'a>(handle: Handle, width_px: f32, height_px: f32) -> Element<'a, Message> {
    Svg::new(handle)
        .width(Length::Fixed(width_px))
        .height(Length::Fixed(height_px))
        .into()
}

fn format_delta_label(delta_pct: Option<f32>, suffix: &str) -> String {
    match delta_pct {
        Some(pct) if pct.is_finite() && pct >= 0.0 => format!("+{pct:.0}% {suffix}"),
        Some(pct) if pct.is_finite() => format!("{pct:.0}% {suffix}"),
        _ => format!("Baseline {suffix}"),
    }
}

fn hex_to_color(hex: &str) -> Color {
    match crate::theme::parse_hex_rgb(hex) {
        Some((r, g, b)) => Color::from_rgb8(r, g, b),
        None => Color::from_rgb8(30, 215, 96),
    }
}
