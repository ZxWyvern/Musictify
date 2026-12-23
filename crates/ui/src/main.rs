//! `rustune` — MVP CLI wired across the 8-crate Rustune workspace.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use rustune_audio::{split_pcm_ring, AudioEngine, PlaybackState};
use rustune_core::model::{AppConfig, Playlist, PlaylistSource};
use rustune_downloader::{sanitize_filename, validate_youtube_url};
use rustune_library::{
    export_m3u8, export_musicbak, import_musicbak, match_m3u8_to_library, parse_m3u8,
    scan_directory, LibraryDb, SUPPORTED_EXTENSIONS,
};
use rustune_platform::{NoopMediaController, SystemKeyringStore};
use rustune_stats::{
    compute_patterns, compute_summary, smart_shuffle, top_tracks, SmartShuffleConfig,
};
use rustune_sync::EXPERIMENTAL_COOKIE_AUTH_WARNING;
use rustune_ui::{
    contrast_ratio, installer, needs_dark_scrim, paths, updater, GLASS_BG, GLASS_BORDER,
    MIN_CONTRAST_RATIO, PERFORMANCE_FPS_THRESHOLD, PERFORMANCE_WINDOW_SECS,
};

#[derive(Debug, Parser)]
#[command(
    name = "rustune",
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
    /// Exports a playlist by ID or name to a portable UTF-8 `.m3u8` file.
    ExportM3u8 {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        playlist: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Imports a `.m3u8` playlist file and matches entries against the local library.
    ImportM3u8 {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        name: String,
    },
    /// Exports a portable `.musicbak` backup bundle (library DB + non-secret config).
    Backup {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Restores a portable `.musicbak` backup bundle into a target database path.
    Restore {
        #[arg(long)]
        bundle: PathBuf,
        #[arg(long)]
        db: PathBuf,
    },
    /// Checks GitHub Releases for a newer Rustune version (requires --online).
    CheckUpdate {
        #[arg(long, default_value_t = false)]
        online: bool,
    },
    /// Uninstalls Rustune shortcuts, Windows registry entry, and installed binaries.
    Uninstall {
        #[arg(long, default_value_t = false)]
        remove_data: bool,
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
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

    println!("Rustune Doctor");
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
    let now_ms = now_epoch_ms();
    let summary = compute_summary(&events, now_ms);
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

    let patterns = compute_patterns(&events, now_ms);
    println!("\nListening Clock:");
    match patterns.peak_hour_utc {
        Some(hour) => println!(
            "Peak hour: {:02}:00 UTC ({} plays)",
            hour, patterns.hourly_plays[hour]
        ),
        None => println!("Peak hour: no valid scrobbles yet"),
    }
    println!("\nDaily Streak:");
    println!(
        "Current:   {} day(s) | Longest: {} day(s)",
        patterns.current_streak_days, patterns.longest_streak_days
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

fn cmd_export_m3u8(db_path: &Path, playlist_query: &str, out_path: &Path) -> Result<()> {
    let db = LibraryDb::open(db_path)
        .with_context(|| format!("failed to open database {}", db_path.display()))?;
    let playlists = db.list_playlists()?;
    let playlist = playlists
        .iter()
        .find(|p| p.id == playlist_query)
        .or_else(|| {
            playlists
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(playlist_query))
        });

    let Some(pl) = playlist else {
        bail!("playlist not found: '{playlist_query}'");
    };

    let all_tracks = db.list_tracks(0, 100_000)?;
    let by_id: HashMap<&str, _> = all_tracks.iter().map(|t| (t.id.as_str(), t)).collect();
    let ordered_tracks: Vec<_> = pl
        .track_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied().cloned())
        .collect();

    let content = export_m3u8(&pl.name, &ordered_tracks);
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create output directory {}", parent.display())
            })?;
        }
    }
    fs::write(out_path, content)
        .with_context(|| format!("failed to write playlist to {}", out_path.display()))?;
    println!(
        "Exported playlist '{}' ({} track(s)) to {}",
        pl.name,
        ordered_tracks.len(),
        out_path.display()
    );
    Ok(())
}

