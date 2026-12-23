# Rustune

An **offline-first**, Spotify-style desktop music player with **glassmorphism** aesthetics, built in **Rust**.

Play, organize, search, and analyze your local music collection completely offline with zero telemetry and zero audio stutter. When online, optionally import and archive playlists from YouTube Music via a user-consented, SHA-256-verified `yt-dlp` sidecar.

> **Repository:** <https://github.com/ZxWyvern/Rustune> · **Release:** [`v0.2.0`](CHANGELOG.md#020---2026-12-23) · **Primary Target:** Windows 11 x64 (`rustune-gui` + `rustune` CLI) · **License:** [MIT](LICENSE) (Copyright © 2026 ZxWyvern / Schreina / Pandu)

---

## Platform Parity & Feature Maturity

Rustune is **Windows-first** for the desktop GUI while keeping the workspace core portable and tested on Linux CI.

| Area | Status | Notes |
| --- | --- | --- |
| **Windows 11 x64 Desktop GUI (`rustune-gui`)** | **Windows-first (Implemented)** | `iced 0.14` shell, `cpal 0.18` hardware audio, user-scoped install wizard (`%LOCALAPPDATA%\Programs\Rustune`), Add/Remove Programs uninstaller, `%APPDATA%\Rustune` persistence, in-app self-updater, and portable ZIP releases. |
| **Linux x64 (`rustune` CLI + Keyring)** | **Implemented (CLI only)** | Packaged in release tarballs as the `rustune` CLI (`rustune-<tag>-linux-x64.tar.gz`). Workspace lint/tests pass on `ubuntu-latest` CI; keyring uses `linux-native` kernel `keyutils` (no D-Bus daemon needed). Full Linux GUI packaging is **Future / Deferred**. |
| **macOS** | **Experimental / Unverified** | `apple-native` keyring feature and macOS data/install path helpers are present in source, but macOS is not tested in CI and no release binaries ship yet. |
| **OS Keyring (`SystemKeyringStore`)** | **Implemented (Fail-closed)** | Uses `keyring` v3 (`windows-native`, `linux-native` kernel `keyutils`, `apple-native`). Refuses plaintext file fallback with `CoreError::KeyringUnavailable`. |
| **YT Music Cookie Auth & Sync (`rustune-sync`)** | **Experimental** | Scoped to `music.youtube.com` / `.youtube.com` cookies in the OS Keyring; uses unofficial YT Music endpoints via `yt-dlp` and may break if upstream changes. |
| **Audio Telemetry vs 8h Hardware Benchmark** | **Telemetry Implemented / Benchmark Pending** | Real-time lock-free ring buffer underrun counter (`snap.underruns`) is wired in `rustune-audio` and displayed in the *Listening* view. Full 8-hour hardware soak and 15,000-track reference KPI/RAM audits in [`docs/benchmarks.md`](docs/benchmarks.md) are **Pending**. |
| **Glassmorphism, Blur & Performance Mode** | **Implemented (Windows Acrylic)** | Translucent `iced 0.14` glass surfaces, Win32 Acrylic composition blur (`SetWindowCompositionAttribute`) + rounded corners, `64x64` cover-art ambient color extraction, and automatic `< 45 FPS` Performance Mode trigger + manual override. |
| **Media Keys, SMTC/MPRIS & System Tray** | **Partial (Focused Keys)** | Focused-window keyboard media keys (`MediaPlayPause`, `MediaTrackNext`, `MediaTrackPrevious`) work in `rustune-gui`. `rustune-platform` defines `NoopMediaController` + `TrayState`; native OS SMTC/MPRIS and system tray icons are **Future / Deferred**. |
| **Gapless Playback & ReplayGain** | **ReplayGain Implemented / Gapless Deferred** | `F-09` ReplayGain normalization (`lofty` track tags + true-peak headroom + live GUI toggle) is **Implemented**. `F-02` Gapless playback remains **Future / Deferred**. |

---

## What Works Right Now

