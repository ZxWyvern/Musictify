# Rustune Benchmarks

Tracking log for PRD §8 performance KPIs and memory budgets. Update this file before every tagged release and after any Phase 0 spike measurement.

> **Important:** RAM measurements MUST sum **all processes**, including any active `yt-dlp` sidecar child process.

### Current Verification Status

| Check | Status | Details |
| --- | --- | --- |
| **In-app audio underrun telemetry** | **Implemented** | `PcmRingMetrics::underruns()` tracks lock-free ring buffer underruns in real time and surfaces `snap.underruns` on the GUI *Listening* page. |
| **Headless audio CI tests** | **Implemented in CI** | `rustune-audio` tests run on `windows-latest` and `ubuntu-latest` using a paced drain consumer (without `hardware-audio`). |
| **15,000-track `criterion` benchmarks** | **Pending** | Automated FTS5 search and scanner benchmarks on a synthetic 15k-track DB are not yet wired into CI. |
| **8-hour hardware soak & RAM audit** | **Pending** | End-to-end Windows 11 reference machine runs (cold start, 5k-row scroll FPS, 8h playback stability, `<= 250 MB` active RAM with 3 parallel downloads) have not been executed yet. |

---

## 1. Targets vs Pass Thresholds (15,000-Track Library)

| Metric | Target | Pass Threshold | Test Condition |
| --- | --- | --- | --- |
| Cold start to interactive UI | `< 500 ms` | `< 1 s` | SSD, 15,000 tracks; shell renders first |
| Play start / seek latency | `< 50 ms` | `< 150 ms` | Local Opus/FLAC; WebM/Opus seek tested separately |
| Instant search (FTS5 prefix) | `< 20 ms` | `< 50 ms` | 15,000-track index |
| UI frame rate | `60 FPS` stable | `>= 45 FPS` | Scrolling 5,000-track playlist with glassmorphism |
| CPU during playback | `< 2%` | `< 5%` | Opus/MP3 playback, no downloads |
| Audio stutter | **`0`** | **`0`** | 3 parallel downloads + play history writes |

### RAM Budget Breakdown (15,000-Track Library)

| Subsystem | Target | Pass Threshold | Control |
| --- | --- | --- | --- |
| UI runtime & compositor | `70–100 MB` | `120 MB` | Single window, virtual scrolling, bounded `wgpu` atlas |
| Cover art cache | `25–35 MB` | `35 MB` | WebP `128x128` + `512x512`; `30 MB` LRU |
| Audio engine & ring buffer | `10–20 MB` | `20 MB` | Streaming decode; 2–4 s buffer + next-track pre-buffer |
| SQLite & query cache | `10–20 MB` | `20 MB` | `cache_size = -16000` (16 MB), paginated queries |
| Downloader & `tokio` | `15–25 MB` | `25 MB` | Max 3 active streams, write directly to disk |
| **Total active RAM** | **`130–200 MB`** | **`250 MB`** | **Sum of main + all child processes** |
| Idle in tray | `< 45 MB` | `< 60 MB` | GPU render paused while minimized |

---

## 2. Measurement Log

Copy the template row below when recording a new measurement run.

| Date | Commit / Tag | Hardware Profile | Cold Start | Seek (FLAC/Opus) | Seek (WebM/Opus) | FTS5 Search | FPS (5k scroll) | CPU | Stutter | Total Active RAM | Idle Tray RAM | Pass? |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| *TBD* | *Phase 0 spike* | Windows 11 (discrete GPU) | — | — | — | — | — | — | — | — | — | Pending |
| *TBD* | *Phase 0 spike* | Windows 11 (integrated GPU) | — | — | — | — | — | — | — | — | — | Pending |

---

## 3. Measurement Notes

- **Automated CI:** Search latency (`tracks_fts`) and folder scan speed on a synthetic 15,000-track database run via `criterion` benchmarks.
- **Manual Release Check:** Cold start, active RAM (including `yt-dlp`), idle tray RAM, and scroll FPS are measured on two Windows 11 reference machines (one discrete GPU, one integrated GPU) before tagging a release.
