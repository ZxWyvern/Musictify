# PRD: Offline-First Music Player (Rust + Glassmorphism)

**Version:** 2.1 (Open-Source Release) · **Author:** `@Drays` · **Date:** Dec 21, 2026
**Target Platform:** Windows 11 (Linux follows after `v1.0`) · **Language:** Rust
**Project License:** MIT ([`LICENSE`](../../LICENSE) — Copyright © 2026 ZxWyvern / Schreina / Pandu)

> Structured English conversion of the original Indonesian PRD v2.1. All feature IDs (`F-01`–`F-28`), risk IDs (`R-01`–`R-11`), metrics, and thresholds are preserved verbatim.

---

## 1. Product Summary

This project is an offline-first, Spotify-style desktop music player with glassmorphism aesthetics, written in Rust. Users play, organize, and analyze their local music collection without an internet connection, and when online can import and download tracks from YouTube Music into local storage.

### 1.1 Vision & Core Values

- **Full ownership:** Tracks live in local storage with metadata and cover art, free of buffering and ads.
- **Native performance:** Low-latency audio and a lightweight UI compared to Electron-based apps.
- **Modern experience:** Familiar Spotify-like layout with glass layers tinted by the active album cover.
- **Safe and portable:** Credentials in the OS Keyring, zero telemetry, library easily moved across folders and operating systems.
- **Open:** Public source code, community contributions welcome, no project-owned accounts or servers.

### 1.2 Goals & Non-Goals

| Goals | Non-Goals |
| --- | --- |
| Fast, stable local player for daily use | Streaming service or online music catalog |
| Reliable YouTube / YT Music downloader queue via `yt-dlp` | Redistribution, file sharing, or public servers |
| Auto-curation (artist, genre, Smart Shuffle) and local stats | Social features, user accounts, or project cloud sync |
| Portable library with safe backup and migration | Mobile apps (out of scope until `v1.0`) |
| Portable core architecture ready for other platforms | Linux and macOS support before `v1.0` |

### 1.3 Target Users

- **Offline music collectors:** Thousands of local files who want a tidy library and instant search.
- **YT Music users wanting a personal archive:** Copy playlists to local storage for offline listening.
- **Windows users on modest hardware:** Lightweight player with reasonable RAM usage and media key support.
- **Rust contributors:** Developers looking for a real-world project spanning audio, SQLite, and Rust UI.

### 1.4 Product Principles

1. **Offline first:** All core features work without network access.
2. **User owns the data:** Open formats (`SQLite`, `.m3u8`, `JSON`) and zero telemetry.
3. **Uninterrupted audio:** The audio thread is isolated from network, database, and UI.
4. **Honest targets:** Every performance number has a measured target and pass threshold, never guesses.
5. **Small, useful releases:** Every version is useful on its own.

---

## 2. Licensing, Legal Position, and Open-Source Policy

The project is released as open-source and does not bundle legally risky components. Users are responsible for complying with terms of service and copyright laws in their jurisdiction.

### 2.1 Licensing

- **Code license:** Originally listed as an open question (`GPL-3.0` vs `MIT/Apache-2.0`); **resolved as MIT License** in [`LICENSE`](../../LICENSE).
- All dependencies are audited with `cargo-deny` for license compatibility (e.g. `symphonia` MPL-2.0, `lofty` MIT/Apache-2.0, `yt-dlp` Unlicense invoked as a separate process).
- UI assets (icons, fonts) use open licenses only and are recorded in [`THIRD_PARTY.md`](../../THIRD_PARTY.md).

### 2.2 Legal Position & Fair Use

- Downloading from YouTube may violate its Terms of Service and copyright laws in some jurisdictions. The `README.md` carries a clear disclaimer stating the feature is intended for personal archiving of content the user has the right to download.
- The project does not promote itself as a way to obtain free music and includes no redistribution features.
- The downloader feature remains disabled until the user accepts a first-run consent dialog.
- The project never bundles `yt-dlp` in the repository or installer. The binary is downloaded from official releases on first use after consent.
- **Offline Strict mode** disables all network features.

