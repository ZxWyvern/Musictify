# Rustune

An **offline-first**, Spotify-style desktop music player with **glassmorphism** aesthetics, built in **Rust**.

Play, organize, search, and analyze your local music collection completely offline with zero telemetry and zero audio stutter. When online, optionally import and archive playlists from YouTube Music via a user-consented, SHA-256-verified `yt-dlp` sidecar.

> **Target Platform:** Windows 11 (Linux port follows after `v1.0`) · **License:** [MIT](LICENSE) (Copyright © 2026 ZxWyvern / Schreina / Pandu)

---

## Legal Disclaimer

Downloading content from YouTube may violate YouTube's Terms of Service and applicable copyright laws in some jurisdictions.

- The optional downloader feature is intended strictly for **personal archiving of content you have the right to download**.
- Rustune does **not** promote free music piracy and provides **no** redistribution, file-sharing, or server features.
- The `yt-dlp` binary is **never bundled** in this repository or its installers. It is downloaded from official GitHub Releases only after you explicitly accept the first-run consent dialog and is verified with `SHA-256`.
- **Offline Strict mode** disables all outbound network access.
- Users are solely responsible for complying with laws and terms of service in their jurisdiction.

### Windows SmartScreen Note

Pre-release / unsigned Windows builds may trigger a **Windows Defender SmartScreen** warning. Always verify release artifacts against the published `SHA256SUMS.txt` checksum file before running. Code signing will be considered once the project stabilizes.

---

## Architecture Overview

Rustune is organized as an **8-crate Cargo workspace** keeping the core portable and isolating real-time audio from UI and async I/O:

| Crate | Purpose |
| --- | --- |
| `rustune-core` | Domain models, shared traits, configuration, error types |
| `rustune-audio` | Lock-free ring buffer (`ringbuf`), queue manager, playback engine (**no `tokio`**) |
| `rustune-library` | SQLite (`rusqlite` + WAL + FTS5), safe migrations, parallel scanner, metadata normalizer |
| `rustune-downloader` | `yt-dlp` sidecar manager, strict URL validator, filename sanitizer, persistent queue |
| `rustune-sync` | Experimental YT Music cookie auth & incremental playlist sync |
| `rustune-stats` | Local play history, time summaries, top charts, Smart Shuffle |
| `rustune-platform` | OS media keys (SMTC/MPRIS), tray, OS Keyring (zero plaintext fallback) |
| `rustune-ui` | Desktop application & `rustune` MVP CLI binary |

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and [`CONTEXT.md`](CONTEXT.md) for diagrams and enforced invariants.

---

## MVP Quick-Start

Requires Rust (stable toolchain) installed via `rustup`.

```bash
# Build, lint, and run all workspace tests
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Inspect runtime status, glassmorphism/WCAG defaults & security guardrails
cargo run -p rustune-ui --bin rustune -- doctor

# Scan a local music folder into SQLite (WAL + FTS5)
cargo run -p rustune-ui --bin rustune -- scan --root ./music --db ./library.db

# Instant FTS5 prefix search
cargo run -p rustune-ui --bin rustune -- search --db ./library.db --query "lofi"

# View local listening statistics
cargo run -p rustune-ui --bin rustune -- stats --db ./library.db

# Generate a Smart Shuffle order (artist separation default = 3)
cargo run -p rustune-ui --bin rustune -- shuffle --db ./library.db --min-sep 3 --seed 42

# Validate a YouTube / YouTube Music URL and preview its sanitized filename
cargo run -p rustune-ui --bin rustune -- validate-url "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
```

---

## Documentation

- [`CONTEXT.md`](CONTEXT.md) — Concise project context & invariants
- [`docs/prd/PRD_v2.1.md`](docs/prd/PRD_v2.1.md) — Full Product Requirements Document
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — Workspace, threads, SQLite, portability
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — Phase 0–5 roadmap & feature matrix (`F-01`–`F-28`)
- [`docs/WORKFLOW.md`](docs/WORKFLOW.md) — Branching, CI gates, releases, triage
- [`docs/benchmarks.md`](docs/benchmarks.md) — KPI & RAM tracking template
- [`docs/adr/`](docs/adr/) — Architecture Decision Records

## Contributing

Contributions are welcome! Check [`CONTRIBUTING.md`](CONTRIBUTING.md), [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md), and look for issues labeled `good first issue`, `help wanted`, or `needs-design`.

## Security

Please report vulnerabilities privately as described in [`SECURITY.md`](SECURITY.md).
