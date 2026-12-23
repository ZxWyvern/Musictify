# Rustune

An **offline-first**, Spotify-style desktop music player with **glassmorphism** aesthetics, built in **Rust**.

Play, organize, search, and analyze your local music collection completely offline with zero telemetry and zero audio stutter. When online, optionally import and archive playlists from YouTube Music via a user-consented, SHA-256-verified `yt-dlp` sidecar.

> **Repository:** <https://github.com/ZxWyvern/Rustune> · **Version:** `v0.1.7` · **Target Platform:** Windows 11 (Linux CLI available now; full Linux desktop port follows after `v1.0`) · **License:** [MIT](LICENSE) (Copyright © 2026 ZxWyvern / Schreina / Pandu)

---

## What Works Right Now (`v0.1.7`)

- **Liquid-glass GUI (`iced 0.14`)** — Frameless window with a custom title bar, translucent borderless panels, SVG icons, and a three-region layout: Your Library, main stage, and a toggleable Queue, plus a floating player bar. Run with `rustune-gui`.
- **Theme hot reload** — Toggle *Hot reload* in the top bar to create `rustune_theme.json`. Colors, glass opacity, and corner radii update live on save. Invalid edits are reported and the last valid theme stays active.
- **Hi-Fi audio path (`symphonia 0.6` + `cpal 0.18`)** — Lock-free ring buffer, dedicated `PlaybackThread`, 4-point Hermite resampling when the track rate differs from the output device (bit-matched passthrough otherwise), per-sample smoothed perceptual volume, click-free pause, instant flush on seek, and underrun telemetry on the *Listening* page. `rustune-audio` has zero `tokio` dependency.
- **Queue and playback** — Live seek bar, auto-advance with Off/All/One repeat, drag-and-drop queue reordering, and smart shuffle.
- **Playlists** — Create, rename, delete, open to see the tracks, play a whole playlist or a single track, and remove tracks. Deleting a track from Search removes it from the library, every playlist, and play history. Audio files on disk are never deleted. Destructive actions need a second confirm click.
- **Rich local metadata (`lofty 0.26`)** — Parallel folder scanning with normalized tags including `genre`, plus fallback to `yt-dlp` `.info.json` sidecar metadata. Supports `mp3`, `flac`, `opus`, `m4a`, and `ogg`; legacy `.webm` tracks are ignored because the native decoder has no Opus support.
- **SQLite WAL + FTS5 library (migrations v1-v3)** — Fast prefix search across tracks, artists, and albums with safe, versioned schema migrations, plus local `track_lyrics` caching.
- **Dynamic synced lyrics (LRCLIB + local `.lrc`)** — Automatically fetches timestamped lyrics when Online and caches them to SQLite for offline playback, with active-line highlighting, auto-scroll, and click-to-seek.
- **Global app update & SHA-256 self-updater** — Checks GitHub Releases when Online, warns on older versions, and downloads + verifies (`SHA256SUMS.txt`) + applies updates in-app.
- **First-run install wizard & uninstaller** — Installs to your user directory (`%LOCALAPPDATA%\Programs\Rustune` on Windows) with Start Menu/Desktop shortcuts and Windows Add/Remove Programs (`--uninstall` / `rustune uninstall`), keeping user data in `%APPDATA%\Rustune` safe by default.
- **Persistent app data & auto-migration** — Library DB, settings, themes, `yt-dlp` binary, and default `downloads/` live in your OS user data directory (`%APPDATA%\Rustune` on Windows), with automatic first-run migration from older portable folders so updates keep all your music and settings.
- **YouTube import via verified `yt-dlp` sidecar** — Paste a track or playlist URL on the Downloads page. Rustune can download `yt-dlp` from official GitHub Releases, verify it against `SHA2-256SUMS`, keep a `.bak` for rollback, and update it later. Audio is saved as native AAC/`m4a` by video ID (sources without a decodable AAC track fail with a clear error instead of silently falling back to `.webm`), and titles, artists, and durations are read from `yt-dlp` metadata. The Downloads page shows per-song progress with title, status, progress bar, bytes, speed/ETA, and per-item errors. Needs explicit consent and Offline Strict turned off. No `ffmpeg` required. GUI preferences (library roots, download folder, consent, Offline Strict) persist in `rustune_settings.json`.
- **Portable playlists & backups** — Export/import `.m3u8` playlists and full `.musicbak` library backup/restore bundles (CLI).
- **Listening analytics & smart shuffle** — Local play history, time summaries, top charts, **Listening Clock** (24h UTC activity histogram), **Daily Streak**, and artist-separated Smart Shuffle.
- **Developer & Agent Skills** — 7 specialized guides bundled in [`.agents/skills/`](.agents/skills/) (`rustune-master`, `rust-best-practices`, `implement-and-optimize-realtime-audio`, `frontend-design`, `systematic-debugging`, `brainstorming`, `caveman`).

