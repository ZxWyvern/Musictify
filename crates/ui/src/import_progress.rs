//! Per-song download progress tracking for `yt-dlp` imports.
//!
//! `yt-dlp` runs on a blocking worker thread and emits one structured line per
//! progress update via `--progress-template`. The GUI polls a shared
//! [`ImportProgressHandle`] on a short timer and renders one row per song.

use std::path::Path;
use std::sync::{Arc, Mutex};

/// Prefix used by the custom `yt-dlp` progress template.
pub const PROGRESS_PREFIX: &str = "RUSTUNE_PROGRESS|";

/// `yt-dlp` progress template argument (passed after `--progress-template`).
///
/// Fields: id, playlist index/count, downloaded bytes, total/estimated bytes,
/// speed, ETA, percent string, and title. Missing values are rendered as `NA`.
pub const PROGRESS_TEMPLATE: &str = "download:RUSTUNE_PROGRESS|%(info.id)s|%(info.playlist_index)s|%(info.playlist_count)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|%(progress._percent_str)s|%(info.title)s";

/// Lifecycle state for one downloaded song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportItemState {
    Downloading,
    Done,
    Failed,
}

impl ImportItemState {
    /// Short human-readable label used in the Downloads progress list.
    pub fn label(self) -> &'static str {
        match self {
            Self::Downloading => "Downloading",
            Self::Done => "Done",
            Self::Failed => "Failed",
        }
    }
}

/// Parsed progress update for one video.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressUpdate {
    pub id: String,
    pub title: Option<String>,
    pub playlist_index: Option<u32>,
    pub playlist_count: Option<u32>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<f64>,
    pub eta_secs: Option<u64>,
    pub percent: Option<f32>,
}

/// UI-ready progress row for a single song.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportItemProgress {
    pub key: String,
    pub title: String,
    pub state: ImportItemState,
    pub playlist_index: Option<u32>,
    pub playlist_count: Option<u32>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<f64>,
    pub eta_secs: Option<u64>,
    /// Percent in `[0.0, 100.0]` when known.
    pub percent: Option<f32>,
    pub error: Option<String>,
}

impl ImportItemProgress {
    /// Progress bar fraction in `[0.0, 1.0]`.
    pub fn progress_fraction(&self) -> f32 {
        if self.state == ImportItemState::Done {
            return 1.0;
        }
        let pct = self.percent.filter(|p| p.is_finite()).unwrap_or(0.0);
        pct.clamp(0.0, 100.0) / 100.0
    }

