---
name: musictify-master
description: Master guide for developing, reviewing, testing, and maintaining Musictify — the offline-first Rust music player with glassmorphism UI, isolated real-time audio engine, SQLite WAL/FTS5 library, yt-dlp sidecar downloader, and OS Keyring security. Use whenever working inside the Musictify repository.
---

# Musictify Master Skill

Musictify is an **offline-first, native Rust music player** (MIT License) targeting Windows 11 first (Linux post-v1.0) with a Spotify-like three-panel layout, OS-level glassmorphism (Mica/Acrylic), zero telemetry, and an optional YouTube Music downloader/importer powered by a verified `yt-dlp` sidecar.

## Canonical References

Always consult these repository documents before making architectural, schema, or workflow changes:
- `CONTEXT.md` — high-signal project overview, invariants, open decisions, and quick-start commands
- `docs/ARCHITECTURE.md` — 8-crate layout, thread model, SQLite schema, portability (`.musicbak`, relative paths)
- `docs/WORKFLOW.md` — branching/PR rules, Phase gates, ADR process, CI gates, releases, yt-dlp updates, community triage
- `docs/ROADMAP.md` — Phase 0–5 plan, feature IDs `F-01`..`F-28`, and deferred items
- `docs/benchmarks.md` — measured KPI and RAM tracking against PRD §8 targets vs pass thresholds
- `docs/adr/` — Architecture Decision Records (`0001-workspace-architecture.md`, `0002-database-rusqlite-fts5.md`, `0003-ui-iced-with-mica.md`, `0004-downloader-ytdlp-sidecar.md`)

---

## 1. Architecture & Dependency Invariants

The Cargo workspace contains **8 crates** (edition `2021`, resolver `"2"`, MIT license):

| Crate | Path | Responsibility |
|-------|------|----------------|
| `musictify-core` | `crates/core` | Domain models (`Track`, `Playlist`, `PlayEvent`, `DownloadItem`, `AppConfig`, `UiThemeConfig`), traits (`LibraryStore`, `AudioPlayer`, `SecretStore`, `MediaController`), metadata normalizer (`F-20`), shared errors |
| `musictify-audio` | `crates/audio` | Real-time playback abstractions, lock-free SPSC ring buffer (`ringbuf`), queue manager (`Play Next`, `Add to Queue`, reorder, `RepeatMode`), format detection, gapless/seek/ReplayGain |
| `musictify-library` | `crates/library` | SQLite (`rusqlite` + bundled FTS5), WAL mode, versioned transactional migrations with backup, paginated queries, parallel `walkdir` + `rayon` scanner |
| `musictify-downloader` | `crates/downloader` | `yt-dlp` sidecar argument builder/runner, strict URL allowlist, filename sanitization, SHA-256 verification, exponential backoff |
| `musictify-sync` | `crates/sync` | Strict YouTube cookie domain filtering and experimental session management via `SecretStore` |
| `musictify-stats` | `crates/stats` | Scrobble validity rules, play-time summaries, top charts, deterministic Smart Shuffle (`F-24`, `F-25`, `F-26`) |
| `musictify-platform` | `crates/platform` | OS Keyring adapter (Windows Credential Manager / Linux Secret Service stub), media keys (SMTC/MPRIS hooks), tray state |
| `musictify-ui` | `crates/ui` | Desktop UI shell / MVP CLI (`musictify`), glassmorphism/WCAG AA theme tokens, `PerformanceMonitor` |

**Hard dependency rules (enforced in review and CI):**
- `musictify-ui` may depend on any workspace crate.
- `musictify-core`, `musictify-audio`, and `musictify-library` **MUST NEVER** depend on `musictify-ui`.
- `musictify-core` **MUST NEVER** depend on `tokio`, `rusqlite`, `cpal`, or any platform/network crate.
- `musictify-audio` **MUST NEVER** depend on `tokio`.
- Keep changes minimal and scoped to the owning crate(s).

---

## 2. Rust Workspace Commands

Run from the repository root (`/home/antigravity/ZxWyvern/Musictify` or your local clone):

```bash
# Formatting (must pass before PR)
cargo fmt --check

# Lint with warnings denied
cargo clippy --workspace --all-targets -- -D warnings

# Run all unit & integration tests
cargo test --workspace

# Supply-chain & license audit (matches deny.toml)
cargo deny check
cargo audit

# MVP CLI smoke commands
cargo run -p musictify-ui --bin musictify -- doctor
cargo run -p musictify-ui --bin musictify -- validate-url "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
cargo run -p musictify-ui --bin musictify -- scan --root <MUSIC_DIR> --db library.db
cargo run -p musictify-ui --bin musictify -- search --db library.db --query "<PREFIX>" --limit 20
cargo run -p musictify-ui --bin musictify -- stats --db library.db
cargo run -p musictify-ui --bin musictify -- shuffle --db library.db --min-sep 3 --seed 42
```

Environment setup for fresh VMs/collaborators is declared in `.agents/environment.json`.

---

