//! Bounded 3-parallel download queue worker with deduplication, retry backoff,
//! pause/resume control, and HTTP 429 jitter for large playlists (PRD F-13, F-14, F-19).

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, Notify, Semaphore};
use tokio::task::JoinSet;
use url::Url;

use crate::backoff::retry_delay_ms;
use crate::error::DownloadError;
use crate::validator::validate_youtube_url;

/// Maximum concurrent downloads permitted by PRD §4.2 / R-03.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 3;

/// Playlist size above which random jitter is added between downloads (F-19).
pub const JITTER_PLAYLIST_THRESHOLD: usize = 50;

/// Single queued download request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedDownload {
    pub url: String,
    pub video_id: String,
}

/// Outcome of processing a single queued download item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadJobResult {
    pub video_id: String,
    pub url: String,
    pub attempts: u32,
    pub succeeded: bool,
    pub error: Option<String>,
}

/// Async execution strategy for a validated YouTube download job (mockable in tests).
pub trait DownloadExecutor: Send + Sync + 'static {
    fn execute<'a>(
        &'a self,
        job: &'a QueuedDownload,
    ) -> Pin<Box<dyn Future<Output = Result<(), DownloadError>> + Send + 'a>>;
}

/// Configuration for [`DownloadQueueWorker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueConfig {
    pub max_concurrency: usize,
    pub max_retries: u32,
    pub backoff_base_ms: u64,
    pub backoff_max_ms: u64,
    pub offline_strict: bool,
    pub consent_accepted: bool,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            max_concurrency: MAX_CONCURRENT_DOWNLOADS,
            max_retries: 3,
            backoff_base_ms: 500,
            backoff_max_ms: 15_000,
            offline_strict: true,
            consent_accepted: false,
        }
    }
}

/// Extracts the canonical YouTube video ID (`watch?v=...`, `youtu.be/...`, `shorts/...`).
pub fn extract_yt_video_id(raw_url: &str) -> Result<String, DownloadError> {
    let url = validate_youtube_url(raw_url)?;
    extract_id_from_url(&url).ok_or_else(|| {
        DownloadError::InvalidUrl("could not extract YouTube video ID from URL".to_string())
    })
}

fn is_valid_yt_video_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn extract_id_from_url(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    if host == "youtu.be" {
        let seg = url.path_segments()?.next()?;
        if is_valid_yt_video_id(seg) {
            return Some(seg.to_string());
        }
    }
    if let Some((_, v)) = url.query_pairs().find(|(k, _)| k == "v") {
        let val = v.trim();
        if is_valid_yt_video_id(val) {
            return Some(val.to_string());
        }
    }
    let mut segs = url.path_segments()?;
    if matches!(segs.next(), Some("shorts" | "embed")) {
        let id = segs.next()?;
        if is_valid_yt_video_id(id) {
            return Some(id.to_string());
        }
    }
    None
}

/// Deterministic small jitter delay (in ms) inserted between requests when
/// `playlist_len > JITTER_PLAYLIST_THRESHOLD` to avoid HTTP 429 throttling (F-19).
pub fn jitter_delay_ms(playlist_len: usize, seed: u64) -> u64 {
    if playlist_len <= JITTER_PLAYLIST_THRESHOLD {
        return 0;
    }
    // Simple splitmix64 step in [300, 1500) ms.
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    300 + (z % 1_200)
}

/// Bounded parallel download queue with deduplication and pause/cancel controls.
pub struct DownloadQueueWorker {
    config: QueueConfig,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    state_notify: Arc<Notify>,
    seen_ids: Arc<Mutex<HashSet<String>>>,
}