- **Liquid-glass GUI (`iced 0.14`, Windows-first)** — Frameless window with edge/corner drag-resize down to `420×320`, stationary top search bar, translucent Windows Acrylic blur (`SetWindowCompositionAttribute`), `64×64` cover-art ambient color extraction, automatic (`< 45 FPS`) + manual Performance Mode, responsive Library/Stage/Queue layout, and floating player bar. Run with `rustune-gui`.
- **Theme hot reload** — Toggle *Hot reload* in the top bar to create `rustune_theme.json`. Colors, glass opacity, and corner radii update live on save. Invalid edits are reported and the last valid theme stays active.
- **Hi-Fi audio path (`symphonia 0.6` + `cpal 0.18`)** — Lock-free SPSC ring buffer (`ringbuf`), dedicated `PlaybackThread`, 4-point Hermite resampling when the track rate differs from the output device (bit-matched passthrough otherwise), per-sample smoothed perceptual volume, click-free pause, instant flush on seek, and live underrun telemetry on the *Listening* page. `rustune-audio` has zero `tokio` dependency.
- **Queue and playback** — Live seek bar, auto-advance with Off/All/One repeat, drag-and-drop queue reordering, focused-window keyboard media keys, and Smart Shuffle (artist separation + 24h recency + `< 30s` skip penalty).
- **Playlists & curation** — Create, rename, delete, open to see tracks, play a whole playlist or single track, remove tracks, browse by **Artist** or **Genre**, and edit tags in bulk (**Bulk Tag Editor**). Deleting a track from Search removes it from the library, playlists, and play history without deleting audio files on disk. Destructive actions require a second confirm click.
- **Rich local metadata (`lofty 0.26`)** — Parallel folder scanning (`rayon`) with normalized tags including `genre`, tag writing, and fallback to `yt-dlp` `.info.json` sidecar metadata. Supports `mp3`, `flac`, `opus`, `m4a`, `ogg`, and `wav`; legacy `.webm` tracks are ignored.
- **SQLite WAL + FTS5 library (migrations v1–v4)** — Fast prefix search across tracks, artists, and albums with transactional backup/restore migrations, `track_lyrics` caching (v3), `yt_video_id` deduplication index (v4), and persistent `download_queue` CRUD.
- **Dynamic synced lyrics (Multi-API + local `.lrc`)** — Automatically cleans noisy YouTube/yt-dlp titles and searches free keyless HTTPS providers in order (**LRCLIB** → **NetEase Cloud Music** → **Karalyr** → **Lyrics.ovh**) plus local `.lrc` sidecars, caches results in SQLite for offline playback, and shows per-track `Lyrics` / `No lyrics` / `Fetching...` / `Failed to fetch` badges with per-row download buttons in Playlists, Search, Artists, and Genres.
- **Global app update & SHA-256 self-updater** — Checks GitHub Releases when Online, warns on older versions, and downloads + verifies (`SHA256SUMS.txt`) + applies updates in-app with `.bak` rollback.
- **First-run install wizard & uninstaller (Windows-first)** — Installs to your user directory (`%LOCALAPPDATA%\Programs\Rustune` on Windows) with Start Menu/Desktop shortcuts and Windows Add/Remove Programs (`--uninstall` / `rustune uninstall`), keeping user data in `%APPDATA%\Rustune` safe by default.
- **Persistent app data & auto-migration** — Library DB, settings, themes, `yt-dlp` binary, and default `downloads/` live in your OS user data directory (`%APPDATA%\Rustune` on Windows, `$XDG_DATA_HOME/rustune` on Linux), with automatic first-run migration from older portable folders.
- **YouTube import via verified `yt-dlp` sidecar** — Paste a track or playlist URL on the Downloads page. Rustune downloads `yt-dlp` from official GitHub Releases, verifies it against `SHA2-256SUMS`, keeps a `.bak` for rollback, enforces a 300s per-invocation timeout, deduplicates by `yt_video_id`, adds jitter for playlists > 50 tracks, and tags audio with `lofty`. Requires explicit consent and Offline Strict turned off (both fail-closed by default in `QueueConfig::default()`). No `ffmpeg` required.
- **Experimental YT Music cookie auth & sync** — Optionally store `music.youtube.com` / `.youtube.com` session cookies strictly in the OS Keyring (`SystemKeyringStore`, zero plaintext fallback) to sync private/authenticated playlists.
- **Portable playlists & hardened backups** — Export/import `.m3u8` playlists and `.musicbak` library backup/restore bundles from both CLI and GUI (with manifest path/symlink validation, `VACUUM INTO` WAL snapshots, and atomic staging restore).
- **Listening analytics** — Local play history, time summaries, Top Artists & Top Tracks charts, **Listening Clock** (24h UTC activity histogram), and **Current / Longest Daily Streak**.
- **Developer & Agent Skills** — 7 specialized guides bundled in [`.agents/skills/`](.agents/skills/) (`rustune-master`, `rust-best-practices`, `implement-and-optimize-realtime-audio`, `frontend-design`, `systematic-debugging`, `brainstorming`, `caveman`).

