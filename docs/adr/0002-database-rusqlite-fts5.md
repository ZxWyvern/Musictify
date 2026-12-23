# ADR-0002: SQLite Storage via `rusqlite` with WAL and FTS5

- **Status:** Accepted (confirmed during Phase 0)
- **Date:** 2026-12-21
- **Context:** PRD v2.1 §3.1, §6, §12.3

## Context

Musictify needs a fast, embedded, single-file local database (`library.db`) supporting 15,000+ tracks, instant prefix search (`< 20 ms` target / `< 50 ms` pass), concurrent reads/writes while downloading, and safe transactional migrations without requiring a server or external dependencies. The two main Rust options are `sqlx` (async) and `rusqlite` (synchronous C binding).

## Decision

Use **`rusqlite`** (with bundled SQLite + FTS5 enabled) configured with:

- `PRAGMA journal_mode = WAL;`
- `PRAGMA synchronous = NORMAL;`
- `PRAGMA cache_size = -16000;` (16 MB page cache)
- `PRAGMA foreign_keys = ON;`
- `tracks_fts` FTS5 virtual table over `title`, `artist`, `album`, and `genre`
- Versioned SQL migrations embedded in the binary, backed up to `library.db.bak.<version>` and applied inside a single transaction

## Consequences

- **Positive:** Zero async runtime coupling inside `musictify-library`; simpler FTS5 and PRAGMA configuration; deterministic, fast local queries; easy temporary database integration testing in CI.
- **Negative:** Blocking calls must be dispatched away from the UI/async hot path (e.g. `spawn_blocking` or dedicated worker) when queried from `tokio`.