impl DownloadQueueWorker {
    /// Creates a new download queue worker using `config`.
    pub fn new(config: QueueConfig) -> Self {
        let clamped = QueueConfig {
            max_concurrency: config.max_concurrency.clamp(1, MAX_CONCURRENT_DOWNLOADS),
            ..config
        };
        Self {
            config: clamped,
            paused: Arc::new(AtomicBool::new(false)),
            cancelled: Arc::new(AtomicBool::new(false)),
            state_notify: Arc::new(Notify::new()),
            seen_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Release);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Release);
        self.state_notify.notify_waiters();
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.state_notify.notify_waiters();
    }

    /// Clears a prior cancellation signal before starting a new batch.
    pub fn reset_cancel(&self) {
        self.cancelled.store(false, Ordering::Release);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Validates and deduplicates URLs by `yt_video_id`, returning accepted jobs
    /// and skipping any URLs already queued or processed by this worker.
    pub async fn enqueue_deduped(
        &self,
        raw_urls: &[&str],
    ) -> Result<Vec<QueuedDownload>, DownloadError> {
        if self.config.offline_strict {
            return Err(DownloadError::OfflineStrict);
        }
        if !self.config.consent_accepted {
            return Err(DownloadError::ConsentRequired);
        }

        // Validate all URLs before mutating `seen_ids` so a validation failure
        // leaves worker deduplication state untouched.
        let mut parsed = Vec::with_capacity(raw_urls.len());
        for &raw in raw_urls {
            let video_id = extract_yt_video_id(raw)?;
            parsed.push((raw, video_id));
        }

        let mut seen = self.seen_ids.lock().await;
        let mut accepted = Vec::new();
        for (raw, video_id) in parsed {
            if seen.insert(video_id.clone()) {
                accepted.push(QueuedDownload {
                    url: raw.to_string(),
                    video_id,
                });
            }
        }
        Ok(accepted)
    }

    /// Runs `jobs` concurrently (capped at `max_concurrency`, max 3) using `executor`
    /// with exponential backoff retries on transient failures.
    pub async fn process_all<E: DownloadExecutor>(
        &self,
        jobs: Vec<QueuedDownload>,
        executor: Arc<E>,
    ) -> Vec<DownloadJobResult> {
        if self.config.offline_strict || !self.config.consent_accepted {
            let reason = if self.config.offline_strict {
                DownloadError::OfflineStrict.to_string()
            } else {
                DownloadError::ConsentRequired.to_string()
            };
            let mut seen = self.seen_ids.lock().await;
            return jobs
                .into_iter()
                .map(|job| {
                    seen.remove(&job.video_id);
                    DownloadJobResult {
                        video_id: job.video_id,
                        url: job.url,
                        attempts: 0,
                        succeeded: false,
                        error: Some(reason.clone()),
                    }
                })
                .collect();
        }

        let semaphore = Arc::new(Semaphore::new(self.config.max_concurrency));
        let mut set = JoinSet::new();

        for job in jobs {
            if let Err(err) = validate_youtube_url(&job.url) {
                self.seen_ids.lock().await.remove(&job.video_id);
                set.spawn(async move {
                    DownloadJobResult {
                        video_id: job.video_id,
                        url: job.url,
                        attempts: 0,
                        succeeded: false,
                        error: Some(err.to_string()),
                    }
                });
                continue;
            }

            let sem = Arc::clone(&semaphore);
            let exec = Arc::clone(&executor);
            let paused = Arc::clone(&self.paused);
            let cancelled = Arc::clone(&self.cancelled);
            let notify = Arc::clone(&self.state_notify);
            let seen_ids = Arc::clone(&self.seen_ids);
            let cfg = self.config;

            set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    seen_ids.lock().await.remove(&job.video_id);
                    return DownloadJobResult {
                        video_id: job.video_id,
                        url: job.url,
                        attempts: 0,
                        succeeded: false,
                        error: Some("semaphore closed".to_string()),
                    };
                };

                let mut attempts = 0u32;
                let max_attempts = cfg.max_retries.saturating_add(1);
                let mut last_err = None;

                while attempts < max_attempts {
                    while paused.load(Ordering::Acquire) && !cancelled.load(Ordering::Acquire) {
                        tokio::select! {
                            () = notify.notified() => {}
                            () = tokio::time::sleep(Duration::from_millis(50)) => {}
                        }
                    }
                    if cancelled.load(Ordering::Acquire) {
                        // Allow cancelled jobs to be re-enqueued after `reset_cancel()`.
                        seen_ids.lock().await.remove(&job.video_id);
                        return DownloadJobResult {
                            video_id: job.video_id,
                            url: job.url,
                            attempts,
                            succeeded: false,
                            error: Some(DownloadError::Cancelled.to_string()),
                        };
                    }

                    attempts += 1;
                    match exec.execute(&job).await {
                        Ok(()) => {
                            return DownloadJobResult {
                                video_id: job.video_id,
                                url: job.url,
                                attempts,
                                succeeded: true,
                                error: None,
                            };
                        }
                        Err(err) => {
                            last_err = Some(err.to_string());
                            if cancelled.load(Ordering::Acquire) {
                                seen_ids.lock().await.remove(&job.video_id);
                                return DownloadJobResult {
                                    video_id: job.video_id,
                                    url: job.url,
                                    attempts,
                                    succeeded: false,
                                    error: Some(DownloadError::Cancelled.to_string()),
                                };
                            }
                            if attempts < max_attempts {
                                let delay = retry_delay_ms(
                                    attempts - 1,
                                    cfg.backoff_base_ms,
                                    cfg.backoff_max_ms,
                                );
                                tokio::select! {
                                    () = notify.notified() => {}
                                    () = tokio::time::sleep(Duration::from_millis(delay)) => {}
                                }
                            }
                        }
                    }
                }

                // Allow failed jobs to be re-enqueued later on retry.
                seen_ids.lock().await.remove(&job.video_id);

                DownloadJobResult {
                    video_id: job.video_id,
                    url: job.url,
                    attempts,
                    succeeded: false,
                    error: last_err,
                }
            });
        }

        let mut results = Vec::new();
        while let Some(res) = set.join_next().await {
            if let Ok(item) = res {
                results.push(item);
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    struct MockExecutor {
        active: AtomicUsize,
        peak: AtomicUsize,
        fail_once_id: Option<String>,
        failed_once: AtomicBool,
    }

    impl DownloadExecutor for MockExecutor {
        fn execute<'a>(
            &'a self,
            job: &'a QueuedDownload,
        ) -> Pin<Box<dyn Future<Output = Result<(), DownloadError>> + Send + 'a>> {
            Box::pin(async move {
                let cur = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(15)).await;
                self.active.fetch_sub(1, Ordering::SeqCst);

                if self.fail_once_id.as_deref() == Some(job.video_id.as_str())
                    && !self.failed_once.swap(true, Ordering::SeqCst)
                {
                    return Err(DownloadError::ProcessFailed {
                        code: Some(1),
                        stderr: "transient error".to_string(),
                    });
                }
                Ok(())
            })
        }
    }

    struct ToggleFailExecutor {
        should_fail: AtomicBool,
    }

    impl DownloadExecutor for ToggleFailExecutor {
        fn execute<'a>(
            &'a self,
            _job: &'a QueuedDownload,
        ) -> Pin<Box<dyn Future<Output = Result<(), DownloadError>> + Send + 'a>> {
            Box::pin(async move {
                if self.should_fail.load(Ordering::Acquire) {
                    Err(DownloadError::ProcessFailed {
                        code: Some(1),
                        stderr: "failing".to_string(),
                    })
                } else {
                    Ok(())
                }
            })
        }
    }

    #[test]
    fn extracts_video_ids_and_applies_playlist_jitter() {
        assert_eq!(
            extract_yt_video_id("https://music.youtube.com/watch?v=abc123").unwrap(),
            "abc123"
        );
        assert_eq!(
            extract_yt_video_id("https://youtu.be/xyz789").unwrap(),
            "xyz789"
        );
        assert_eq!(jitter_delay_ms(50, 42), 0);
        let j = jitter_delay_ms(51, 42);
        assert!((300..1_500).contains(&j));
    }

    #[tokio::test]
    async fn queue_config_default_is_fail_closed() {
        let default_cfg = QueueConfig::default();
        assert!(!default_cfg.consent_accepted);
        assert!(default_cfg.offline_strict);
        assert_eq!(default_cfg.max_concurrency, MAX_CONCURRENT_DOWNLOADS);

        let offline_worker = DownloadQueueWorker::new(default_cfg);
        let err = offline_worker
            .enqueue_deduped(&["https://music.youtube.com/watch?v=vid1"])
            .await
            .unwrap_err();
        assert!(matches!(err, DownloadError::OfflineStrict));

        let unconsented_worker = DownloadQueueWorker::new(QueueConfig {
            offline_strict: false,
            ..default_cfg
        });
        let err = unconsented_worker
            .enqueue_deduped(&["https://music.youtube.com/watch?v=vid1"])
            .await
            .unwrap_err();
        assert!(matches!(err, DownloadError::ConsentRequired));
    }

    #[tokio::test]
    async fn deduplicates_caps_concurrency_at_three_and_retries() {
        let cfg = QueueConfig {
            max_concurrency: 10, // must clamp to MAX_CONCURRENT_DOWNLOADS (3)
            max_retries: 2,
            backoff_base_ms: 5,
            backoff_max_ms: 20,
            offline_strict: false,
            consent_accepted: true,
        };
        let worker = DownloadQueueWorker::new(cfg);
        let urls = [
            "https://music.youtube.com/watch?v=vid1",
            "https://youtu.be/vid1", // duplicate video ID
            "https://music.youtube.com/watch?v=vid2",
            "https://music.youtube.com/watch?v=vid3",
            "https://music.youtube.com/watch?v=vid4",
            "https://music.youtube.com/watch?v=vid5",
        ];

        let jobs = worker.enqueue_deduped(&urls).await.unwrap();
        assert_eq!(jobs.len(), 5);

        let exec = Arc::new(MockExecutor {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            fail_once_id: Some("vid2".to_string()),
            failed_once: AtomicBool::new(false),
        });

        let results = worker.process_all(jobs, Arc::clone(&exec)).await;
        assert_eq!(results.len(), 5);
        assert!(results.iter().all(|r| r.succeeded));
        assert!(exec.peak.load(Ordering::SeqCst) <= MAX_CONCURRENT_DOWNLOADS);
        let vid2 = results.iter().find(|r| r.video_id == "vid2").unwrap();
        assert_eq!(vid2.attempts, 2);
    }

    #[tokio::test]
    async fn cancel_reset_cancel_and_reenqueue_lifecycle() {
        let cfg = QueueConfig {
            max_concurrency: 2,
            max_retries: 1,
            backoff_base_ms: 5,
            backoff_max_ms: 10,
            offline_strict: false,
            consent_accepted: true,
        };
        let worker = DownloadQueueWorker::new(cfg);
        let urls = [
            "https://music.youtube.com/watch?v=cancel1",
            "https://music.youtube.com/watch?v=cancel2",
        ];

        let jobs = worker.enqueue_deduped(&urls).await.unwrap();
        assert_eq!(jobs.len(), 2);

        worker.pause();
        assert!(worker.is_paused());
        worker.cancel();

        let exec = Arc::new(ToggleFailExecutor {
            should_fail: AtomicBool::new(false),
        });

        let cancelled_results = worker.process_all(jobs, Arc::clone(&exec)).await;
        assert_eq!(cancelled_results.len(), 2);
        assert!(cancelled_results.iter().all(|r| !r.succeeded));
        assert!(cancelled_results
            .iter()
            .all(|r| r.error.as_deref() == Some("download was cancelled")));

        // Reset cancellation & unpause, then verify the same IDs can be re-enqueued.
        worker.reset_cancel();
        worker.resume();
        assert!(!worker.is_paused());

        let retried_jobs = worker.enqueue_deduped(&urls).await.unwrap();
        assert_eq!(retried_jobs.len(), 2);

        let ok_results = worker.process_all(retried_jobs, Arc::clone(&exec)).await;
        assert_eq!(ok_results.len(), 2);
        assert!(ok_results.iter().all(|r| r.succeeded && r.error.is_none()));

        // Once succeeded, those IDs remain deduplicated.
        let dupes = worker.enqueue_deduped(&urls).await.unwrap();
        assert!(dupes.is_empty());
    }

    #[tokio::test]
    async fn failed_video_id_is_removed_from_seen_ids_for_clean_retry() {
        let cfg = QueueConfig {
            max_concurrency: 1,
            max_retries: 1,
            backoff_base_ms: 1,
            backoff_max_ms: 5,
            offline_strict: false,
            consent_accepted: true,
        };
        let worker = DownloadQueueWorker::new(cfg);
        let urls = ["https://music.youtube.com/watch?v=retryable1"];

        let jobs = worker.enqueue_deduped(&urls).await.unwrap();
        assert_eq!(jobs.len(), 1);

        let exec = Arc::new(ToggleFailExecutor {
            should_fail: AtomicBool::new(true),
        });
        let failed = worker.process_all(jobs, Arc::clone(&exec)).await;
        assert_eq!(failed.len(), 1);
        assert!(!failed[0].succeeded);
        assert_eq!(failed[0].attempts, 2);

        // Because the job exhausted retries and failed, `seen_ids` must allow re-enqueue.
        exec.should_fail.store(false, Ordering::Release);
        let retry_jobs = worker.enqueue_deduped(&urls).await.unwrap();
        assert_eq!(retry_jobs.len(), 1);

        let succeeded = worker.process_all(retry_jobs, Arc::clone(&exec)).await;
        assert_eq!(succeeded.len(), 1);
        assert!(succeeded[0].succeeded);

        // After success, re-enqueuing the same video ID is deduplicated.
        assert!(worker.enqueue_deduped(&urls).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn enqueue_deduped_validation_error_does_not_pollute_seen_ids() {
        let cfg = QueueConfig {
            offline_strict: false,
            consent_accepted: true,
            ..QueueConfig::default()
        };
        let worker = DownloadQueueWorker::new(cfg);

        let err = worker
            .enqueue_deduped(&[
                "https://music.youtube.com/watch?v=clean1",
                "http://evil.com/watch?v=bad",
            ])
            .await;
        assert!(err.is_err());

        let jobs = worker
            .enqueue_deduped(&["https://music.youtube.com/watch?v=clean1"])
            .await
            .unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].video_id, "clean1");
    }

    #[tokio::test]
    async fn process_all_blocks_offline_strict_unconsented_and_disallowed_urls() {
        let exec = Arc::new(ToggleFailExecutor {
            should_fail: AtomicBool::new(false),
        });
        let job = QueuedDownload {
            url: "http://evil.com/watch?v=bad".to_string(),
            video_id: "bad".to_string(),
        };

        let offline_worker = DownloadQueueWorker::new(QueueConfig::default());
        let res = offline_worker
            .process_all(vec![job.clone()], Arc::clone(&exec))
            .await;
        assert_eq!(res.len(), 1);
        assert!(!res[0].succeeded);
        assert_eq!(res[0].attempts, 0);

        let permissive_worker = DownloadQueueWorker::new(QueueConfig {
            offline_strict: false,
            consent_accepted: true,
            ..QueueConfig::default()
        });
        let res = permissive_worker.process_all(vec![job], exec).await;
        assert_eq!(res.len(), 1);
        assert!(!res[0].succeeded);
        assert_eq!(res[0].attempts, 0);

        assert!(extract_yt_video_id("https://youtu.be/..").is_err());
        assert!(extract_yt_video_id("https://music.youtube.com/watch?v=../../evil").is_err());
    }
}