## 3. Audio Thread Isolation Rules

Stutter tolerance is **0** — even while downloading 3 tracks in parallel and batch-writing play history.

- **No `tokio` on the audio path.** `cpal` callbacks and `symphonia` decoding run completely outside the async runtime.
- **Lock-free communication.** Transfer PCM samples via lock-free SPSC ring buffer (`ringbuf::HeapRb<f32>`) and control signals via lightweight command channels (`Play`, `Pause`, `SeekMs`, `SetVolume`, `Stop`).
- **Zero allocation / zero I/O in callback.** Never lock a mutex, query SQLite, touch disk, log heavily, or hit the network from the real-time audio callback.
- **Track underruns.** Increment an atomic/lock-free underrun counter so stutter regressions are measurable in tests and benchmarks.
- **Headless safety.** Keep tests and `musictify-audio` usable without physical soundcard hardware / ALSA headers.

---

## 4. SQLite WAL, FTS5 & Migration Safety Rules

The library lives in a single portable SQLite database with these invariants:

- **Required PRAGMAs on open:**
  - `PRAGMA journal_mode = WAL;`
  - `PRAGMA synchronous = NORMAL;`
  - `PRAGMA cache_size = -16000;` (~16 MB)
  - `PRAGMA foreign_keys = ON;`
- **Schema tables:** `tracks`, `track_artists`, `playlists`, `playlist_tracks`, `play_history`, `download_queue`, `schema_meta`, and `tracks_fts` (FTS5 virtual table on title, artist, album, genre).
- **Indexes:** composite index on `play_history(track_id, played_at)`, plus indexes on `tracks(yt_video_id)` and `playlist_tracks(playlist_id, position)`.
- **Pagination:** always paginate track listings (`offset`, `limit`); never load 15,000 tracks into memory at once.
- **Portability:** store `file_path` and `cover_path` as **relative paths** against the Root Music Folder (e.g. `tracks/abc123.opus`). Backup bundles (`.musicbak`) exclude audio files and credentials.
- **Safe migrations:**
  1. Migrations are numbered and embedded (e.g. `0001_init.sql`).
  2. Before applying a new schema version on startup, copy `library.db` to `library.db.bak.<version>`.
  3. Execute the migration inside a **single transaction**.
  4. On failure, restore from the backup and surface a clear error.
  5. Test every new migration in CI against a fixture database from the previous version.
- **Batching:** batch play-history writes and use incremental folder scanning (skip unchanged files, never copy user audio files).

---

## 5. `yt-dlp` Sidecar & Keyring Security Checklist

Zero telemetry. Zero plaintext secrets. No shell interpolation.

- [ ] **No shell execution:** NEVER use `sh -c` or `cmd /C`. Always invoke `tokio::process::Command::new(binary).args(&args)`.
- [ ] **Strict URL validation:** allow only `https://` URLs with hosts in `music.youtube.com`, `youtube.com`, `www.youtube.com`, `m.youtube.com`, `youtu.be`. Reject `http://`, `file://`, unknown hosts, and shell metacharacters.
- [ ] **Path traversal protection:** name downloaded files by `yt_video_id` or hash, not raw track title. Sanitize `..`, `/`, `\`, control characters, illegal Windows chars, and reserved Windows names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`); cap filename length (120 chars).
- [ ] **Sidecar supply chain:** NEVER bundle `yt-dlp` in the git repo or installer. Download only from official GitHub Releases over HTTPS after user consent dialog, verify SHA-256 against official `SHA2-256SUMS` before replacing the old binary, and keep the previous binary for rollback.
- [ ] **Process containment:** enforce per-download timeout, file-size limits, and clean child-process termination when the app exits.
- [ ] **OS Keyring only:** store session cookies/tokens exclusively through `SecretStore` (Windows Credential Manager; Secret Service on Linux later). If the keyring is unavailable, **refuse to save** (`CoreError::KeyringUnavailable`) — never fall back to plaintext JSON/TOML/SQLite.
- [ ] **Strict cookie scoping:** retain ONLY cookies for `music.youtube.com` and `.youtube.com`; drop all other domains from memory immediately. Never log cookies or pass them visibly in process args.
- [ ] **Offline Strict Mode:** when enabled, block all outbound network requests (downloads, sync, genre enrichment, `yt-dlp` update checks).
- [ ] **Legal posture:** require first-use consent/disclaimer before enabling downloader features; no redistribution features; mark cookie-based YT Music auth as experimental with account-risk warning.

---

## 6. Glassmorphism, Mica, WCAG AA & Performance Mode

Follow a familiar three-panel layout (Left Sidebar, Main Stage, Now Playing Bar):

- **Design tokens:**
  - Glass surface background: `rgba(18, 18, 24, 0.65)`
  - Card/interactive border: `1px solid rgba(255, 255, 255, 0.10)`
