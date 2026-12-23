# Security Policy

## Supported Versions

Musictify is currently in active pre-`v1.0` development. Security fixes are applied to the latest `main` branch and the most recent tagged release.

## Reporting a Vulnerability

**Please do NOT report security vulnerabilities through public GitHub issues or discussions.**

Instead, use **GitHub Private Vulnerability Reporting** on this repository (Security tab → *Report a vulnerability*) and include:

1. A clear description of the issue and its potential impact.
2. Steps to reproduce (or a minimal proof of concept).
3. Affected crate(s), version/commit, and operating system.

Maintainers aim to acknowledge reports within **5 business days** and coordinate a fix before public disclosure.

## Security Model & High-Priority Areas

Musictify enforces the following invariants — violations are treated as security bugs:

- **Zero plaintext secrets:** Tokens and YT Music session cookies must live strictly in the OS Keyring (`keyring` crate). No fallback to JSON, TOML, SQLite, logs, or CLI arguments.
- **Strict cookie scoping:** Only `music.youtube.com` and `.youtube.com` cookies are kept; all other domains are discarded immediately.
- **No shell execution:** External sidecars (`yt-dlp`) are invoked only via `tokio::process::Command` with separate `.arg(...)` arguments — never `sh -c` or `cmd /C`.
- **URL allowlist:** Only `https://` URLs targeting official YouTube / YouTube Music hosts are accepted.
- **Path traversal protection:** Physical filenames use `yt_video_id`/hash; sanitized titles strip `..`, `/`, `\`, control chars, and Windows reserved names (`CON`, `NUL`, `COM1`, etc.).
- **Verified sidecar updates:** `yt-dlp` is never bundled; downloaded binaries are verified via `SHA-256` against official `SHA2-256SUMS`.
- **Supply chain:** `cargo audit` and `cargo deny check` run on every PR; `Cargo.lock` is committed.