    /// Detail line shown under the progress bar.
    pub fn detail_line(&self) -> String {
        if self.state == ImportItemState::Failed {
            return self
                .error
                .clone()
                .filter(|err| !err.trim().is_empty())
                .unwrap_or_else(|| "Download failed.".to_string());
        }
        if self.state == ImportItemState::Done {
            return match (self.downloaded_bytes, self.total_bytes) {
                (Some(done), Some(total)) if total > 0 => {
                    format!(
                        "{} / {} · Complete",
                        format_bytes(done),
                        format_bytes(total)
                    )
                }
                (Some(done), _) if done > 0 => format!("{} · Complete", format_bytes(done)),
                _ => "Complete".to_string(),
            };
        }

        let mut parts = Vec::new();
        match (self.downloaded_bytes, self.total_bytes) {
            (Some(done), Some(total)) if total > 0 => {
                parts.push(format!("{} / {}", format_bytes(done), format_bytes(total)));
            }
            (Some(done), _) if done > 0 => parts.push(format_bytes(done)),
            _ => {}
        }
        if let Some(speed) = self.speed_bps.filter(|s| s.is_finite() && *s > 0.0) {
            parts.push(format!("{}/s", format_bytes(speed as u64)));
        }
        if let Some(eta) = self.eta_secs {
            parts.push(format!("ETA {}", format_eta_secs(eta)));
        }
        if parts.is_empty() {
            "Starting download...".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

/// Final per-item outcome counts after `yt-dlp` exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalImportOutcome {
    pub succeeded: usize,
    pub failed: usize,
    pub first_error: Option<String>,
}

#[derive(Debug, Default)]
struct ProgressInner {
    items: Vec<ImportItemProgress>,
    error_counter: u64,
}

/// Thread-safe handle shared between the importer worker and the Iced GUI.
#[derive(Debug, Clone, Default)]
pub struct ImportProgressHandle {
    inner: Arc<Mutex<ProgressInner>>,
}

impl ImportProgressHandle {
    /// Creates an empty progress tracker.
    pub fn new() -> Self {
        Self::default()
    }

    fn with_inner<R>(&self, f: impl FnOnce(&mut ProgressInner) -> R) -> R {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut guard)
    }

    /// Returns a point-in-time copy of all per-song rows.
    pub fn snapshot(&self) -> Vec<ImportItemProgress> {
        self.with_inner(|inner| inner.items.clone())
    }

    /// Parses and applies one stdout/stderr line from `yt-dlp`.
    pub fn record_line(&self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(update) = parse_progress_line(trimmed) {
            self.apply_progress(update);
            return;
        }
        if let Some((video_id, message)) = parse_error_line(trimmed) {
            self.record_error(video_id.as_deref(), &message);
            return;
        }
        if let Some(video_id) = parse_already_downloaded_line(trimmed) {
            self.mark_already_downloaded(&video_id);
        }
    }

    fn apply_progress(&self, update: ProgressUpdate) {
        self.with_inner(|inner| apply_progress_update(inner, update));
    }

    /// Records a failed item, associating it with `video_id` when available.
    pub fn record_error(&self, video_id: Option<&str>, message: &str) {
        let cleaned = message.trim();
        let message = if cleaned.is_empty() {
            "Download failed."
        } else {
            cleaned
        };
        self.with_inner(|inner| {
            if let Some(id) = video_id.filter(|id| !id.trim().is_empty()) {
                let id = id.trim();
                if let Some(item) = inner.items.iter_mut().find(|item| item.key == id) {
                    item.state = ImportItemState::Failed;
                    item.error = Some(message.to_string());
                    item.speed_bps = None;
                    item.eta_secs = None;
                    return;
                }
                inner.items.push(ImportItemProgress {
                    key: id.to_string(),
                    title: id.to_string(),
                    state: ImportItemState::Failed,
                    playlist_index: None,
                    playlist_count: None,
                    downloaded_bytes: None,
                    total_bytes: None,
                    speed_bps: None,
                    eta_secs: None,
                    percent: None,
                    error: Some(message.to_string()),
                });
                return;
            }

            // yt-dlp sometimes omits the video ID for single-item download
            // errors; attach the error to the sole in-flight row if present.
            let downloading: Vec<usize> = inner
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.state == ImportItemState::Downloading)
                .map(|(idx, _)| idx)
                .collect();
            if downloading.len() == 1 {
                let item = &mut inner.items[downloading[0]];
                item.state = ImportItemState::Failed;
                item.error = Some(message.to_string());
                item.speed_bps = None;
                item.eta_secs = None;
                return;
            }

            inner.error_counter += 1;
            inner.items.push(ImportItemProgress {
                key: format!("error-{}", inner.error_counter),
                title: "Download error".to_string(),
                state: ImportItemState::Failed,
                playlist_index: None,
                playlist_count: None,
                downloaded_bytes: None,
                total_bytes: None,
                speed_bps: None,
                eta_secs: None,
                percent: None,
                error: Some(message.to_string()),
            });
        });
    }

    fn mark_already_downloaded(&self, video_id: &str) {
        self.with_inner(|inner| {
            if let Some(item) = inner.items.iter_mut().find(|item| item.key == video_id) {
                if item.state != ImportItemState::Failed {
                    item.state = ImportItemState::Done;
                    item.percent = Some(100.0);
                    item.eta_secs = None;
                }
                return;
            }
            inner.items.push(ImportItemProgress {
                key: video_id.to_string(),
                title: video_id.to_string(),
                state: ImportItemState::Done,
                playlist_index: None,
                playlist_count: None,
                downloaded_bytes: None,
                total_bytes: None,
                speed_bps: None,
                eta_secs: None,
                percent: Some(100.0),
                error: None,
            });
        });
    }