fn cmd_import_m3u8(db_path: &Path, file_path: &Path, name: &str) -> Result<()> {
    let db = LibraryDb::open(db_path)
        .with_context(|| format!("failed to open database {}", db_path.display()))?;
    let content = fs::read_to_string(file_path)
        .with_context(|| format!("failed to read playlist file {}", file_path.display()))?;
    let entries = parse_m3u8(&content);
    let library_tracks = db.list_tracks(0, 100_000)?;
    let report = match_m3u8_to_library(&entries, &library_tracks);

    let now_ms = now_epoch_ms();
    let playlist = Playlist {
        id: format!("pl-{now_ms}"),
        name: name.to_string(),
        description: Some(format!("Imported from {}", file_path.display())),
        source: PlaylistSource::Local,
        track_ids: report.matched_track_ids.clone(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    };
    db.create_playlist(&playlist)?;

    println!(
        "Imported playlist '{}' (id={}): matched={}, unmatched={}",
        playlist.name,
        playlist.id,
        report.matched_track_ids.len(),
        report.unmatched_entries.len()
    );
    Ok(())
}

fn cmd_backup(db_path: &Path, out_path: &Path) -> Result<()> {
    let db = LibraryDb::open(db_path)
        .with_context(|| format!("failed to open database {}", db_path.display()))?;
    let manifest = export_musicbak(&db, out_path, &AppConfig::default())
        .with_context(|| format!("failed to export backup to {}", out_path.display()))?;
    println!(
        "Backup created: schema_version={}, format_version={}, path={}",
        manifest.schema_version,
        manifest.format_version,
        out_path.display()
    );
    Ok(())
}

fn cmd_restore(bundle_path: &Path, db_path: &Path) -> Result<()> {
    let (manifest, _config, restored_path) = import_musicbak(bundle_path, db_path)
        .with_context(|| format!("failed to restore backup from {}", bundle_path.display()))?;
    println!(
        "Backup restored: schema_version={}, path={}",
        manifest.schema_version,
        restored_path.display()
    );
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
        Commands::ExportM3u8 { db, playlist, out } => cmd_export_m3u8(&db, &playlist, &out),
        Commands::ImportM3u8 { db, file, name } => cmd_import_m3u8(&db, &file, &name),
        Commands::Backup { db, out } => cmd_backup(&db, &out),
        Commands::Restore { bundle, db } => cmd_restore(&bundle, &db),
        Commands::CheckUpdate { online } => cmd_check_update(online),
        Commands::Uninstall { remove_data, yes } => cmd_uninstall(remove_data, yes),
    }
}

fn cmd_uninstall(remove_data: bool, yes: bool) -> Result<()> {
    let install_dir = installer::default_user_install_dir();
    let data_dir = paths::default_data_dir();
    if !yes {
        println!(
            "About to uninstall Rustune from {} (user data in {} will be {}).",
            install_dir.display(),
            data_dir.display(),
            if remove_data { "REMOVED" } else { "kept" }
        );
        println!("Re-run with --yes to confirm.");
        return Ok(());
    }

    let report = installer::uninstall_rustune(&installer::UninstallOptions {
        install_dir,
        data_dir,
        remove_user_data: remove_data,
    })
    .map_err(|err| anyhow::anyhow!(err))?;

    println!(
        "Rustune uninstalled (shortcuts removed: {}, user data removed: {}, cleanup scheduled: {}).",
        report.removed_shortcuts, report.removed_user_data, report.scheduled_self_cleanup
    );
    Ok(())
}

fn cmd_check_update(online: bool) -> Result<()> {
    let offline_strict = !online;
    match updater::check_for_app_update(offline_strict) {
        Ok(Some(info)) => {
            println!(
                "WARNING: Update required! Rustune v{} is available (you are on v{}). Download: {}",
                info.latest_version, info.current_version, info.release_url
            );
        }
        Ok(None) => {
            println!("Rustune v{} is up to date.", updater::CURRENT_APP_VERSION);
        }
        Err(msg) => {
            println!("{msg}");
        }
    }
    Ok(())
}