### 2.3 Project Governance Files

| File | Purpose |
| --- | --- |
| `README.md` | Description, screenshots, installation, legal disclaimer |
| `CONTRIBUTING.md` | How to build, code style (`rustfmt`, `clippy`), PR workflow |
| `CODE_OF_CONDUCT.md` | Community behavior guidelines |
| `SECURITY.md` | Private vulnerability reporting |
| `THIRD_PARTY.md` | Dependency and license inventory |
| `docs/ARCHITECTURE.md` | Architecture overview for new contributors |

Issues are labeled `good first issue`, `help wanted`, and `needs-design` from the start. Major architectural decisions are recorded as short ADRs under `docs/adr/`. Releases use semantic versioning with a changelog per tag.

---

## 3. Technical Architecture & Stack

The core is separated from the UI in a Cargo workspace. Pure Rust subsystems (audio, tagging, database) are isolated from pragmatic components (YouTube downloader), since YouTube encryption and signatures change frequently.

### 3.1 Technology Stack

| Layer | Technology | Rationale |
| --- | --- | --- |
| Async runtime | `tokio` | Non-blocking disk I/O, network, download queue |
| Audio decoding | `symphonia` | Pure Rust; Opus, MP3, FLAC, AAC/M4A, Ogg Vorbis; no `ffmpeg` |
| Audio output | `cpal` (or `rodio`) + `ringbuf` | Real-time callback and lock-free ring buffer |
| Metadata | `lofty` | Read/write ID3, Vorbis Comments, MP4 atoms, album art |
| Database | SQLite via `rusqlite` or `sqlx` + FTS5 | Track index, playlists, play history, instant search |
| Credentials | `keyring` | Windows Credential Manager; Secret Service on Linux later |
| UI | Iced (GPU via `wgpu`) | See §3.3 |
| Window effects | `window-vibrancy` (required) | Mica (primary) or Acrylic from Windows 11 compositor |
| Downloader | `yt-dlp` sidecar via `tokio::process::Command` | Most resilient to YouTube changes; Pure Rust module is experimental fallback only |
| Scanner | `rayon` + `lofty` | Parallel folder scanning |
| Ambient color | `image` + quantization | Dominant color extraction from `64x64` thumbnail |

`ffmpeg` is not required; it is optional only if a user requests forced cross-codec conversion.

### 3.2 Cargo Workspace Structure

| Crate | Responsibility |
| --- | --- |
| `core` | Domain models, traits, config, shared error types |
| `audio` | Decoder, output, ring buffer, gapless, seek, ReplayGain |
| `library` | SQLite access, migrations, FTS5, scanner, metadata normalizer |
| `downloader` | `yt-dlp` sidecar manager, queue, URL validator, filename sanitizer |
| `sync` | YT Music account auth, incremental playlist sync |
| `stats` | Play event recording, stats aggregation, Smart Shuffle |
| `platform` | Media keys (SMTC), tray, keyring (Credential Manager) |
| `ui` | Desktop application and view components |

**Dependency rule:** `ui` may call all crates, but `core`, `audio`, and `library` must never depend on `ui`, keeping them portable across platforms.

### 3.3 UI Decision: Iced with Mica

The decision is not finalized until the Phase 0 spike measures Iced with Mica on Windows 11. Iced is the primary toolkit; Dioxus (WebView2) is the fallback only.

| Criterion | Dioxus Desktop (WebView) | Iced (Native GPU) |
| --- | --- | --- |
| Glassmorphism | CSS `backdrop-filter`, mature in WebView2 | Mica/Acrylic via `window-vibrancy`; semi-transparent in-app panels |
| Cold start | Bottlenecked by WebView init (~0.8–1.5 s) | Faster (est. `< 500 ms`) |
| RAM | WebView adds 100–150 MB | Smaller footprint |
| Dev velocity | High, CSS styling | Slower, smaller widget ecosystem |
| Contributors | Easy (HTML/CSS) | Requires toolkit familiarity |