    /// Resolves remaining rows once `yt-dlp` exits and returns outcome counts.
    pub fn finalize(&self, exit_success: bool, fallback_error: Option<&str>) -> FinalImportOutcome {
        self.with_inner(|inner| {
            if !exit_success {
                let fallback = fallback_error
                    .map(str::trim)
                    .filter(|msg| !msg.is_empty())
                    .unwrap_or("yt-dlp exited with an error");
                let mut any_failed = false;
                for item in &mut inner.items {
                    match item.state {
                        ImportItemState::Failed => any_failed = true,
                        ImportItemState::Downloading => {
                            item.state = ImportItemState::Failed;
                            item.error = Some(fallback.to_string());
                            item.speed_bps = None;
                            item.eta_secs = None;
                            any_failed = true;
                        }
                        ImportItemState::Done => {}
                    }
                }
                if !any_failed {
                    inner.error_counter += 1;
                    inner.items.push(ImportItemProgress {
                        key: format!("error-{}", inner.error_counter),
                        title: "Download error".to_string(),
                        state: ImportItemState::Failed,
                        playlist_index: None,
                        playlist_count: None,
                        downloaded_bytes: None,
                        total_bytes: None,
                        speed_bps: None,
                        eta_secs: None,
                        percent: None,
                        error: Some(fallback.to_string()),
                    });
                }
            } else {
                for item in &mut inner.items {
                    if item.state == ImportItemState::Downloading {
                        item.state = ImportItemState::Done;
                        item.percent = Some(100.0);
                        item.eta_secs = None;
                    }
                }
            }

            let succeeded = inner
                .items
                .iter()
                .filter(|item| item.state == ImportItemState::Done)
                .count();
            let failed = inner
                .items
                .iter()
                .filter(|item| item.state == ImportItemState::Failed)
                .count();
            let first_error = inner
                .items
                .iter()
                .find(|item| item.state == ImportItemState::Failed)
                .and_then(|item| item.error.clone());

            FinalImportOutcome {
                succeeded,
                failed,
                first_error,
            }
        })
    }
}

fn apply_progress_update(inner: &mut ProgressInner, update: ProgressUpdate) {
    const MAX_PROGRESS_ITEMS: usize = 1000;
    let normalized_percent = update
        .percent
        .filter(|p| p.is_finite())
        .map(|percent| percent.clamp(0.0, 100.0));
    if let Some(item) = inner.items.iter_mut().find(|item| item.key == update.id) {
        if let Some(title) = update.title.filter(|title| !title.trim().is_empty()) {
            item.title = title;
        }
        if update.playlist_index.is_some() {
            item.playlist_index = update.playlist_index;
        }
        if update.playlist_count.is_some() {
            item.playlist_count = update.playlist_count;
        }
        if update.downloaded_bytes.is_some() {
            item.downloaded_bytes = update.downloaded_bytes;
        }
        if update.total_bytes.is_some() {
            item.total_bytes = update.total_bytes;
        }
        if update.speed_bps.is_some() {
            item.speed_bps = update.speed_bps;
        }
        if update.eta_secs.is_some() {
            item.eta_secs = update.eta_secs;
        }
        if normalized_percent.is_some() {
            item.percent = normalized_percent;
        }
        if item.state != ImportItemState::Failed && item.percent.unwrap_or(0.0) >= 99.95 {
            item.state = ImportItemState::Done;
            item.percent = Some(100.0);
            item.eta_secs = None;
        }
        return;
    }

    let title = update
        .title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| update.id.clone());
    let state = if normalized_percent.unwrap_or(0.0) >= 99.95 {
        ImportItemState::Done
    } else {
        ImportItemState::Downloading
    };
    if inner.items.len() >= MAX_PROGRESS_ITEMS {
        if let Some(done_idx) = inner
            .items
            .iter()
            .position(|item| item.state != ImportItemState::Downloading)
        {
            inner.items.remove(done_idx);
        } else {
            inner.items.remove(0);
        }
    }
    inner.items.push(ImportItemProgress {
        key: update.id,
        title,
        state,
        playlist_index: update.playlist_index,
        playlist_count: update.playlist_count,
        downloaded_bytes: update.downloaded_bytes,
        total_bytes: update.total_bytes,
        speed_bps: update.speed_bps,
        eta_secs: if state == ImportItemState::Done {
            None
        } else {
            update.eta_secs
        },
        percent: normalized_percent.or(if state == ImportItemState::Done {
            Some(100.0)
        } else {
            None
        }),
        error: None,
    });
}

