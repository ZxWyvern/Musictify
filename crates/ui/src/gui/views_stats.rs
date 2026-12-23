//! Listening analytics, streaks, audio path telemetry, and Recap Card export view.

use std::collections::BTreeMap;

use iced::widget::{button, column, container, row, rule, scrollable, text, Space};
use iced::{Alignment, Color, Element, Length};
use rustune_stats::{compute_patterns, compute_summary, is_valid_scrobble, top_tracks};

use crate::gui_helpers::{format_duration_ms, now_epoch_ms};
use crate::style;

use super::{Message, RustuneApp};

impl RustuneApp {
    pub(super) fn view_stats(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let events = self.db.list_play_events(500).unwrap_or_default();
        let now_ms = now_epoch_ms();
        let summary = compute_summary(&events, now_ms);
        let patterns = compute_patterns(&events, now_ms);
        let top_tr = top_tracks(&events, 5);
        let mut artist_totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for ev in &events {
            if is_valid_scrobble(ev.listened_ms, ev.duration_ms) {
                let entry = artist_totals.entry(ev.artist.clone()).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += ev.listened_ms;
            }
        }
        let mut top_art: Vec<(String, u64, u64)> = artist_totals
            .into_iter()
            .map(|(name, (plays, ms))| (name, plays, ms))
            .collect();
        top_art.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
        top_art.truncate(5);

        let lead = container(
            column![
                text("All time listening").size(12).color(p.text_secondary),
                text(format_duration_ms(summary.all_time.listened_ms))
                    .size(40)
                    .color(p.text_primary),
                text(format!(
                    "{} valid plays recorded",
                    summary.all_time.play_count
                ))
                .size(13)
                .color(p.accent),
            ]
            .spacing(6),
        )
        .padding([20, 22])
        .width(Length::FillPortion(2))
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let period_row = |label: &'static str, value: String| {
            column![
                row![
                    text(label).size(13).color(p.text_secondary),
                    Space::new().width(Length::Fill),
                    text(value).size(16).color(p.text_primary),
                ]
                .padding([12, 4])
                .align_y(Alignment::Center),
                rule::horizontal(1).style(move |_| style::hairline_rule(p)),
            ]
        };

        let breakdown = column![
            period_row("Today", format_duration_ms(summary.today.listened_ms)),
            period_row(
                "Last 7 days",
                format_duration_ms(summary.last_7d.listened_ms)
            ),
            period_row(
                "Last 30 days",
                format_duration_ms(summary.last_30d.listened_ms)
            ),
        ]
        .width(Length::FillPortion(3));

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
        let path_card = container(
            column![
                text("Audio path").size(14).color(p.text_primary),
                row![
                    column![
                        text("Source").size(11).color(p.text_tertiary),
                        text(src_rate).size(13).color(p.text_primary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    column![
                        text("Output").size(11).color(p.text_tertiary),
                        text(out_rate).size(13).color(p.text_primary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    column![
                        text("Channels").size(11).color(p.text_tertiary),
                        text(ch_label).size(13).color(p.text_primary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    column![
                        text("Resampler").size(11).color(p.text_tertiary),
                        text(mode_label).size(13).color(p.accent),
                    ]
                    .spacing(2)
                    .width(Length::FillPortion(2)),
                    column![
                        text("Underruns").size(11).color(p.text_tertiary),
                        text(format!("{}", snap.underruns)).size(13).color(
                            if snap.underruns == 0 {
                                style::STATUS_OK
                            } else {
                                style::STATUS_ERR
                            }
                        ),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ]
                .spacing(12),
            ]
            .spacing(10),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let streak_card = container(
            row![
                column![
                    text("Current Streak").size(11).color(p.text_tertiary),
                    text(format!("{} day(s)", patterns.current_streak_days))
                        .size(16)
                        .color(p.accent),
                ]
                .spacing(2)
                .width(Length::Fill),
                column![
                    text("Longest Streak").size(11).color(p.text_tertiary),
                    text(format!("{} day(s)", patterns.longest_streak_days))
                        .size(16)
                        .color(p.text_primary),
                ]
                .spacing(2)
                .width(Length::Fill),
                column![
                    text("Peak Listening Hour (UTC)")
                        .size(11)
                        .color(p.text_tertiary),
                    text(
                        patterns
                            .peak_hour_utc
                            .map(|h| format!("{h:02}:00 UTC"))
                            .unwrap_or_else(|| "—".to_string())
                    )
                    .size(16)
                    .color(p.text_primary),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(12),
        )
        .padding([14, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let mut top_artists_col =
            column![text("Top Artists").size(14).color(p.text_primary)].spacing(6);
        if top_art.is_empty() {
            top_artists_col =
                top_artists_col.push(text("No plays yet.").size(12).color(p.text_tertiary));
        } else {
            for (idx, (name, play_count, listened_ms)) in top_art.iter().enumerate() {
                top_artists_col = top_artists_col.push(
                    row![
                        text(format!("{}. {}", idx + 1, name))
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::Fill),
                        text(format!(
                            "{play_count} plays · {}",
                            format_duration_ms(*listened_ms)
                        ))
                        .size(11)
                        .color(p.text_secondary),
                    ]
                    .align_y(Alignment::Center),
                );
            }
        }

        let mut top_tracks_col =
            column![text("Top Tracks").size(14).color(p.text_primary)].spacing(6);
        if top_tr.is_empty() {
            top_tracks_col =
                top_tracks_col.push(text("No plays yet.").size(12).color(p.text_tertiary));
        } else {
            for (idx, t) in top_tr.iter().enumerate() {
                let title = self
                    .tracks
                    .iter()
                    .find(|tr| tr.id == t.track_id)
                    .map(|tr| tr.title.as_str())
                    .unwrap_or(t.track_id.as_str());
                top_tracks_col = top_tracks_col.push(
                    row![
                        text(format!("{}. {}", idx + 1, title))
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::Fill),
                        text(format!(
                            "{} plays · {}",
                            t.play_count,
                            format_duration_ms(t.total_listened_ms)
                        ))
                        .size(11)
                        .color(p.text_secondary),
                    ]
                    .align_y(Alignment::Center),
                );
            }
        }

        let charts_row = row![
            container(top_artists_col)
                .padding([14, 16])
                .width(Length::Fill)
                .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04))),
            container(top_tracks_col)
                .padding([14, 16])
                .width(Length::Fill)
                .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04))),
        ]
        .spacing(12);

        let header = row![
            text("Listening").size(24).color(p.text_primary),
            Space::new().width(Length::Fill),
            button(text("Export Recap Card").size(12))
                .padding([8, 16])
                .style(move |_, status| style::accent_button(p, status))
                .on_press(Message::ExportRecapCard),
        ]
        .align_y(Alignment::Center);

        let mut content = column![
            header,
            row![lead, breakdown].spacing(28).align_y(Alignment::Start),
            streak_card,
            charts_row,
            path_card,
        ]
        .spacing(16);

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

        scrollable(content)
            .height(Length::Fill)
            .style(move |_, status| style::quiet_scrollable(p, status))
            .into()
    }
}