**Fallback trigger:** If Mica or Iced widgets (virtualized lists, drag-and-drop) block Phase 1 for more than a few weeks, switch to Dioxus with higher RAM/cold-start budgets and revise §8 pass thresholds. Slint is excluded because its license requires additional review.

### 3.4 Thread Model

- **Real-time audio thread:** `cpal` callback and `symphonia` decoder, completely isolated from `tokio`.
- **Communication:** Lock-free ring buffer and lightweight command channel (`play`, `pause`, `seek`, `volume`).
- **`tokio` runtime:** Network, downloads, database queries, and sync; never touches the audio path.
- **Background workers:** Low-priority parallel folder scanning and dominant color extraction.

---

## 4. Feature Specifications

Priorities: **P0** mandatory for phase release · **P1** important but may slip · **P2** value-add, deferrable or community-friendly.

### 4.1 Local Player & Library (Phase 1 & 3)

| ID | Feature | Acceptance Criteria | Priority |
| --- | --- | --- | --- |
| `F-01` | Audio playback | Play Opus, MP3, FLAC, AAC/M4A, Ogg; play, pause, seek, next, previous, volume | P0 |
| `F-02` | Gapless playback | No audible gap between tracks on gapless albums | P1 |
| `F-03` | Queue manager | Play Next and Add to Queue; queue can be reordered | P0 |
| `F-04` | Repeat | Off, All, One modes | P0 |
| `F-05` | Local folder scanner | Parallel scan of `.mp3 .flac .opus .m4a .ogg` without copying; rescan processes only new/changed files | P0 |
| `F-06` | Custom playlists | Create, rename, add/remove tracks, drag-and-drop reorder, custom cover | P0 |
| `F-07` | Export/import `m3u8` | Playlists export and import as `.m3u8` | P1 |
| `F-08` | Instant search | Prefix search across title, artist, album, genre via FTS5 | P0 |
| `F-09` | ReplayGain | Volume normalization from tags or analysis; toggleable | P2 |

### 4.2 YouTube Music Importer & Downloader (Phase 2 & 4)

| ID | Feature | Acceptance Criteria | Priority |
| --- | --- | --- | --- |
| `F-10` | User consent | Consent dialog and disclaimer shown before enabling downloader | P0 |
| `F-11` | `yt-dlp` sidecar manager | Download official release binary on first run, verify SHA-256, verified auto-update | P0 |
| `F-12` | Download via link | Paste track, album, or playlist URL; tracks enter queue | P0 |
| `F-13` | Download queue | 3 parallel streams, pause/resume, exponential backoff retry, persists across restarts | P0 |
| `F-14` | Deduplication | Tracked by `yt_video_id`; existing tracks link to playlist without re-downloading | P0 |
| `F-15` | Original format | Best audio stream without re-encoding (Opus/WebM or AAC/M4A); metadata/cover written via `lofty` | P0 |
| `F-16` | Error handling | Clear messages if `yt-dlp` fails or is blocked; retry later and manual file import options | P0 |
| `F-17` | YT Music login | Read-only session cookie import stored in keyring; marked experimental | P1 |
| `F-18` | Playlist sync | List account playlists (incl. Liked Songs), Sync All or selected, incremental sync | P1 |
| `F-19` | Random jitter | Small random delay between downloads on playlists > 50 tracks to avoid HTTP 429 | P1 |

Innertube OAuth is frequently blocked and unreliable; cookie import is the primary auth path with clear warnings about account restriction risks.

### 4.3 Auto-Curation & Smart Shuffle (Phase 3)

