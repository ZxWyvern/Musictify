# Rustune Roadmap

Estimated timeline: **12–14 months** part-time (10–15 hr/week), or **7–10 months** full-time.
Each phase ships as a tagged semantic release with a changelog ([`CHANGELOG.md`](../CHANGELOG.md)). **The next phase does not start until the current phase gate passes.**

### Maturity & Platform Parity Labels

- **Implemented** — Built and active in the workspace today (covered by CI unit/integration tests and/or manual GUI usage).
- **Experimental** — Implemented for early opt-in use, relies on unofficial upstream behavior or incomplete platform backends.
- **Windows-first** — Desktop GUI (`rustune-gui`), hardware audio (`cpal`), install wizard, and Add/Remove Programs uninstaller ship for Windows x64 first.
- **Linux CLI + `keyutils`** — Linux x64 builds & tests the workspace in CI, ships the `rustune` CLI tarball, and uses `linux-native` kernel `keyutils` for `SystemKeyringStore`; Linux desktop GUI packaging is deferred.
- **Future / Deferred** — Planned work not yet implemented or not yet verified against hardware exit gates.

---

## Phase Overview

```mermaid
flowchart LR
    P0["Phase 0\nTechnical Spike"] --> P1["Phase 1\nLocal Player MVP"]
    P1 --> P2["Phase 2\nYT Downloader"]
    P2 --> P3["Phase 3\nCuration & Smart Shuffle"]
    P3 --> P4["Phase 4\nSync & Local Stats"]
    P4 --> P5["Phase 5\nPolish & v1.0 Audit"]
```

| Phase | Target | Features | Current Status | Exit Gate |
| --- | --- | --- | --- | --- |
| **Phase 0** | Spike | No user features | **Partial** (`iced 0.14` selected; `window-vibrancy` Mica & [`docs/benchmarks.md`](benchmarks.md) baselines still **Pending**) | Iced + Mica confirmed (or Dioxus fallback triggered); WebM/Opus seek tested; KPI baselines logged |
| **Phase 1** | `v0.1` | `F-01`, `F-03`–`F-06`, `F-08` (UI/CLI) | **Implemented** (Windows-first GUI + Linux CLI; `F-02` Gapless & 15k hardware benchmark **Deferred/Pending**) | Maintainer daily-driver local playback; 15,000-track scan & FTS5 search within pass thresholds; 0 stutter; green CI |
| **Phase 2** | `v0.2` | `F-10`–`F-16`, `F-19`, v4 `yt_video_id` dedup | **Implemented** (Windows-first GUI + core queue/sidecar tests in CI) | First-run consent gate; SHA-256 verified `yt-dlp` sidecar (300s timeout); 3 parallel downloads with 0 audio stutter; deduplication by `yt_video_id` |
| **Phase 3** | `v0.3` | `F-07`, `F-20`–`F-26`, `.musicbak`, focused media keys | **Implemented** (OS SMTC/MPRIS & native tray icon remain **Future / Deferred**) | Auto-organization by artist/genre; bulk tag editor; Smart Shuffle; hardened portable backup restore; media keys & tray working |
| **Phase 4** | `v0.4` | `F-17`, `F-18`, play history, time summaries, top charts | **Implemented / Experimental** (`F-17`/`F-18` cookie auth experimental via OS Keyring) | Experimental cookie auth in OS Keyring only; incremental playlist sync; local play recording & dashboard |
| **Phase 5** | `v1.0` | Listening Clock/Streak, underrun telemetry, manual Performance Mode, synced lyrics, self-updater, `F-09` ReplayGain; Recap Card, `window-vibrancy`, RAM audit | **In Progress** (Clock/Streak, telemetry, manual Performance Mode, lyrics, updater, `F-09` ReplayGain **Implemented**; Recap Card, Mica/auto-FPS, 8h/`<= 250 MB` hardware audit **Pending**) | Full §8 KPI & `<= 250 MB` active RAM audit passed on discrete + integrated GPU Windows 11 reference machines |

---

## Feature Tracking (`F-01`–`F-28`)

### Local Player & Library (Phase 1 & 3)