---

## Quick-Start

Requires Rust (stable toolchain) installed via `rustup`.

```bash
# Build, lint, and run all workspace tests
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Launch the liquid-glass GUI with hardware audio
cargo run -p rustune-ui --features "gui,hardware-audio" --bin rustune-gui
```

### Importing from YouTube (optional)

1. Open **Downloads** (the download icon in the search bar) and accept the personal archiving notice.
2. Turn **Offline strict** off in the top bar. It is on by default and blocks all network access.
3. Click **Install yt-dlp** (or just import and it installs on first use). The binary is verified against the official `SHA2-256SUMS` and stored in `rustune_bin/`, which is git-ignored.
4. Paste a YouTube or YouTube Music link. Standard share URLs with `&` query parameters are accepted (for example `watch?v=...&list=...`); links with a video ID are imported as that single track, while `/playlist?list=...` links import the whole playlist. Only `https://` YouTube hostnames are allowed, and `yt-dlp` is always launched with argv (never a shell).

Downloads go to `downloads/` and are indexed automatically.

### CLI Commands (`rustune`)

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
| `rustune-library` | SQLite (`rusqlite` + WAL + FTS5, migrations v1–v3), `lofty 0.26` scanner, `.m3u8` & `.musicbak` |
| `rustune-downloader` | `yt-dlp` `SidecarManager`, strict URL validator, filename sanitizer, 3-parallel persistent queue |
| `rustune-sync` | Experimental YT Music cookie auth & incremental playlist sync |
| `rustune-stats` | Play history, time summaries, top charts, Listening Clock & Streak, Smart Shuffle |
| `rustune-platform` | OS media keys (SMTC/MPRIS), tray, OS Keyring (zero plaintext fallback) |
| `rustune-ui` | `rustune` CLI binary, `rustune-gui` (`iced 0.14`) desktop app, synced lyrics, self-updater, install wizard |

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and [`CONTEXT.md`](CONTEXT.md) for diagrams and enforced invariants.

---

## Legal Disclaimer

Downloading content from YouTube may violate YouTube's Terms of Service and applicable copyright laws in some jurisdictions.

- The optional downloader feature is intended strictly for **personal archiving of content you have the right to download**.
- Rustune does **not** promote free music piracy and provides **no** redistribution, file-sharing, or server features.
- The `yt-dlp` binary is **never bundled** in this repository or its release archives. It is downloaded from official GitHub Releases only after you explicitly accept the first-run consent dialog and is verified with `SHA-256`.
- **Offline Strict mode** disables all outbound network access.
- Users are solely responsible for complying with laws and terms of service in their jurisdiction.

### Windows SmartScreen Note

Pre-release / unsigned Windows builds may trigger a **Windows Defender SmartScreen** warning. Always verify release artifacts against the published `SHA256SUMS.txt` checksum file before running. Code signing will be considered once the project stabilizes.

---

## Documentation

- [`CONTEXT.md`](CONTEXT.md) — Concise project context & invariants
- [`docs/prd/PRD_v2.1.md`](docs/prd/PRD_v2.1.md) — Full Product Requirements Document
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — Workspace, threads, SQLite, portability
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — Phase 0–5 roadmap & feature matrix (`F-01`–`F-28`)
- [`docs/WORKFLOW.md`](docs/WORKFLOW.md) — Branching, CI gates, releases, triage
- [`docs/benchmarks.md`](docs/benchmarks.md) — KPI & RAM tracking template
- [`docs/adr/`](docs/adr/) — Architecture Decision Records

## Contributing & Security

Contributions are welcome! Check [`CONTRIBUTING.md`](CONTRIBUTING.md), [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md), and look for issues labeled `good first issue`, `help wanted`, or `needs-design`. Please report vulnerabilities privately as described in [`SECURITY.md`](SECURITY.md).

## License

[MIT License](LICENSE) — Copyright © 2026 ZxWyvern / Schreina / Pandu.
