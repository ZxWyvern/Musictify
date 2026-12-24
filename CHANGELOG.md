# Changelog

All notable changes to Rustune are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

---

## [0.2.1] - 2026-12-24

### Added

- **Listening DNA & Multi-Chart Analytics (`rustune-stats` & `rustune-ui`):**
  - Added `compute_listening_analytics` (`crates/stats/src/analytics.rs`) with 14-day daily listening trends, week-over-week & today-vs-7d-avg percentage comparisons, completion vs quick-skip rates, library exploration coverage, time-of-day blocks, top artists, library codec mix, and personalized listener personas.
  - Added five crisp vector SVG chart generators (`crates/ui/src/charts.rs`): 14-day area/line trend, stacked valid-plays-vs-quick-skips bars, 24h polar listening clock, period horizon comparison, and engagement/codec donut charts.
  - Upgraded the *Listening* dashboard (`views_stats.rs`) and `960×780` SVG **Recap Card** (`recap.rs`) with persona spotlight badges, 5 KPI tiles, embedded charts, and responsive stacking on compact windows.

### Performance & Memory Optimization

- **Zero Idle CPU Spin:** Gated `window::frames()` in `rustune-gui` so redraws stop spinning at VSync when idle.
- **Cached Stats, Icons & Sidebar Counts:** Added `StatsCacheSnapshot` (cleared when leaving the *Listening* tab and keyed by stable `target_hex()`), cached static `OnceLock<svg::Handle>` icon handles in `crates/ui/src/icons.rs`, in-memory `library_tracks_by_id` + precomputed artist/genre counts to remove per-frame SQLite queries, paginated `load_all_tracks` (>500 tracks), and bounded `ambient_color_cache`, `import_log`, `failed_lyrics_track_ids`, queue, and search lists.

### Security & Reliability Hardening

- **Core, Audio & Stats:** Added UTF-8 char/word boundaries in `core/normalizer.rs`; guarded `0 Hz` / `0`-sample / channel bounds / `seek_ms` overflow / non-finite PCM sanitization in `audio/decoder.rs`, `dsp.rs`, `output.rs`, and `player.rs`; aligned timestamp handling in `stats/summary.rs`; capped shuffle separation & avoided redundant `String` clones in `stats`.
- **Storage, Downloader, Sync & Platform:** Hardened `.musicbak` staging (`Uuid` + `create_new` + `Drop` cleanup, `PRAGMA integrity_check`, Windows WAL handle rollback fix), `.m3u8` / scanner / reconcile path & symlink validation, `downloader` allowlist/port-443/device-name/template escaping & atomic sidecar staging, Netscape cookie filtering, and `Debug` redaction on `InMemorySecretStore` / `YtMusicSync`.
- **UI, Updater & Installer:** Centralized bounded HTTPS `curl` & symlink/reparse checks (`crates/ui/src/net.rs`), enforced cross-platform Zip-Slip & Windows drive-prefix checks in `updater.rs`, hardened install/uninstall protected targets, moved session cookies to private `data_dir` `EphemeralCookieFile` (`0o600` on Unix + zero-and-delete `Drop`), bounded PNG decoding against decompression bombs, and documented `# Safety` / `#[deny(unsafe_op_in_unsafe_fn)]` in `window_blur.rs`.

---

## [0.2.0] - 2026-12-23

### Added

- **Phase 2 (Downloader & Deduplication Wiring):**
  - SQLite schema migration v4 (`0004_add_yt_video_id.sql`) adding `tracks.yt_video_id` with a partial unique index for `F-14` track deduplication.
  - Persistent `download_queue` repository CRUD in `rustune-library` and `lofty` tag writing (`F-15`).
  - Wired `F-13` persistent download queue, `F-14` `yt_video_id` deduplication, `F-15` metadata/cover tagging, `F-16` manual import fallback & clear error reporting, and `F-19` large-playlist (>50 tracks) rate-limit jitter into `rustune-gui`.
- **Phase 3 (Curation, Portable Exchange & Media Controls):**
  - Artist and genre drill-down views in `rustune-gui` (`F-21`, `F-22`).
  - Bulk tag editor UI in `rustune-gui` (`F-23`).
  - GUI controls for `.m3u8` playlist export/import (`F-07`) and `.musicbak` portable backup/restore.
  - Focused-window keyboard media key bindings (`MediaPlayPause`, `MediaTrackNext`, `MediaTrackPrevious`).
- **Phase 4 (Experimental Sync & Local Charts):**
  - `rustune-sync` experimental YouTube Music cookie authentication stored in the OS Keyring (`music.youtube.com` and `.youtube.com` domains only) with GUI cookie management and playlist sync action (`F-17`, `F-18`).
  - Top Artists and Top Tracks charts in the `rustune-gui` *Listening* dashboard.