---

## Quick-Start

Requires Rust (stable toolchain) installed via `rustup`.

```bash
# Build, lint, and run all workspace tests
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Launch the liquid-glass GUI with hardware audio (Windows-first)
cargo run -p rustune-ui --features "gui,hardware-audio" --bin rustune-gui
```

### Importing from YouTube (optional)

1. Open **Downloads** (the download icon in the search bar) and accept the personal archiving notice.
2. Turn **Offline strict** off in the top bar. It is on by default and blocks all network access.
3. Click **Install yt-dlp** (or just import and it installs on first use). The binary is verified against the official `SHA2-256SUMS` and stored in `rustune_bin/`, which is git-ignored.
4. Paste a YouTube or YouTube Music link. Standard share URLs with `&` query parameters are accepted (for example `watch?v=...&list=...`); links with a video ID are imported as that single track, while `/playlist?list=...` links import the whole playlist. Only `https://` YouTube hostnames are allowed, and `yt-dlp` is always launched with argv (never a shell).

Downloads go to `downloads/` inside your Rustune data directory and are indexed automatically.

### CLI Commands (`rustune`)

Available on both Windows (`rustune.exe`) and Linux (`rustune`):

```bash
# Runtime diagnostics, glassmorphism/WCAG defaults & security guardrails
cargo run -p rustune-ui --bin rustune -- doctor

# Scan a local music folder into SQLite (WAL + FTS5)
cargo run -p rustune-ui --bin rustune -- scan --root ./music --db ./library.db

# Instant FTS5 prefix search
cargo run -p rustune-ui --bin rustune -- search --db ./library.db --query "lofi"

# Listening summaries, Listening Clock & Daily Streak
cargo run -p rustune-ui --bin rustune -- stats --db ./library.db

# Generate a Smart Shuffle order (artist separation default = 3)
cargo run -p rustune-ui --bin rustune -- shuffle --db ./library.db --min-sep 3 --seed 42

# Export / import M3U8 playlists
cargo run -p rustune-ui --bin rustune -- export-m3u8 --db ./library.db --playlist "Favorites" --out ./favorites.m3u8
cargo run -p rustune-ui --bin rustune -- import-m3u8 --db ./library.db --file ./favorites.m3u8 --name "Favorites"

# Backup / restore portable .musicbak library bundles
cargo run -p rustune-ui --bin rustune -- backup --db ./library.db --out ./rustune-backup.musicbak
cargo run -p rustune-ui --bin rustune -- restore --bundle ./rustune-backup.musicbak --db ./library-restored.db

# Validate a YouTube / YouTube Music URL and preview its sanitized filename
cargo run -p rustune-ui --bin rustune -- validate-url "https://music.youtube.com/watch?v=dQw4w9WgXcQ"

# Check GitHub Releases for a newer Rustune version (requires --online)
cargo run -p rustune-ui --bin rustune -- check-update --online

# Uninstall user-scoped Rustune binaries, shortcuts & registry entry (keeps data by default)
cargo run -p rustune-ui --bin rustune -- uninstall --yes
```