/// Parses one `RUSTUNE_PROGRESS|...` line emitted by `yt-dlp`.
pub fn parse_progress_line(line: &str) -> Option<ProgressUpdate> {
    let payload = line.trim().strip_prefix(PROGRESS_PREFIX)?;
    let mut parts = payload.splitn(10, '|');
    let id_field = opt_text(parts.next()?);
    let playlist_index = opt_u32(parts.next().unwrap_or(""));
    let playlist_count = opt_u32(parts.next().unwrap_or(""));
    let downloaded_bytes = opt_u64(parts.next().unwrap_or(""));
    let total_raw = opt_u64(parts.next().unwrap_or(""));
    let estimate = opt_u64(parts.next().unwrap_or(""));
    let speed_bps = opt_f64(parts.next().unwrap_or(""));
    let eta_secs = opt_f64(parts.next().unwrap_or("")).map(|eta| eta.max(0.0).round() as u64);
    let percent_field = opt_percent(parts.next().unwrap_or(""));
    let title = opt_text(parts.next().unwrap_or(""));
    let id = id_field
        .or_else(|| title.clone())
        .unwrap_or_else(|| "unknown".to_string());

    let total_bytes = total_raw.or(estimate);
    let percent = percent_field.or_else(|| match (downloaded_bytes, total_bytes) {
        (Some(done), Some(total)) if total > 0 => {
            Some((done as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32)
        }
        _ => None,
    });

    Some(ProgressUpdate {
        id,
        title,
        playlist_index,
        playlist_count,
        downloaded_bytes,
        total_bytes,
        speed_bps,
        eta_secs,
        percent,
    })
}

/// Parses an `ERROR: ...` line from `yt-dlp` and extracts a YouTube video ID
/// when the line is shaped like `ERROR: [extractor] <id>: <message>`.
pub fn parse_error_line(line: &str) -> Option<(Option<String>, String)> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("ERROR:")?.trim();
    if rest.is_empty() {
        return None;
    }
    let video_id = extract_error_video_id(rest);
    Some((video_id, rest.to_string()))
}

fn extract_error_video_id(rest: &str) -> Option<String> {
    let open = rest.find('[')?;
    let close_rel = rest[open + 1..].find(']')?;
    let after = rest[open + 1 + close_rel + 1..].trim_start();
    let (head, _) = after.split_once(':')?;
    let candidate = head.trim();
    if looks_like_video_id(candidate) {
        Some(candidate.to_string())
    } else {
        None
    }
}

fn parse_already_downloaded_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix("[download]")?.trim();
    let marker = " has already been downloaded";
    let path_part = rest.strip_suffix(marker)?.trim();
    let stem = Path::new(path_part).file_stem()?.to_string_lossy();
    let stem = stem.trim();
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_string())
    }
}

fn looks_like_video_id(candidate: &str) -> bool {
    candidate.len() == 11
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn is_missing_field(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("NA")
        || trimmed.eq_ignore_ascii_case("N/A")
        || trimmed == "None"
}

fn opt_text(raw: &str) -> Option<String> {
    if is_missing_field(raw) {
        None
    } else {
        Some(raw.trim().to_string())
    }
}

fn opt_f64(raw: &str) -> Option<f64> {
    if is_missing_field(raw) {
        return None;
    }
    raw.trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

fn opt_u64(raw: &str) -> Option<u64> {
    if is_missing_field(raw) {
        return None;
    }
    let trimmed = raw.trim();
    if let Ok(value) = trimmed.parse::<u64>() {
        return Some(value);
    }
    trimmed
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value as u64)
}

fn opt_u32(raw: &str) -> Option<u32> {
    opt_u64(raw).map(|value| value.min(u64::from(u32::MAX)) as u32)
}

fn opt_percent(raw: &str) -> Option<f32> {
    if is_missing_field(raw) {
        return None;
    }
    let trimmed = raw.trim().trim_end_matches('%').trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 100.0))
}