- **OS-level blur only:** use Windows 11 Mica (preferred) or Acrylic via `window-vibrancy`. Do NOT blur individual inner panels; track table rows use semi-transparent solid fills.
- **Ambient backdrop:** extract dominant color once per track in a low-priority background worker from a `64x64` thumbnail and cache in `dominant_color_hex`.
- **WCAG AA contrast (`>= 4.5:1`):** check text contrast over bright album covers and apply a dark scrim layer whenever needed.
- **Performance Mode / Reduce Blur:**
  - Disables Mica/Acrylic and uses solid backgrounds.
  - Respects OS Transparency effects setting and Reduce Motion preference.
  - Auto-enables when rolling average FPS drops below **45 FPS for 5 consecutive seconds**.
- **Accessibility & idle:** full keyboard navigation with visible focus rings, screen-reader labels on playback controls and track rows, virtualized scrolling (overscan 25–40 rows), and suspend GPU rendering when minimized to tray.

---

## 7. KPI & RAM Budget Checks (15,000-track Library)

Measure and record in `docs/benchmarks.md` before every release. **Always include child `yt-dlp` processes in RAM measurements.**

| Metric | Target | Pass Threshold |
|--------|--------|----------------|
| Cold start to interactive UI | `< 500 ms` | `< 1 s` |
| Track start / seek latency | `< 50 ms` | `< 150 ms` |
| FTS5 prefix search (15k tracks) | `< 20 ms` | `< 50 ms` |
| UI frame rate (5k scroll + glass) | `60 FPS` | `>= 45 FPS` |
| CPU during playback (no download) | `< 2%` | `< 5%` |
| Audio stutter (3 parallel downloads) | `0` | `0` (zero tolerance) |
| Total active RAM (incl. sidecar) | `130–200 MB` | `<= 250 MB` |
| Idle RAM (minimized to tray) | `< 45 MB` | `< 60 MB` |

Subsystem RAM budgets (pass): UI/compositor `<= 120 MB`, cover art LRU cache `<= 35 MB` (target 25–35 MB, WebP `128x128` & `512x512`), audio engine/ringbuf `<= 20 MB`, SQLite/query cache `<= 20 MB`, downloader/tokio `<= 25 MB`.

---

## 8. Phase 0–5 Gate Checklist

Never advance to the next phase until the current gate passes:

- **Phase 0 (Spike):** Confirm Iced + Mica on Windows 11 (Dioxus fallback only if blocked), benchmark WebM/Opus seek in `symphonia`, finalize `rusqlite` vs `sqlx` / `cpal` vs `rodio` ADRs, establish baseline KPIs.
- **Phase 1 (Local Player MVP):** `F-01`–`F-06`, `F-08` (plus `F-02` gapless if time allows). Local playback, queue, repeat, incremental scanner, playlists, FTS5 search.
- **Phase 2 (Downloader):** `F-10`–`F-16`, `F-19`. Consent dialog, verified `yt-dlp` sidecar manager, URL paste, persistent 3-parallel queue with retry/backoff, `yt_video_id` deduplication, original format + `lofty` tags, rate-limit jitter.
- **Phase 3 (Curation & System):** `F-07`, `F-20`–`F-26`, `.musicbak` backup bundle, SMTC media keys, system tray. Metadata normalizer, artist/genre auto-organize, bulk tag editor, Smart Shuffle (artist separation, recency penalty, skip-aware weighting).
- **Phase 4 (Sync & Stats):** `F-17`, `F-18`, valid play-history recording (`>= 30s` or `> 50%` duration), time summaries, top charts.
- **Phase 5 (Polish & Audit):** `F-09` (ReplayGain), Listening Clock & Streak, Recap Card, ambient color backdrop, Performance Mode auto-trigger, full RAM/KPI audit.
- **Deferred (Post-v1.0):** `F-27` (Smooth Flow), `F-28` (Genre enrichment via MusicBrainz/Last.fm), Linux (MPRIS/Secret Service/tray) & macOS ports, experimental Pure Rust downloader.

---

## 9. PR, CI & Release Workflow

1. **Before opening a PR:**
   - Check out a focused branch; link related issue(s).
   - Ensure `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass locally.
   - If dependencies changed, run `cargo deny check` and `cargo audit` (licenses must satisfy `deny.toml` / MIT compatibility).
   - Record major architectural changes as a short ADR in `docs/adr/`.
2. **CI Gates (`.github/workflows/ci.yml`):**
   - `windows-latest` and `ubuntu-latest`: fmt, clippy (`-D warnings`), workspace tests.
   - `security-audit`: `cargo-deny` and `cargo-audit` (with graceful setup).
   - Do not merge to `main` with failing CI.
3. **Maintainer review required for:**
   - Audio playback / ring buffer / seek path
   - Database schema or migration runner
   - Downloader sidecar / OS Keyring / cookie filtering / security controls
   - License or `Cargo.toml` dependency changes
4. **Releases:** semantic versioning with changelog, Windows portable/installer artifacts, SHA-256 checksums, and SmartScreen note in `README.md`.
5. **Community triage labels:** `good first issue`, `help wanted`, `needs-design`.
