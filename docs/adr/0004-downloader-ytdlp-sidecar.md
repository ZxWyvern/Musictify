# ADR-0004: YouTube Downloader via Verified `yt-dlp` Sidecar

- **Status:** Accepted
- **Date:** 2026-12-21
- **Context:** PRD v2.1 §2.2, §3.1, §4.2, §7.2, §10 (`R-01`, `R-08`)

## Context

YouTube frequently rotates stream signatures and cipher logic. A pure-Rust YouTube extractor breaks regularly and requires releasing a new Musictify binary every time YouTube changes. At the same time, bundling `yt-dlp` directly in the repository or installer increases legal exposure (`R-08`).

## Decision

Use **`yt-dlp` as an external sidecar process**, never bundled in the repository or installer:

1. **Consent gate:** Disabled until the user accepts the first-run legal disclaimer and consent dialog (`F-10`).
2. **Verified acquisition:** Download the official release binary from GitHub Releases over HTTPS on first use and verify its `SHA-256` against official `SHA2-256SUMS`, keeping the prior binary for rollback (`F-11`).
3. **Safe execution:** Invoke via `tokio::process::Command` with separate `.arg(...)` arguments — **never** `sh -c` or `cmd /C`.
4. **Input & path safety:** Validate `https://` scheme and official YouTube / YT Music hosts before invocation. Store audio files by `yt_video_id` rather than raw track title.
5. **Pure Rust extractor:** Kept strictly as an optional, experimental fallback — never the primary downloader path.

## Consequences

- **Positive:** Fast recovery from YouTube changes via verified sidecar updates without app releases; reduced legal/distribution risk; strong process isolation and easy timeout/kill cleanup.
- **Negative:** Requires first-run network download for users who enable the importer; RAM measurements must include the running `yt-dlp` child process toward the `250 MB` budget.