| ID | Feature | Acceptance Criteria | Priority |
| --- | --- | --- | --- |
| `F-20` | Metadata normalizer | Strip ` - Topic` suffix; split collaborations (`feat.`, `ft.`, comma, `&`) into `track_artists` | P0 |
| `F-21` | Auto-organize artist | Per-artist page with all tracks including collaborations, no file duplication | P0 |
| `F-22` | Auto-organize genre | Virtual genre collections from local tags | P1 |
| `F-23` | Bulk tag editor | Edit artist, album, genre across many tracks and write back to tags | P1 |
| `F-24` | Artist separation | Minimum gap of N tracks (default 3) before repeating an artist | P0 |
| `F-25` | Recency penalty | Lower weight for tracks played within the last 24 hours | P1 |
| `F-26` | Skip-aware weighting | Frequently skipped tracks (`< 30 s`) lose weight; completed tracks gain slightly | P1 |
| `F-27` | Smooth Flow | Optional toggle boosting tracks of similar genre | P2 |
| `F-28` | Genre enrichment | Optional online lookup via MusicBrainz / Last.fm | P2 |

### 4.4 Listening Statistics (Phase 4)

- **Event recording:** A play counts as valid if listened for `>= 30 s` or `> 50%` of track duration. Stored locally in `play_history`.
- **Time summaries (P0):** Total listening time for Today, Last 7 Days, This Month, This Year, and All Time.
- **Top charts (P1):** Top Artists, Tracks, Albums, and Genres by play count and total duration.
- **Listening patterns (P2):** Listening Clock (most active hours) and Daily Listening Streak.
- **Recap Card (P2):** Exportable monthly/yearly visual summary image.

### 4.5 System Integration (Phase 3 & 5)

- Keyboard media keys: SMTC on Windows (P1); MPRIS with Linux port.
- Minimize to system tray (P1).
- `.musicbak` backup bundle export/import (P1), detailed in §6.

---

## 5. UI/UX Design & Glassmorphism

### 5.1 Three-Panel Layout

| Area | Contents |
| --- | --- |
| Left Sidebar | Home, Search, Stats, Download Manager, Auto-Organized (By Artist, By Genre), Custom Playlists |
| Main Stage | Playlist/artist header with large cover, track table (Title, Artist, Album, Genre, Duration, Offline Status), or Stats Dashboard |
| Now Playing Bar | Thumbnail & track info, center controls (play, next, prev, seekbar, repeat, Smart Shuffle toggle), volume, Queue button |

### 5.2 Aesthetic Guidelines

- **Dynamic ambient background:** Dominant color extracted once per track in a background worker (`64x64` thumbnail), stored in `dominant_color_hex`, rendered as a subtle gradient.
- **Glass layers:** Sidebar and bars use `rgba(18, 18, 24, 0.65)` over Windows 11 Mica/Acrylic. Cards and interactive elements use `1px solid rgba(255, 255, 255, 0.10)`.
- **Window-level blur:** Blur comes from the OS compositor window backdrop, never from per-panel blur passes. Track table rows use solid semi-transparent fills.

### 5.3 Accessibility & Performance

- Minimum text contrast **4.5:1 (WCAG AA)**, including over bright album art (dark scrim applied when needed).
- **Performance Mode / Reduce Blur** disables Mica/Acrylic for solid backgrounds (auto-enabled if Windows Transparency effects are off, or if average FPS `< 45` for `5 s`).
- Full keyboard navigation: visible focus, play/pause, seek, volume, and search shortcuts.
- Honors system `reduce motion` preference by stopping ambient animations.
- Accessible screen-reader labels on playback controls and track rows.

### 5.4 Special States

- **Empty library:** Welcome screen with two choices: scan a local folder or paste a link.
- **Offline / Offline Strict mode:** Network features disabled with clear explanation.
- **Failed download:** Shown in Download Manager with human-readable error and retry button.
- **Missing file:** Track flagged and user prompted to relink Root Music Folder.

---

## 6. Database, Migrations, and Portability

### 6.1 Schema

