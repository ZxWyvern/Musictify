# ADR-0001: Eight-Crate Cargo Workspace Architecture

- **Status:** Accepted
- **Date:** 2026-12-21
- **Context:** PRD v2.1 §3.2, §3.4

## Context

Musictify combines pure-Rust subsystems (domain models, audio playback, SQLite library indexing, statistics) with platform-specific integrations (SMTC/MPRIS, keyring) and a pragmatic external downloader (`yt-dlp` sidecar). Putting everything into one monolithic crate risks leaking UI or async (`tokio`) dependencies into the real-time audio path and makes a future Linux port costly.

## Decision

Split the repository into an **8-crate Cargo workspace**:

- `musictify-core` — shared models, traits, configuration, error types
- `musictify-audio` — decoder, lock-free ring buffer, queue manager, playback engine
- `musictify-library` — SQLite WAL + FTS5, migrations, scanner, metadata normalizer
- `musictify-downloader` — `yt-dlp` sidecar manager, URL validator, sanitizer, persistent queue
- `musictify-sync` — YT Music cookie auth & incremental sync
- `musictify-stats` — play history, summaries, top charts, Smart Shuffle
- `musictify-platform` — media keys (SMTC/MPRIS), tray, OS keyring
- `musictify-ui` — desktop shell & `musictify` binary

Enforced dependency invariants:

1. `musictify-ui` may depend on all other crates.
2. `musictify-core`, `musictify-audio`, and `musictify-library` MUST NEVER depend on `musictify-ui`.
3. `musictify-audio` MUST NEVER depend on `tokio`.

## Consequences

- **Positive:** Clean compilation boundaries, headless CI testing without audio/GPU hardware, portable core for Linux/macOS post-`v1.0`, guaranteed audio thread isolation.
- **Negative:** Slightly more boilerplate across crate boundaries (`Cargo.toml` wiring and trait definitions).