| ID | Feature | Priority | Phase | Status |
| --- | --- | --- | --- | --- |
| `F-01` | Audio playback (Opus, MP3, FLAC, AAC/M4A, Ogg, WAV) | P0 | Phase 1 | **Implemented** (legacy `.webm` ignored by scanner/UI) |
| `F-02` | Gapless playback | P1 | Phase 1 (stretch) | **Future / Deferred** |
| `F-03` | Queue manager (Play Next, Add to Queue, reorder) | P0 | Phase 1 | **Implemented** (Windows-first GUI) |
| `F-04` | Repeat modes (`Off`, `All`, `One`) | P0 | Phase 1 | **Implemented** |
| `F-05` | Local folder scanner (parallel, incremental, no copy) | P0 | Phase 1 | **Implemented** |
| `F-06` | Custom playlists (CRUD, drag-and-drop, custom cover) | P0 | Phase 1 | **Implemented** (CRUD in GUI/DB; custom cover **Future / Deferred**) |
| `F-07` | Export/import `.m3u8` | P1 | Phase 3 | **Implemented** (CLI + GUI) |
| `F-08` | Instant search (FTS5 prefix) | P0 | Phase 1 | **Implemented** (15k-track benchmark **Pending**) |
| `F-09` | ReplayGain normalization | P2 | Phase 5 | **Implemented** (track gain/peak tags + true-peak headroom + live GUI toggle) |

### YouTube Music Importer & Downloader (Phase 2 & 4)

| ID | Feature | Priority | Phase | Status |
| --- | --- | --- | --- | --- |
| `F-10` | First-run user consent & disclaimer dialog | P0 | Phase 2 | **Implemented** (fail-closed `QueueConfig::default()`) |
| `F-11` | `yt-dlp` sidecar manager (download, SHA-256 verify, auto-update) | P0 | Phase 2 | **Implemented** (incl. 300s timeout + `.bak` rollback) |
| `F-12` | Download via URL (track, album, playlist) | P0 | Phase 2 | **Implemented** |
| `F-13` | Persistent download queue (3 parallel, pause/resume, backoff) | P0 | Phase 2 | **Implemented** (`download_queue` SQLite CRUD + worker) |
| `F-14` | Deduplication by `yt_video_id` | P0 | Phase 2 | **Implemented** (SQLite migration v4) |
| `F-15` | Original format download + `lofty` metadata/cover tagging | P0 | Phase 2 | **Implemented** (`m4a` AAC + `lofty` tagger) |
| `F-16` | Clear error handling & manual file import fallback | P0 | Phase 2 | **Implemented** |
| `F-17` | YT Music login via read-only cookie import (OS Keyring) | P1 | Phase 4 | **Experimental** (`SystemKeyringStore`: Windows CredMan / Linux `keyutils`) |
| `F-18` | Incremental playlist sync (incl. Liked Songs) | P1 | Phase 4 | **Experimental** (GUI playlist sync wired with OS Keyring cookies) |
| `F-19` | Random jitter for playlists > 50 tracks (HTTP 429 mitigation) | P1 | Phase 2 | **Implemented** |

### Auto-Curation & Smart Shuffle (Phase 3)

| ID | Feature | Priority | Phase | Status |
| --- | --- | --- | --- | --- |
| `F-20` | Metadata normalizer (strip ` - Topic`, split collaborations) | P0 | Phase 3 | **Implemented** |
| `F-21` | Auto-organize by artist (virtual, no duplication) | P0 | Phase 3 | **Implemented** (GUI drill-down) |
| `F-22` | Auto-organize by genre | P1 | Phase 3 | **Implemented** (GUI drill-down) |
| `F-23` | Bulk tag editor | P1 | Phase 3 | **Implemented** (GUI editor + `lofty` writer) |
| `F-24` | Artist separation (default gap N = 3) | P0 | Phase 3 | **Implemented** |
| `F-25` | Recency penalty (24-hour window) | P1 | Phase 3 | **Implemented** |
| `F-26` | Skip-aware weighting (`< 30 s` skip penalty) | P1 | Phase 3 | **Implemented** |
| `F-27` | Smooth Flow (genre similarity boost) | P2 | Deferred | **Future / Deferred** |
| `F-28` | Genre enrichment (MusicBrainz / Last.fm optional lookup) | P2 | Deferred | **Future / Deferred** |

---

## Explicitly Deferred (Post-`v1.0`)

- **`F-27` Smooth Flow** and **`F-28` Genre Enrichment** — P2, open for community PRs after `v1.0`.
- **Full Linux desktop GUI port** (GUI packaging, MPRIS DBus backend, system tray) and **macOS port** (`apple-native` keyring compiles, no CI/release artifacts yet).
- **Native OS SMTC / System Tray Icon** (`rustune-platform` currently provides `NoopMediaController` + `TrayState`; focused keyboard media keys work in GUI).
- **OS compositor Mica / Acrylic (`window-vibrancy`)**, **`64x64` cover-art color extraction**, and **automatic `< 45 FPS` Performance Mode fallback** (manual Performance Mode toggle and palette tinting ship now).
- **Pure Rust YouTube downloader** — experimental fallback only; `yt-dlp` sidecar remains primary.
- **Mobile apps**, social features, accounts, and cloud sync — non-goals.