| Table | Key Columns | Purpose |
| --- | --- | --- |
| `tracks` | `id`, `yt_video_id` (UNIQUE nullable), `title`, `artist_raw`, `album`, `genre`, `duration_ms`, `file_path` (relative), `cover_path` (relative), `dominant_color_hex`, `added_at` | Audio file catalog, ambient color, deduplication |
| `track_artists` | `track_id`, `artist_name` | Many-to-many collaboration relation |
| `playlists` | `id`, `name`, `description`, `cover_path`, `source_type` (`custom`/`yt_sync`/`auto`), `yt_playlist_id`, `last_synced_at` | Custom and synced playlists |
| `playlist_tracks` | `playlist_id`, `track_id`, `position`, `added_at` | Ordered playlist tracks |
| `play_history` | `id`, `track_id`, `played_at`, `listened_ms`, `completed`, `skipped` | Stats and Smart Shuffle weighting |
| `download_queue` | `id`, `yt_url`, `yt_video_id`, `target_playlist_id`, `status`, `progress_pct`, `retry_count` | Persistent download queue |
| `schema_meta` | `version`, `applied_at` | Schema version tracking |
| `tracks_fts` | Virtual FTS5 table over title, artist, album, genre | Instant prefix search |

### 6.2 Database Rules

- `PRAGMA journal_mode = WAL`, `PRAGMA synchronous = NORMAL`, `PRAGMA cache_size = -16000`.
- Composite index on `play_history(track_id, played_at)`; indexes on `tracks(yt_video_id)` and `playlist_tracks(playlist_id, position)`.
- Track list queries are always paginated; 15,000 tracks are never loaded at once.
- Physical filenames use `yt_video_id` or hash, never track titles.

### 6.3 Migrations

- Versioned SQL migrations embedded in the binary (e.g. `0001_init.sql`).
- On startup detecting a new version, copy `library.db` to `library.db.bak.<version>` before migrating.
- Run each migration inside a single transaction; on failure, restore backup and report error.
- Every migration is tested in CI against sample databases from prior versions.

### 6.4 Portability & Relocation

- `file_path` and `cover_path` store paths **relative** to the Root Music Folder (e.g. `tracks/abc123.opus`).
- Moving folders or PCs: re-point Root Music Folder in settings; playlists, shuffle weights, and history stay intact with zero rescan or re-download.
- `.musicbak` bundle exports `library.db` and config without audio files. Playlists also export to `.m3u8` and `.json`.
- Bundle import validates schema version and runs migrations if needed.

### 6.5 Onboarding & Import

- Local folder scanner indexes existing folders in place without copying files.
- Playlist importer reads `.m3u8` or CSV, matching local files or enqueueing downloads.

---

## 7. Security & Privacy

### 7.1 Credentials & YT Music Session

- **Zero plaintext secrets:** Tokens and session cookies are forbidden in JSON, TOML, or SQLite tables.
- **OS Keyring:** Stored via `keyring` (Windows Credential Manager; Linux Secret Service later).
- **No keyring fallback:** If Credential Manager is unavailable, refuse to persist the session and ask the user to re-import when needed.
- **Strict cookie scoping:** Retain only `music.youtube.com` and `.youtube.com` domains; drop all other cookies from memory immediately.
- Credentials never appear in logs, error reports, or process command-line arguments.

### 7.2 `yt-dlp` Sidecar & Process Execution