- **Phase 5 Additions (Telemetry, Visuals & Polish):**
  - Listening Clock (24h UTC activity histogram), Current/Longest Daily Streak analytics (`rustune-stats`), and exportable XML-escaped SVG **Recap Card** (`rustune_ui::recap`) on the *Listening* dashboard.
  - Live audio path & lock-free ring buffer underrun telemetry card in the *Listening* view (`snap.underruns`).
  - Real translucent glass window (`transparent: true` + Windows Acrylic `SetWindowCompositionAttribute` backdrop + Win11 rounded corners), `64×64` cover-art dominant ambient color extraction with WCAG contrast-safe scrims, and automatic (`< 45 FPS` over 5s) Performance Mode trigger alongside the manual override.
  - Flexible frameless window resizing (`420×320` min size, edge/corner `drag_resize` handles, responsive sidebars/player bar) and stationary left-anchored top search bar (`SEARCH_BAR_FIXED_WIDTH`).
  - ReplayGain track loudness normalization (`F-09`) wired end-to-end: `lofty` `REPLAYGAIN_TRACK_GAIN` / `REPLAYGAIN_TRACK_PEAK` tag lookup (`rustune-library`), true-peak headroom scaling (`rustune-audio`), and persistent `rustune-gui` toggle with immediate live playback updates.
  - Multi-API lyrics fallback waterfall (**LRCLIB** → **NetEase Cloud Music** → **Karalyr** → **Lyrics.ovh**) with YouTube/yt-dlp title cleanup, per-track `Lyrics` / `No lyrics` / `Fetching...` / `Failed to fetch` badges, and per-row lyrics download buttons in Playlists, Search, Artists, and Genres.
- **Audio & Library Robustness (Audit P1/P2):**
  - Decomposed monolithic `gui.rs` (5,358 lines) into 18 cohesive submodules under `crates/ui/src/gui/`.
  - Added automated workspace architecture & security boundary tests in `crates/ui/tests/architecture.rs`.
  - Speaker-layout-aware multichannel-to-stereo downmix and audio stress/shutdown tests in `rustune-audio`.
  - Bounded `yt-dlp` subprocess output (`MAX_SUBPROCESS_OUTPUT_BYTES = 2 MiB`/stream), queue `seen_ids` retry cleanup, bounded scanner batching (`SCANNER_BATCH_SIZE = 250`), streaming SHA-256 `content_hash`, and `v1`–`v4` migration compatibility tests.
- **Release Integrity (Audit P3):**
  - Added GitHub artifact build provenance attestations (`actions/attest-build-provenance@v2`) in `.github/workflows/release.yml` alongside `SHA256SUMS.txt`.
  - Clarified release artifact labels between the Windows x64 Desktop GUI + CLI portable ZIP and the Linux x64 CLI-only tarball.

### Security & Hardening (Audit P0/P1/P2)

- **Real OS Keyring Adapter (Fail-Closed):** Replaced stubbed keyring behavior with `SystemKeyringStore` backed by `keyring` v3 (`windows-native` Credential Manager, `linux-native` kernel `keyutils`, `apple-native` Keychain). Refuses plaintext fallback with `CoreError::KeyringUnavailable`.
- **`.musicbak` Backup Hardening:** Enforced strict manifest filename validation (rejecting `..`, path separators, unexpected filenames, and symlinks), `contains_credentials == false` verification, `VACUUM INTO` WAL-consistent snapshots, and atomic staging restore with migration pre-validation.
- **Downloader Timeout & Fail-Closed Defaults:** Added a 300-second `yt-dlp` subprocess timeout (`DEFAULT_YTDLP_TIMEOUT`) with `kill_on_drop(true)` and verified `QueueConfig::default()` starts fail-closed (`offline_strict: true`, `consent_accepted: false`).
- **Mandatory CI Security Gates:** Made `cargo deny check` and `cargo audit` blocking gates on PRs and pushes in `.github/workflows/ci.yml`.
- **Cross-Platform CI Fixes:** Switched Linux keyring backend to `linux-native` (`keyutils`, removing headless `dbus-secret-service` dependency), gated Windows-only process imports, and fixed OS-native absolute path tests.

### Verification Status & Upcoming Items

- **Verified in CI (`windows-latest` & `ubuntu-latest`):** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (default features), `cargo deny check`, and `cargo audit`.
- **Built in Release Workflow:** Windows x64 GUI + CLI (`--features "gui,hardware-audio"`) and Linux x64 CLI (`rustune`).
- **Upcoming / Deferred (post-`0.2.0`):** `F-02` Gapless playback, OS-native SMTC/MPRIS & system tray icon, Linux desktop GUI packaging, and full 15,000-track / 8-hour hardware reference machine KPI & `<= 250 MB` active RAM benchmark (`docs/benchmarks.md`; dev debug GUI measured at `118.91 MB` Task Manager Private Working Set).

---

## [0.1.7] - 2026-12-23

- Resolved tracks against persistent AppData `downloads_dir` with filename fallback for deleted legacy portable folders.
- Migrated stale `rustune-*/downloads` settings to the persistent OS user data directory (`%APPDATA%\Rustune` on Windows).

## [0.1.6] - 2026-12-23

- Added SHA-256 verified in-app self-updater (`SHA256SUMS.txt` verification + `.bak` rollback).
- Added first-run user-scoped install wizard (`%LOCALAPPDATA%\Programs\Rustune`), Start Menu/Desktop shortcuts, and Windows Add/Remove Programs + CLI uninstaller (`rustune uninstall`).
- Added synced lyrics (`LRCLIB` + local `.lrc` + SQLite `track_lyrics` migration v3).

## [0.1.0] - [0.1.5]

- Initial 8-crate Cargo workspace foundation (`rustune-core`, `rustune-audio`, `rustune-library`, `rustune-downloader`, `rustune-sync`, `rustune-stats`, `rustune-platform`, `rustune-ui`).
- `iced 0.14` 3-panel glassmorphism GUI (`rustune-gui`) with theme hot-reload, playlists, queue drag-and-drop, and YouTube import via `yt-dlp` sidecar.
- `symphonia 0.6` + `cpal 0.18` isolated `PlaybackThread`, lock-free `ringbuf`, 4-point Hermite resampler, and SQLite WAL + FTS5 library with `.m3u8` and `.musicbak` CLI support.
