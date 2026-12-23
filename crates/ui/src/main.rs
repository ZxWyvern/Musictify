//! `musictify` — MVP CLI wired across the 8-crate Musictify workspace.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use musictify_audio::{split_pcm_ring, AudioEngine, PlaybackState};
use musictify_core::model::AppConfig;
use musictify_downloader::{sanitize_filename, validate_youtube_url};
use musictify_library::{scan_directory, LibraryDb, SUPPORTED_EXTENSIONS};
use musictify_platform::{NoopMediaController, SystemKeyringStore};
use musictify_stats::{compute_summary, smart_shuffle, top_tracks, SmartShuffleConfig};
use musictify_sync::EXPERIMENTAL_COOKIE_AUTH_WARNING;
use musictify_ui::{
    contrast_ratio, needs_dark_scrim, GLASS_BG, GLASS_BORDER, MIN_CONTRAST_RATIO,
    PERFORMANCE_FPS_THRESHOLD, PERFORMANCE_WINDOW_SECS,
};

#[derive(Debug, Parser)]
#[command(
    name = "musictify",
    version,
    about = "Local-first, offline-strict desktop music player (MVP CLI)"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Checks workspace/runtime status, glassmorphism/WCAG defaults, and security guardrails.
    Doctor,
    /// Scans a local music folder in parallel into SQLite WAL + FTS5 without copying files.
    Scan {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        db: PathBuf,
    },
    /// Runs an instant FTS5 prefix search over the indexed library.
    Search {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Prints listening time summaries and top tracks from play history.
    Stats {
        #[arg(long)]
        db: PathBuf,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Runs deterministic Smart Shuffle over the library.
    Shuffle {
        #[arg(long)]
        db: PathBuf,
        #[arg(long, default_value_t = 3)]
        min_sep: usize,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Validates a YouTube Music URL and prints a sanitized filename preview.
    ValidateUrl { url: String },
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn format_duration_ms(ms: u64) -> String {
    let total_secs = ms / 1_000;
    let hours = total_secs / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m {secs:02}s")
    } else {
        format!("{mins}m {secs:02}s")
    }
}

fn cmd_doctor() -> Result<()> {
    let cfg = AppConfig::default();
    let engine = AudioEngine::new();
    let (_, _, ring_metrics) = split_pcm_ring(64);
    let _media = NoopMediaController::new();
    let keyring = SystemKeyringStore::default();
    let base_contrast = contrast_ratio("#FFFFFF", "#121218").unwrap_or(0.0);

    println!("Musictify Doctor");
    println!("================");
    println!("Version:              {}", env!("CARGO_PKG_VERSION"));
    println!(
        "Offline Strict mode:  {}",
        if cfg.offline_strict {
            "enabled (default)"
        } else {
            "disabled"
        }
    );
    println!(
        "Audio engine:         headless-ready (state={:?}, tokio=none)",
        engine.state()
    );
    debug_assert_eq!(engine.state(), PlaybackState::Stopped);
    println!(
        "PCM ring buffer:      lock-free SPSC ready (underruns={})",
        ring_metrics.underruns()
    );
    println!("Supported formats:    {}", SUPPORTED_EXTENSIONS.join(", "));
    println!("Glass background:     {GLASS_BG}");
    println!("Glass border:         {GLASS_BORDER}");
    println!(
        "WCAG AA contrast:     {base_contrast:.2}:1 on #121218 (min={MIN_CONTRAST_RATIO:.1}:1, bright scrim #FFFFFF={})",
        needs_dark_scrim("#FFFFFF")
    );
    println!(
        "Performance Mode:     auto-enable below {PERFORMANCE_FPS_THRESHOLD:.0} FPS over {PERFORMANCE_WINDOW_SECS}s"
    );
    println!(
        "OS Keyring policy:    fail-closed, no plaintext fallback (service={})",
        keyring.service_name()
    );
    println!("Downloader policy:    strict HTTPS YouTube allowlist, argv-only (no shell)");
    println!("YT Music sync note:   {EXPERIMENTAL_COOKIE_AUTH_WARNING}");
    Ok(())
}

fn cmd_scan(root: &Path, db_path: &Path) -> Result<()> {
    let db = LibraryDb::open(db_path)
        .with_context(|| format!("failed to open database {}", db_path.display()))?;
    let summary = scan_directory(&db, root)
        .with_context(|| format!("failed to scan directory {}", root.display()))?;
    println!(
        "Scan complete: discovered={}, indexed={}, skipped={}",
        summary.discovered, summary.indexed, summary.skipped
    );
    Ok(())
}

fn cmd_search(db_path: &Path, query: &str, limit: usize) -> Result<()> {
    let db = LibraryDb::open(db_path)
        .with_context(|| format!("failed to open database {}", db_path.display()))?;
    let results = db.search_tracks(query, limit)?;
    if results.is_empty() {
        println!("No tracks matched '{query}'.");
        return Ok(());
    }
    println!("Found {} track(s):", results.len());
    for (idx, track) in results.iter().enumerate() {
        println!(
            "{:>2}. {} — {} [{}] ({})",
            idx + 1,
            track.artist,
            track.title,
            track.format,
            track.file_path
        );
    }
    Ok(())
}

fn cmd_stats(db_path: &Path, limit: usize) -> Result<()> {
    let db = LibraryDb::open(db_path)
        .with_context(|| format!("failed to open database {}", db_path.display()))?;
    let events = db.list_play_events(100_000)?;
    let summary = compute_summary(&events, now_epoch_ms());
    println!("Listening Statistics");
    println!("--------------------");
    println!(
        "Today:     {} ({} plays)",
        format_duration_ms(summary.today.listened_ms),
        summary.today.play_count
    );
    println!(
        "Last 7d:   {} ({} plays)",
        format_duration_ms(summary.last_7d.listened_ms),
        summary.last_7d.play_count
    );
    println!(
        "Last 30d:  {} ({} plays)",
        format_duration_ms(summary.last_30d.listened_ms),
        summary.last_30d.play_count
    );
    println!(
        "Last year: {} ({} plays)",
        format_duration_ms(summary.last_year.listened_ms),
        summary.last_year.play_count
    );
    println!(
        "All time:  {} ({} plays)",
        format_duration_ms(summary.all_time.listened_ms),
        summary.all_time.play_count
    );

    let top = top_tracks(&events, limit);
    if !top.is_empty() {
        println!("\nTop Tracks:");
        for (idx, entry) in top.iter().enumerate() {
            println!(
                "{:>2}. {} — {} ({} plays, {})",
                idx + 1,
                entry.artist,
                entry.track_id,
                entry.play_count,
                format_duration_ms(entry.total_listened_ms)
            );
        }
    }
    Ok(())
}

fn cmd_shuffle(db_path: &Path, min_sep: usize, seed: u64) -> Result<()> {
    let db = LibraryDb::open(db_path)
        .with_context(|| format!("failed to open database {}", db_path.display()))?;
    let tracks = db.list_tracks(0, 100_000)?;
    let events = db.list_play_events(100_000)?;
    let config = SmartShuffleConfig {
        min_artist_separation: min_sep,
        ..SmartShuffleConfig::default()
    };
    let ordered = smart_shuffle(&tracks, &events, now_epoch_ms(), seed, config);
    if ordered.is_empty() {
        println!("Library is empty.");
        return Ok(());
    }
    println!(
        "Smart Shuffle ({} tracks, min_sep={min_sep}, seed={seed}):",
        ordered.len()
    );
    for (idx, track) in ordered.iter().enumerate() {
        println!("{:>2}. {} — {}", idx + 1, track.artist, track.title);
    }
    Ok(())
}

fn cmd_validate_url(raw_url: &str) -> Result<()> {
    let parsed =
        validate_youtube_url(raw_url).with_context(|| format!("rejected URL: {raw_url}"))?;
    let preview_name = parsed
        .query_pairs()
        .find(|(k, _)| k == "v")
        .map(|(_, v)| format!("YouTube - {v}.opus"))
        .unwrap_or_else(|| "YouTube Track.opus".to_string());
    let sanitized = sanitize_filename(&preview_name);
    println!("VALID: {parsed}");
    println!("Sanitized filename preview: {sanitized}");
    Ok(())
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Doctor => cmd_doctor(),
        Commands::Scan { root, db } => cmd_scan(&root, &db),
        Commands::Search { db, query, limit } => cmd_search(&db, &query, limit),
        Commands::Stats { db, limit } => cmd_stats(&db, limit),
        Commands::Shuffle { db, min_sep, seed } => cmd_shuffle(&db, min_sep, seed),
        Commands::ValidateUrl { url } => cmd_validate_url(&url),
    }
}
