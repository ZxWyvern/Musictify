# Rustune Architecture

This document describes the 8-crate Cargo workspace, thread isolation model, SQLite storage/FTS5/migration strategy, and library portability guarantees.

See also: [CONTEXT.md](../CONTEXT.md) · [PRD v2.1](prd/PRD_v2.1.md) · [ADRs](adr/).

---

## 1. Eight-Crate Cargo Workspace

Rustune separates pure-Rust core logic from UI and pragmatic external integrations so the core stays portable across operating systems and testable in headless CI environments.

```mermaid
flowchart TD
    UI["rustune-ui\n(Windows-first GUI / portable CLI)"]
    CORE["rustune-core\n(models, traits, errors, config)"]
    AUDIO["rustune-audio\n(ringbuf, queue, engine, NO tokio)"]
    LIB["rustune-library\n(rusqlite WAL + FTS5, scanner, normalizer)"]
    DL["rustune-downloader\n(yt-dlp sidecar, URL validator, queue)"]
    SYNC["rustune-sync\n(experimental YT Music cookie auth, sync)"]
    STATS["rustune-stats\n(play history, charts, Smart Shuffle)"]
    PLAT["rustune-platform\n(OS keyring, NoopMediaController/TrayState)"]

    UI --> CORE
    UI --> AUDIO
    UI --> LIB
    UI --> DL
    UI --> SYNC
    UI --> STATS
    UI --> PLAT

    AUDIO --> CORE
    LIB --> CORE
    DL --> CORE
    DL --> LIB
    SYNC --> CORE
    SYNC --> PLAT
    SYNC --> DL
    STATS --> CORE
    STATS --> LIB
    PLAT --> CORE
```

### Dependency Rules (Enforced)

1. **`rustune-ui` may depend on all other crates.**
2. **`rustune-core`, `rustune-audio`, and `rustune-library` MUST NEVER depend on `rustune-ui`.**
3. **`rustune-audio` MUST NEVER depend on `tokio`.** This guarantees the audio playback path cannot be linked into or stalled by async runtime scheduling.

---

## 2. Thread Model & Audio Isolation

To meet the **zero audio stutter (`0`)** invariant even while downloading 3 tracks in parallel and writing play history, execution is partitioned into four isolated domains:

```mermaid
flowchart LR
    subgraph UI_T["UI Thread (Iced / wgpu — Windows-first)"]
        UI["Render Shell & Controls\n(translucent glass surfaces; Mica/Acrylic planned)"]
    end

    subgraph AUDIO_T["Real-Time Audio Thread (NO tokio)"]
        DEC["symphonia Decoder\n(Opus/MP3/FLAC/M4A/Ogg/WAV)"]
        RB["Lock-Free SPSC Ring Buffer\n(ringbuf HeapRb<f32>)"]
        OUT["cpal Callback / Headless Paced Sink"]
        DEC --> RB --> OUT
    end

    subgraph TOKIO_T["tokio Async Runtime"]
        DB["SQLite WAL\nQueries & Batched Writes"]
        DL["yt-dlp Sidecar Manager\n(max 3 parallel streams)"]
        SYNC["Incremental Playlist Sync"]
    end

    subgraph BG_T["Low-Priority Background Workers"]
        SCAN["rayon Folder Scanner"]
        COLOR["image 64x64 Ambient Color"]
    end

    UI -- "AudioCommand channel\n(Play/Pause/Seek/Volume)" --> AUDIO_T
    UI -- "Async requests" --> TOKIO_T
    UI -- "Scan trigger" --> BG_T
    BG_T -- "Upsert metadata" --> DB
```

- **Communication with audio:** A lightweight command channel (`PlaybackCommand`: `Play`, `Pause`, `Resume`, `SeekMs`, `SetVolume`, `Stop`) and a lock-free single-producer single-consumer (SPSC) PCM ring buffer with zero-allocation underrun tracking (`PcmRingMetrics::underruns()`). When compiled without `hardware-audio` (e.g., headless Linux CI), `PlaybackThread` runs a paced sink so position tracking, seeking, and underrun telemetry remain testable.
- **No blocking in audio:** File I/O on the hot callback, SQLite queries, network sockets, and `tokio` locks are strictly forbidden on the audio thread.
- **Background workers:** Folder scanning (`rayon` + `lofty`) runs outside the UI and audio threads. (`64x64` cover-art dominant color extraction is planned; current GUI tinting uses theme sleeve palettes.)

---

## 3. SQLite Schema, WAL, FTS5 & Migrations