| Threat | Control |
| --- | --- |
| Fake/corrupted binary | Download only from official GitHub Releases over HTTPS; verify SHA-256 against `SHA2-256SUMS`; retain previous binary for rollback |
| Command injection | Invoke via `tokio::process::Command` with separate `.arg(...)`; never `sh -c` or `cmd /C` |
| Malicious URL | Validate `https://` scheme and allowlisted official YouTube / YT Music hosts before invoking |
| Path traversal | Physical filenames use `yt_video_id`; sanitize `..`, `/`, `\`, control chars, Windows reserved names (`CON`, `NUL`, `COM1`, etc.), and length |
| Runaway process | Per-download timeout, max file size, kill child processes on app exit |

### 7.3 Local Privacy

- Zero telemetry.
- **Offline Strict mode** cuts all outbound requests including genre enrichment and `yt-dlp` update checks.
- Optional MusicBrainz/Last.fm genre lookup sends only title and artist with no user identifiers.
- `.musicbak` bundles never contain credentials.

### 7.4 Supply Chain & Reporting

- `cargo audit` and `cargo deny check` run in CI on every PR.
- Dependencies locked via `Cargo.lock` and reviewed manually.
- Private vulnerability reporting via [`SECURITY.md`](../../SECURITY.md).

---

## 8. Performance & Memory Budget

### 8.1 Key Performance Indicators

| Metric | Target | Pass Threshold | Test Condition |
| --- | --- | --- | --- |
| Cold start to interactive UI | `< 500 ms` | `< 1 s` | SSD, 15,000 tracks; shell renders first |
| Play start / seek latency | `< 50 ms` | `< 150 ms` | Local Opus/FLAC; WebM/Opus seek tested specially |
| Instant search | `< 20 ms` | `< 50 ms` | FTS5 prefix search on 15,000 tracks |
| UI frame rate | `60 FPS` stable | `>= 45 FPS` | Scrolling 5,000-track playlist with glassmorphism |
| CPU during playback | `< 2%` | `< 5%` | Opus/MP3 playback with no downloads |
| Audio stutter | **`0`** | **`0`** | 3 parallel downloads while recording play history |

Audio stutter is the only zero-tolerance metric.

### 8.2 RAM Budget (15,000-Track Library)

| Subsystem | Target | Pass Threshold | Control |
| --- | --- | --- | --- |
| UI runtime & compositor | `70–100 MB` | `120 MB` | Single window, virtual scrolling, bounded `wgpu` atlas |
| Cover art cache | `25–35 MB` | `35 MB` | Two WebP sizes (`128x128`, `512x512`); 30 MB LRU |
| Audio engine & ring buffer | `10–20 MB` | `20 MB` | Streaming decode; 2–4 s buffer + next-track pre-buffer |
| SQLite & query cache | `10–20 MB` | `20 MB` | 16 MB cache, paginated queries |
| Downloader & `tokio` | `15–25 MB` | `25 MB` | Max 3 active streams, stream directly to disk |
| **Total active** | **`130–200 MB`** | **`250 MB`** | **Measured across ALL child processes** |
| Idle in tray | `< 45 MB` | `< 60 MB` | Rendering stopped while minimized |

### 8.3 Core Optimizations & Measurement

- Lock-free audio thread isolation, SQLite WAL + batched play history, virtualized list rows (overscan 25–40), window-level compositor blur, render pause on minimize, progressive shell loading.
- Automated CI benchmarks for search latency and scan time; manual Windows 11 measurements (discrete GPU + integrated GPU) logged in [`docs/benchmarks.md`](../benchmarks.md).

---

## 9. Testing Strategy & CI/CD

- **Layers:** Unit (`cargo test`, `proptest`), Integration (migrations, scanner, mocked `yt-dlp`), Audio (decode/seek/gapless/stutter), Security (command injection, path traversal, failed SHA-256), Performance (`criterion` + scripts), UI (component checks + release screenshots).
- **CI Pipeline:** `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, `cargo audit`, `cargo deny check`, migration tests, Windows 11 release builds (SmartScreen note in `README.md`), tagged releases with changelog & SHA-256 checksums.
- **Release criteria:** Green Windows 11 tests, §8 pass thresholds met, zero open P0 bugs, changelog and migration notes written.

---

## 10. Risks & Mitigations