---

## Architecture Overview

Rustune is organized as an **8-crate Cargo workspace** keeping the core portable and isolating real-time audio from UI and async I/O:

| Crate | Purpose |
| --- | --- |
| `rustune-core` | Domain models, shared traits, configuration, error types |
| `rustune-audio` | `symphonia 0.6` decoder, optional `cpal 0.18` `PlaybackThread`, lock-free `ringbuf`, queue (**no `tokio`**) |
| `rustune-library` | SQLite (`rusqlite` + WAL + FTS5, migrations v1–v4), `lofty 0.26` scanner & tag writer, `.m3u8` & `.musicbak` |
| `rustune-downloader` | `yt-dlp` `SidecarManager` (300s timeout), strict URL validator, filename sanitizer, 3-parallel fail-closed queue |
| `rustune-sync` | Experimental YT Music cookie auth & domain-scoped session facade |
| `rustune-stats` | Play history, time summaries, top charts, Listening Clock & Streak, Smart Shuffle |
| `rustune-platform` | OS Keyring (`windows-native`, `linux-native` kernel `keyutils`, `apple-native`; zero plaintext fallback), `NoopMediaController` & `TrayState` |
| `rustune-ui` | `rustune` CLI binary, `rustune-gui` (`iced 0.14`) desktop app, synced lyrics, self-updater, install wizard |

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and [`CONTEXT.md`](CONTEXT.md) for diagrams and enforced invariants.

---

## Legal Disclaimer & Release Verification

Downloading content from YouTube may violate YouTube's Terms of Service and applicable copyright laws in some jurisdictions.

- The optional downloader feature is intended strictly for **personal archiving of content you have the right to download**.
- Rustune does **not** promote free music piracy and provides **no** redistribution, file-sharing, or server features.
- The `yt-dlp` binary is **never bundled** in this repository or its release archives. It is downloaded from official GitHub Releases only after you explicitly accept the first-run consent dialog and is verified with `SHA-256`.
- **Offline Strict mode** disables all outbound network access.
- Users are solely responsible for complying with laws and terms of service in their jurisdiction.

### Release Integrity & Windows SmartScreen Note

Pre-release / unsigned Windows builds may trigger a **Windows Defender SmartScreen** warning. Release artifacts are differentiated by target (**Windows x64 Desktop GUI + CLI** `.zip` vs **Linux x64 CLI-only** `.tar.gz`), and every release includes both `SHA256SUMS.txt` and GitHub artifact build provenance attestations (`actions/attest-build-provenance@v2`). Verify before running:

```bash
sha256sum -c SHA256SUMS.txt
gh attestation verify <archive-file> --repo ZxWyvern/Rustune
```

---

## Documentation

- [`CHANGELOG.md`](CHANGELOG.md) — Release history & `v0.2.0` release notes
- [`CONTEXT.md`](CONTEXT.md) — Concise project context & invariants
- [`docs/prd/PRD_v2.1.md`](docs/prd/PRD_v2.1.md) — Full Product Requirements Document
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — Workspace, threads, SQLite, portability
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — Phase 0–5 roadmap, platform parity & feature matrix (`F-01`–`F-28`)
- [`docs/WORKFLOW.md`](docs/WORKFLOW.md) — Branching, CI gates, releases, triage
- [`docs/benchmarks.md`](docs/benchmarks.md) — KPI & RAM tracking template
- [`docs/adr/`](docs/adr/) — Architecture Decision Records

## Contributing & Security

Contributions are welcome! Check [`CONTRIBUTING.md`](CONTRIBUTING.md), [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md), and look for issues labeled `good first issue`, `help wanted`, or `needs-design`. Please report vulnerabilities privately as described in [`SECURITY.md`](SECURITY.md).

## License

[MIT License](LICENSE) — Copyright © 2026 ZxWyvern / Schreina / Pandu.