All library state resides in a single SQLite database (`library.db`) configured for concurrent read/write performance and bounded memory:

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA cache_size = -16000; -- 16 MB page cache
PRAGMA foreign_keys = ON;
```

### Core Tables & Migrations (v1–v4)

- **`tracks`**: `id`, `yt_video_id` (UNIQUE partial index added in migration v4 `0004_add_yt_video_id.sql` for `F-14` deduplication), `title`, `artist_raw`, `album`, `genre` (migration v2), `duration_ms`, `file_path` (relative), `cover_path` (relative), `dominant_color_hex`, `added_at`
- **`track_artists`**: `track_id`, `artist_name` (many-to-many for collaborations split by normalizer)
- **`playlists`**: `id`, `name`, `description`, `cover_path`, `source_type` (`custom` | `yt_sync` | `auto`), `yt_playlist_id`, `last_synced_at`
- **`playlist_tracks`**: `playlist_id`, `track_id`, `position`, `added_at`
- **`play_history`**: `id`, `track_id`, `played_at`, `listened_ms`, `completed`, `skipped`
- **`track_lyrics`**: `track_id`, `synced_lrc`, `plain_lyrics`, `source`, `fetched_at_ms` (offline-first lyrics cache, migration v3)
- **`download_queue`**: `id`, `yt_url`, `yt_video_id`, `target_playlist_id`, `status`, `progress_pct`, `retry_count`
- **`schema_meta`**: `key`, `value` (`schema_version`)
- **`tracks_fts`**: FTS5 virtual table indexing `title`, `artist`, `album`, and `genre` for `< 20 ms` target (`< 50 ms` pass) prefix search across 15,000+ tracks (target unbenchmarked on 15k hardware fixture yet; see [`docs/benchmarks.md`](benchmarks.md)).

### Required Indexes & Pagination

- Composite index on `play_history(track_id, played_at)`
- Indexes on `tracks(yt_video_id)` and `playlist_tracks(playlist_id, position)`
- Track list queries are **always paginated** (`LIMIT`/`OFFSET` or keyset); 15,000 tracks are never loaded into memory at once.

### Safe Migrations

1. Migrations are numbered SQL files embedded in the binary (starting with `0001_init.sql`).
2. Before applying a newer schema version on startup, Rustune copies `library.db` to `library.db.bak.<version>`.
3. Each migration executes inside a single SQLite transaction.
4. On any error, the database is restored from backup and a clear error is surfaced to the user.
5. CI tests migrations against sample databases from earlier schema versions.

---

## 4. Security Boundaries & Platform Parity

- **External process execution:** `yt-dlp`, `curl`, `tar`, and OS shortcut/registry tools are invoked via `Command` with separate `.arg(...)` arguments — never `sh -c` or `cmd /C`. `yt-dlp` enforces `kill_on_drop(true)` and a 300-second default timeout (`DEFAULT_YTDLP_TIMEOUT`).
- **Fail-closed download config:** `QueueConfig::default()` starts with `offline_strict: true` and `consent_accepted: false`.
- **Verified self-update & release provenance:** In-app updates download official GitHub Release archives over HTTPS (`--proto =https`) and verify against `SHA256SUMS.txt` before replacing binaries (with `.bak` rollback). Tagged releases also publish GitHub artifact build provenance attestations (`actions/attest-build-provenance@v2`).
- **URL allowlist:** Only `https://` URLs targeting official YouTube / YouTube Music hosts pass downloader validation; release links are restricted to `https://github.com/ZxWyvern/Rustune/releases/`.
- **Physical filenames:** Use `yt_video_id` or content hash, never raw track titles; title sanitizers strip `..`, `/`, `\`, control characters, and Windows reserved device names (`CON`, `NUL`, `COM1`, etc.).
- **Credentials:** OS Keyring only (`SystemKeyringStore` via `keyring` v3: `windows-native` Credential Manager, `linux-native` kernel `keyutils`, `apple-native` Keychain). Cookies are scoped strictly to `music.youtube.com` and `.youtube.com` and fail closed with `CoreError::KeyringUnavailable` — no plaintext file fallback is permitted. (Experimental sync stages cookies to a short-lived temp file only for `yt-dlp --cookies` and removes it immediately after.)
- **Offline Strict mode:** Disables all outbound network activity across `downloader`, `sync`, `lyrics` (`LRCLIB`), `updater`, and optional enrichment.
- **Platform parity:** Windows x64 is the primary Desktop GUI + CLI target. Linux x64 builds and tests cleanly in CI and ships the headless `rustune` CLI archive; `rustune-platform` currently exposes `NoopMediaController` and `TrayState` while OS-native SMTC/MPRIS, system tray icon, `window-vibrancy` Mica/Acrylic, and Linux GUI packaging remain Future / Deferred.

---

## 5. Portability & `.musicbak` Bundles

- **Relative paths only:** `tracks.file_path` and `tracks.cover_path` store paths relative to the user's configured **Root Music Folder** (e.g. `tracks/abc123.opus`).
- **Seamless relocation:** Moving a library to another drive or PC only requires updating the Root Music Folder setting. All playlists, Smart Shuffle weights, and listening history stay intact with zero rescanning or re-downloading.
- **`.musicbak` backup bundle:** Packages `library.db` (via `VACUUM INTO` WAL snapshot) and non-secret `config.json` without copying bulky audio files. Credentials are **never** included (`contains_credentials == false` enforced).
- **Open playlist exchange:** Playlists can be exported and imported as `.m3u8` (CLI + GUI) and `.json`.
- **Hardened schema & path validation on import:** Importing a `.musicbak` bundle rejects `..`, path separators, unexpected filenames, and symlinks, validates the restored DB and pending migrations in an isolated staging file before replacing the target DB, and checks `schema_meta`.
