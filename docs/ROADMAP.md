# Musictify Roadmap

Estimated timeline: **12–14 months** part-time (10–15 hr/week), or **7–10 months** full-time.
Each phase ships as a tagged semantic release with a changelog. **The next phase does not start until the current phase gate passes.**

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

| Phase | Target | Features | Exit Gate |
| --- | --- | --- | --- |
| **Phase 0** | Spike | No user features | Iced + Mica confirmed (or Dioxus fallback triggered); WebM/Opus seek tested; KPI baselines logged in [`docs/benchmarks.md`](benchmarks.md) |
| **Phase 1** | `v0.1` | `F-01`–`F-06`, `F-08` (+ `F-02` if time permits) | Maintainer daily-driver local playback; 15,000-track scan & FTS5 search within pass thresholds; 0 stutter; green Windows 11 CI |
| **Phase 2** | `v0.2` | `F-10`–`F-16`, `F-19` | First-run consent gate; SHA-256 verified `yt-dlp` sidecar; 3 parallel downloads with 0 audio stutter; deduplication by `yt_video_id` |
| **Phase 3** | `v0.3` | `F-07`, `F-20`–`F-26`, `.musicbak`, SMTC, tray | Auto-organization by artist/genre; bulk tag editor; Smart Shuffle; portable backup restore tested; media keys & tray working |
| **Phase 4** | `v0.4` | `F-17`, `F-18`, play history, time summaries, top charts | Experimental cookie auth in OS Keyring only; incremental playlist sync; local play recording & dashboard |
| **Phase 5** | `v1.0` | `F-09`, listening clock/streak, Recap Card, ambient color, Performance Mode, RAM audit | Full §8 KPI & `<= 250 MB` active RAM audit passed on discrete + integrated GPU Windows 11 reference machines |

---

## Feature Tracking (`F-01`–`F-28`)

### Local Player & Library (Phase 1 & 3)

| ID | Feature | Priority | Phase |
| --- | --- | --- | --- |
| `F-01` | Audio playback (Opus, MP3, FLAC, AAC/M4A, Ogg) | P0 | Phase 1 |
| `F-02` | Gapless playback | P1 | Phase 1 (stretch) |
| `F-03` | Queue manager (Play Next, Add to Queue, reorder) | P0 | Phase 1 |
| `F-04` | Repeat modes (`Off`, `All`, `One`) | P0 | Phase 1 |
| `F-05` | Local folder scanner (parallel, incremental, no copy) | P0 | Phase 1 |
| `F-06` | Custom playlists (CRUD, drag-and-drop, custom cover) | P0 | Phase 1 |
| `F-07` | Export/import `.m3u8` | P1 | Phase 3 |
| `F-08` | Instant search (FTS5 prefix) | P0 | Phase 1 |
| `F-09` | ReplayGain normalization | P2 | Phase 5 |

### YouTube Music Importer & Downloader (Phase 2 & 4)

| ID | Feature | Priority | Phase |
| --- | --- | --- | --- |
| `F-10` | First-run user consent & disclaimer dialog | P0 | Phase 2 |
| `F-11` | `yt-dlp` sidecar manager (download, SHA-256 verify, auto-update) | P0 | Phase 2 |
| `F-12` | Download via URL (track, album, playlist) | P0 | Phase 2 |
| `F-13` | Persistent download queue (3 parallel, pause/resume, backoff) | P0 | Phase 2 |
| `F-14` | Deduplication by `yt_video_id` | P0 | Phase 2 |
| `F-15` | Original format download + `lofty` metadata/cover tagging | P0 | Phase 2 |
| `F-16` | Clear error handling & manual file import fallback | P0 | Phase 2 |
| `F-17` | YT Music login via read-only cookie import (OS Keyring, experimental) | P1 | Phase 4 |
| `F-18` | Incremental playlist sync (incl. Liked Songs) | P1 | Phase 4 |
| `F-19` | Random jitter for playlists > 50 tracks (HTTP 429 mitigation) | P1 | Phase 2 |

### Auto-Curation & Smart Shuffle (Phase 3)

| ID | Feature | Priority | Phase |
| --- | --- | --- | --- |
| `F-20` | Metadata normalizer (strip ` - Topic`, split collaborations) | P0 | Phase 3 |
| `F-21` | Auto-organize by artist (virtual, no duplication) | P0 | Phase 3 |
| `F-22` | Auto-organize by genre | P1 | Phase 3 |
| `F-23` | Bulk tag editor | P1 | Phase 3 |
| `F-24` | Artist separation (default gap N = 3) | P0 | Phase 3 |
| `F-25` | Recency penalty (24-hour window) | P1 | Phase 3 |
| `F-26` | Skip-aware weighting (`< 30 s` skip penalty) | P1 | Phase 3 |
| `F-27` | Smooth Flow (genre similarity boost) | P2 | Deferred |
| `F-28` | Genre enrichment (MusicBrainz / Last.fm optional lookup) | P2 | Deferred |

---

## Explicitly Deferred (Post-`v1.0`)

- **`F-27` Smooth Flow** and **`F-28` Genre Enrichment** — P2, open for community PRs after `v1.0`.
- **Linux port** (MPRIS, Secret Service keyring, tray packaging) and **macOS port**.
- **Pure Rust YouTube downloader** — experimental fallback only; `yt-dlp` sidecar remains primary.
- **Mobile apps**, social features, accounts, and cloud sync — non-goals.
