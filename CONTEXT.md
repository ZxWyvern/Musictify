# Rustune — Project Context (`CONTEXT.md`)

> Concise, high-signal project context for human contributors and AI agents.
> Repository: <https://github.com/ZxWyvern/Rustune> · Source of truth: [PRD v2.1](docs/prd/PRD_v2.1.md) · License: [MIT](LICENSE) (Copyright © 2026 ZxWyvern / Schreina / Pandu).

## 1. Product Vision & Current Status (`v0.1.7` Ready-to-Ship)

**Rustune** is an **offline-first**, Spotify-inspired desktop music player with **glassmorphism** aesthetics, written in **Rust**. Target platform is **Windows 11** (Linux CLI ships now; full Linux desktop port follows after `v1.0`; macOS later).

- **Current status:** `v0.1.7` ready-to-ship across an 8-crate Cargo workspace with:
  - **GUI:** `iced 0.14` 3-panel glassmorphism shell (`rustune-gui` behind `gui` feature).
  - **Audio:** `symphonia 0.6` decoding + optional `cpal 0.18` `PlaybackThread` (behind `hardware-audio` feature) + lock-free `ringbuf`.
  - **Library & Storage:** SQLite (`rusqlite` + WAL + FTS5) with **migrations v1–v3** (incl. offline `track_lyrics` cache), `lofty 0.26` metadata extraction (including `genre`), `.m3u8` import/export, and `.musicbak` backup/restore.
  - **Downloader:** `yt-dlp` `SidecarManager` (SHA-256 verification, consent gate, strict URL validator, safe filename sanitizer, 3-parallel persistent queue).
  - **Analytics:** Play history, time summaries, top charts, **Listening Clock** (24h UTC histogram), **Daily Streak**, and Smart Shuffle.
  - **CI & Release:** `.github/workflows/ci.yml` and `.github/workflows/release.yml` (Windows x64 portable ZIP with `rustune.exe` + `rustune-gui.exe`, Linux x64 CLI tarball, combined `SHA256SUMS.txt`).
  - **Agent Skills:** 7 guides in [`.agents/skills/`](.agents/skills/) (`rustune-master`, `rust-best-practices`, `implement-and-optimize-realtime-audio`, `frontend-design`, `systematic-debugging`, `brainstorming`, `caveman`).

Principles:
- **Offline first:** Every core feature works with zero network access.
- **User owns the data:** Open local formats (`SQLite`, `.m3u8`, `.json`, `.musicbak`), zero telemetry, no project-owned accounts or servers.
- **Zero audio stutter:** The real-time audio thread is strictly isolated from network, database, and UI work.
- **Honest performance targets:** Every KPI has both an *ambition target* and a *release pass threshold*, measured in [`docs/benchmarks.md`](docs/benchmarks.md).
- **Small, useful releases:** Every phase ships a tagged, standalone-usable build with a changelog.

Non-goals before `v1.0`: streaming/online catalog service, redistribution/sharing/public servers, social/cloud sync, mobile apps, full Linux/macOS GUI ports.

## 2. Cargo Workspace (8 Crates)

| Crate | Package Name | Responsibility |
| --- | --- | --- |
| `crates/core` | `rustune-core` | Domain models, shared traits, configuration, error types (`CoreError`) |
| `crates/audio` | `rustune-audio` | `symphonia 0.6` decoder, optional `cpal 0.18` `PlaybackThread`, lock-free `ringbuf`, queue, gapless, seek |
| `crates/library` | `rustune-library` | SQLite (`rusqlite` + WAL + FTS5, migrations v1–v3), `lofty 0.26` scanner (with `genre`), `.m3u8`, `.musicbak` |
| `crates/downloader` | `rustune-downloader` | `yt-dlp` `SidecarManager`, 3-parallel persistent queue, strict URL validator, filename sanitizer |
| `crates/sync` | `rustune-sync` | YT Music cookie session auth (experimental), incremental playlist sync |
| `crates/stats` | `rustune-stats` | Play event recording, time summaries, top charts, Listening Clock & Streak, Smart Shuffle |
| `crates/platform` | `rustune-platform` | OS media keys (SMTC on Windows / MPRIS on Linux), system tray, OS Keyring |
| `crates/ui` | `rustune-ui` | `rustune` CLI binary and optional `rustune-gui` (`iced 0.14`) 3-panel desktop app |