/// Formats a byte count with binary units.
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2} GB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats an ETA in seconds as `m:ss` or `h:mm:ss`.
pub fn format_eta_secs(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let remainder = secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{remainder:02}")
    } else {
        format!("{mins}:{remainder:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_progress_template_line() {
        let line = "RUSTUNE_PROGRESS|dQw4w9WgXcQ|3|12|1048576|10485760|NA|1012009.25|9| 10.0%|Song | Remix";
        let update = parse_progress_line(line).expect("progress line should parse");
        assert_eq!(update.id, "dQw4w9WgXcQ");
        assert_eq!(update.playlist_index, Some(3));
        assert_eq!(update.playlist_count, Some(12));
        assert_eq!(update.downloaded_bytes, Some(1_048_576));
        assert_eq!(update.total_bytes, Some(10_485_760));
        assert_eq!(update.eta_secs, Some(9));
        assert!((update.percent.unwrap() - 10.0).abs() < 0.01);
        assert_eq!(update.title.as_deref(), Some("Song | Remix"));
        assert!(update.speed_bps.unwrap() > 1_000_000.0);
    }

    #[test]
    fn progress_line_uses_estimate_and_computes_percent() {
        let line = "RUSTUNE_PROGRESS|abc12345678|NA|NA|512|NA|1024|NA|NA|NA|Title";
        let update = parse_progress_line(line).expect("progress line should parse");
        assert_eq!(update.total_bytes, Some(1024));
        assert_eq!(update.percent, Some(50.0));
    }

    #[test]
    fn parses_error_line_with_video_id() {
        let (id, msg) = parse_error_line("ERROR: [youtube] dQw4w9WgXcQ: Video unavailable")
            .expect("error should parse");
        assert_eq!(id.as_deref(), Some("dQw4w9WgXcQ"));
        assert!(msg.contains("Video unavailable"));
    }

    #[test]
    fn tracks_per_song_progress_and_failures() {
        let handle = ImportProgressHandle::new();
        handle.record_line("RUSTUNE_PROGRESS|dQw4w9WgXcQ|1|2|100|1000|NA|500|2| 10.0%|First");
        handle.record_line("RUSTUNE_PROGRESS|dQw4w9WgXcQ|1|2|1000|1000|NA|NA|NA|100.0%|First");
        handle.record_line("ERROR: [youtube] abcdefghijk: Private video");

        let items = handle.snapshot();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].state, ImportItemState::Done);
        assert_eq!(items[0].percent, Some(100.0));
        assert_eq!(items[1].state, ImportItemState::Failed);
        assert!(items[1].error.as_deref().unwrap().contains("Private video"));

        let outcome = handle.finalize(true, None);
        assert_eq!(outcome.succeeded, 1);
        assert_eq!(outcome.failed, 1);
    }

    #[test]
    fn finalize_failure_marks_pending_item_failed() {
        let handle = ImportProgressHandle::new();
        handle.record_line("RUSTUNE_PROGRESS|dQw4w9WgXcQ|NA|NA|512|2048|NA|100|10| 25.0%|Halfway");
        let outcome = handle.finalize(false, Some("network error"));
        assert_eq!(outcome.succeeded, 0);
        assert_eq!(outcome.failed, 1);
        assert_eq!(outcome.first_error.as_deref(), Some("network error"));
        let items = handle.snapshot();
        assert_eq!(items[0].state, ImportItemState::Failed);
        assert_eq!(items[0].error.as_deref(), Some("network error"));
    }

    #[test]
    fn already_downloaded_line_marks_item_done() {
        let handle = ImportProgressHandle::new();
        handle.record_line("[download] C:/Music/dQw4w9WgXcQ.m4a has already been downloaded");
        let items = handle.snapshot();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "dQw4w9WgXcQ");
        assert_eq!(items[0].state, ImportItemState::Done);
        assert_eq!(items[0].progress_fraction(), 1.0);
    }

    #[test]
    fn formats_bytes_and_eta_for_display() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_eta_secs(9), "0:09");
        assert_eq!(format_eta_secs(125), "2:05");
        assert_eq!(format_eta_secs(3725), "1:02:05");
    }
}