| ID | Risk | Impact | Likelihood | Mitigation |
| --- | --- | --- | --- | --- |
| `R-01` | YouTube changes signature/cipher breaking downloads | High | High | Verified `yt-dlp` auto-update; clear errors; manual import fallback |
| `R-02` | YT Music auth (OAuth/cookie) blocked or restricts account | High | Medium | Cookie path marked experimental with risk warning; toggleable |
| `R-03` | Rate-limiting / IP throttling (HTTP 429) | Medium | Medium | Max 3–4 streams, random jitter > 50 tracks, exponential backoff |
| `R-04` | Iced cold start / RAM exceeds target | High | High | Phase 0 spike, two-tier targets, progressive loading, Dioxus fallback |
| `R-05` | Acrylic jank on window drag or weak GPU | Medium | High | Automatic Performance Mode; prefer Mica over Acrylic |
| `R-06` | `symphonia` WebM/Opus seek inaccuracy | Medium | Medium | Dedicated Phase 0 test; custom seek index or lightweight remux |
| `R-07` | SmartScreen / AV flags binary or `yt-dlp` | Medium | High | Release checksums, README note, future code signing, false-positive reports |
| `R-08` | Legal claim / DMCA takedown | High | Medium | Never bundle `yt-dlp`; disclaimer; user consent; no redistribution |
| `R-09` | Loss of momentum / contributors | High | Medium | Small useful MVP, contributor docs, `good first issue`, regular releases |
| `R-10` | DB corruption / data loss on migration | High | Low | Auto backup, single transaction, CI migration tests, `.musicbak` |
| `R-11` | Inconsistent YouTube metadata | Low | High | Normalizer, bulk tag editor, optional enrichment |

---

## 11. Roadmap

Estimated 12–14 months part-time (10–15 hr/week) or 7–10 months full-time. See [`docs/ROADMAP.md`](../ROADMAP.md) for full details.

- **Phase 0:** Spike only (Iced + Mica, KPI baselines, audio prototype)
- **Phase 1:** `F-01`..`F-06`, `F-08` (+ `F-02` if time permits)
- **Phase 2:** `F-10`..`F-16`, `F-19`
- **Phase 3:** `F-07`, `F-20`..`F-26`, backup bundle, media keys, tray
- **Phase 4:** `F-17`, `F-18`, play history, time summaries, top charts
- **Phase 5:** `F-09`, listening patterns, Recap Card, ambient color, Performance Mode, RAM audit

Deferred: `F-27`, `F-28`, Linux/macOS ports, experimental Pure Rust downloader.

---

## 12. Success Metrics, Community & Open Questions

- **Useful:** Maintainer uses `v0.1` daily; 15,000-track library stays within §8 limits.
- **Reliable:** Zero audio stutter and zero data loss across CI migration tests.
- **Contributable:** New developer builds and tests in one command following `CONTRIBUTING.md`.
- **Sustainable:** At least one tagged release per phase; `good first issue` backlog maintained.
- **Resilient:** `yt-dlp` auto-update restores downloads without requiring an app release.

### Open Questions

| Question | Options | Decided At |
| --- | --- | --- |
| Project license | GPL-3.0 or MIT/Apache-2.0 | **Resolved: MIT** (`LICENSE`) |
| UI toolkit | Iced (primary), Dioxus (fallback) | End of Phase 0 |
| Audio output crate | Direct `cpal` or `rodio` | Phase 0 |
| Database crate | `rusqlite` or `sqlx` | Phase 0 |
| WebM/Opus seek strategy | Direct `symphonia`, custom index, or remux | Phase 0 |
| Windows distribution | MSIX/MSI, portable ZIP, or both | Before `v0.1` |
| UI languages | Indonesian + English from start or later | Before `v0.1` |

### Glossary

- **Sidecar:** External program (`yt-dlp`) run as a separate process.
- **FTS5:** SQLite full-text search module.
- **WAL:** Write-Ahead Logging, SQLite mode permitting concurrent reads and writes.
- **MPRIS / SMTC:** Media key interfaces on Linux and Windows.
- **ReplayGain:** Loudness normalization standard across tracks.
- **Local scrobble:** Recording a valid play into `play_history` without sending it to external services.
- **Glassmorphism:** Translucent layered UI style with window backdrop blur and thin borders.