### Hard Dependency Rules

- **`rustune-ui` may depend on all other crates.**
- **`rustune-core`, `rustune-audio`, and `rustune-library` MUST NEVER depend on `rustune-ui`.**
- **`rustune-audio` MUST NEVER depend on `tokio`.** The real-time audio thread communicates via a lock-free SPSC ring buffer (`ringbuf`) and lightweight command channel (`Play`, `Pause`, `SeekMs`, `SetVolume`, `Stop`).

## 3. Security & Privacy Invariants

- **No shell invocation:** Never execute external processes through `sh -c` or `cmd /C`. Always use `tokio::process::Command` with separate `.arg(...)` calls.
- **Strict URL validation:** Accept only `https://` URLs targeting allowlisted official YouTube / YouTube Music hosts before invoking any downloader process.
- **Safe filenames & path traversal prevention:** Physical filenames use `yt_video_id` (or content hash), never raw song titles. Any title-derived path strips `..`, `/`, `\`, control characters, and Windows reserved names (`CON`, `NUL`, `COM1`, etc.).
- **OS Keyring only (zero plaintext secrets):** Session cookies/tokens are stored exclusively via `keyring` (Windows Credential Manager; Secret Service later on Linux). Never write secrets to JSON, TOML, SQLite, logs, error messages, or process arguments. If the OS keyring is unavailable, refuse to persist the session (`CoreError::KeyringUnavailable`) — no plaintext file fallback.
- **Strict YouTube cookie scoping:** Only cookies for `music.youtube.com` and `.youtube.com` are retained; cookies from all other domains are discarded immediately from memory.
- **No bundled `yt-dlp`:** The `yt-dlp` binary is never committed to the repo or bundled in the installer. It is downloaded from official GitHub Releases after explicit user consent, verified via `SHA-256` against `SHA2-256SUMS`, with rollback support.
- **Offline Strict mode:** A single toggle disables all outbound network requests, including genre enrichment and `yt-dlp` update checks.
- **Zero telemetry:** No listening history, library metadata, or usage analytics leave the device.
- **Supply chain:** `cargo audit` and `cargo deny check` run on every PR; `Cargo.lock` is committed.

## 4. UI, Glassmorphism & Accessibility Rules

- **Layout:** Three-panel Spotify-style shell — Left Sidebar, Main Stage (virtualized track table with 25–40 row overscan), Now Playing Bar.
- **Window-level blur:** Mica (primary) or Acrylic via `window-vibrancy` on Windows 11 — blur is performed by the OS compositor, not per panel.
- **Panel tokens:** Dark semi-transparent overlays `rgba(18, 18, 24, 0.65)` with `1px solid rgba(255, 255, 255, 0.10)` borders. Dynamic ambient background extracts dominant color from a `64x64` cover thumbnail once in a low-priority worker and stores `dominant_color_hex`.
- **WCAG AA contrast:** Minimum **4.5:1** text contrast ratio everywhere, including over bright album covers (apply a dark scrim when needed).
- **Performance Mode / Reduce Blur:** Disables Mica/Acrylic in favor of solid backgrounds when toggled, when Windows Transparency effects are disabled, or **automatically if average FPS drops below 45 FPS for 5 seconds**.
- **Accessibility:** Full keyboard navigation, visible focus rings, `reduce motion` respected, screen-reader labels on playback controls and track rows.
- **Minimize behavior:** Evict inactive cover art cache, stop ambient animations, pause GPU rendering while minimized to tray.

## 5. Performance KPIs & Memory Budget (15,000-Track Library)

| Metric | Target | Pass Threshold | Notes |
| --- | --- | --- | --- |
| Cold start to interactive UI | `< 500 ms` | `< 1 s` | Shell renders first, data streams in |
| Play start / seek latency | `< 50 ms` | `< 150 ms` | Local Opus/FLAC; WebM/Opus seek tested specially |
| Instant search (FTS5 prefix) | `< 20 ms` | `< 50 ms` | 15,000-track index |
| UI frame rate | `60 FPS` stable | `>= 45 FPS` | Scrolling 5,000-row playlist with glassmorphism |
| CPU during playback | `< 2%` | `< 5%` | Local Opus/MP3, no active downloads |
| Audio stutter | **`0`** | **`0`** | Zero tolerance, even with 3 parallel downloads |
| **Total active RAM** | **130–200 MB** | **250 MB** | **Sum of ALL child processes incl. `yt-dlp`** |
| Idle in tray RAM | `< 45 MB` | `< 60 MB` | Rendering paused |

Sub-budgets (pass thresholds): UI runtime/compositor `120 MB`, Cover art WebP LRU cache `35 MB` (target LRU `30 MB`), Audio engine + ring buffer `20 MB`, SQLite + query cache `20 MB` (`cache_size = -16000`), Downloader + `tokio` `25 MB`.

## 6. Phases & Gates (Phase 0–5)

| Phase | Scope | Exit Gate |
| --- | --- | --- |
| **Phase 0** | Spike only: Iced + Mica, KPI baselines, WebM/Opus seek prototype | Decisions locked, `docs/benchmarks.md` baseline recorded |
| **Phase 1** | `F-01`..`F-06`, `F-08` (+ `F-02` if time permits) | Local daily-driver playback, 0 stutter, green CI |
| **Phase 2** | `F-10`..`F-16`, `F-19` | Consent gate, verified `yt-dlp` sidecar, 3-stream queue |
| **Phase 3** | `F-07`, `F-20`..`F-26`, `.musicbak`, SMTC, tray | Auto-organization, Smart Shuffle, portable backup |
| **Phase 4** | `F-17`, `F-18`, play history, time summaries, top charts | Experimental cookie auth, incremental sync, local stats |
| **Phase 5** | `F-09`, listening clock/streak, Recap Card, ambient color, Performance Mode, RAM audit | Full v1.0 KPI pass (`<= 250 MB` total RAM) |

Deferred past `v1.0`: `F-27` (Smooth Flow), `F-28` (Genre enrichment), full Linux/macOS GUI ports, experimental Pure Rust YouTube downloader.

## 7. Quick-Start Commands

```bash
# Check formatting, lints, and run all workspace tests
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Launch the Iced 0.14 GUI with hardware audio
cargo run -p rustune-ui --features "gui,hardware-audio" --bin rustune-gui

