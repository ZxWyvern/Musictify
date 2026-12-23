# ADR-0001: Eight-Crate Cargo Workspace Architecture

- **Status:** Accepted
- **Date:** 2026-12-21
- **Context:** PRD v2.1 §3.2, §3.4

## Context

Rustune combines pure-Rust subsystems (domain models, audio playback, SQLite library indexing, statistics) with platform-specific integrations (SMTC/MPRIS, keyring) and a pragmatic external downloader (`yt-dlp` sidecar). Putting everything into one monolithic crate risks leaking UI or async (`tokio`) dependencies into the real-time audio path and makes a future Linux port costly.

## Decision

Split the repository into an **8-crate Cargo workspace**:

- `rustune-core` — shared models, traits, configuration, error types
- `rustune-audio` — decoder, lock-free ring buffer, queue manager, playback engine
- `rustune-library` — SQLite WAL + FTS5, migrations, scanner, metadata normalizer
- `rustune-downloader` — `yt-dlp` sidecar manager, URL validator, sanitizer, persistent queue
- `rustune-sync` — YT Music cookie auth & incremental sync
- `rustune-stats` — play history, summaries, top charts, Smart Shuffle
- `rustune-platform` — media keys (SMTC/MPRIS), tray, OS keyring
- `rustune-ui` — desktop shell & `rustune` binary

Enforced dependency invariants:

1. `rustune-ui` may depend on all other crates.
2. `rustune-core`, `rustune-audio`, and `rustune-library` MUST NEVER depend on `rustune-ui`.
3. `rustune-audio` MUST NEVER depend on `tokio`.

## Consequences

- **Positive:** Clean compilation boundaries, headless CI testing without audio/GPU hardware, portable core for Linux/macOS post-`v1.0`, guaranteed audio thread isolation.
- **Negative:** Slightly more boilerplate across crate boundaries (`Cargo.toml` wiring and trait definitions).