# Run the CLI binary
cargo run -p rustune-ui --bin rustune -- doctor
cargo run -p rustune-ui --bin rustune -- scan --root ./music --db ./library.db
cargo run -p rustune-ui --bin rustune -- search --db ./library.db --query "lofi"
cargo run -p rustune-ui --bin rustune -- stats --db ./library.db
cargo run -p rustune-ui --bin rustune -- shuffle --db ./library.db --min-sep 3 --seed 42
cargo run -p rustune-ui --bin rustune -- export-m3u8 --db ./library.db --playlist "Favorites" --out ./favorites.m3u8
cargo run -p rustune-ui --bin rustune -- import-m3u8 --db ./library.db --file ./favorites.m3u8 --name "Favorites"
cargo run -p rustune-ui --bin rustune -- backup --db ./library.db --out ./rustune-backup.musicbak
cargo run -p rustune-ui --bin rustune -- restore --bundle ./rustune-backup.musicbak --db ./library-restored.db
cargo run -p rustune-ui --bin rustune -- validate-url "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
cargo run -p rustune-ui --bin rustune -- check-update --online
cargo run -p rustune-ui --bin rustune -- uninstall --yes
```

## 8. Key Documentation

- [PRD v2.1](docs/prd/PRD_v2.1.md) — full product requirements
- [ARCHITECTURE.md](docs/ARCHITECTURE.md) — 8-crate architecture, thread model, SQLite schema, portability
- [ROADMAP.md](docs/ROADMAP.md) — Phase 0–5 plan, gates, feature IDs `F-01`..`F-28`
- [WORKFLOW.md](docs/WORKFLOW.md) — branching, PRs, ADRs, CI gates, releases, triage
- [benchmarks.md](docs/benchmarks.md) — KPI & RAM measurement log
- [ADRs](docs/adr/) — architectural decision records (`0001`–`0004`)
- [CONTRIBUTING.md](CONTRIBUTING.md) · [SECURITY.md](SECURITY.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) · [THIRD_PARTY.md](THIRD_PARTY.md)
