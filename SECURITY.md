# Security Policy

## Supported Versions

Rustune is currently in active pre-`v1.0` development. Security fixes are applied to the latest `main` branch and the most recent tagged release.

## Reporting a Vulnerability

**Please do NOT report security vulnerabilities through public GitHub issues or discussions.**

Instead, use **GitHub Private Vulnerability Reporting** on this repository (Security tab → *Report a vulnerability*) and include:

1. A clear description of the issue and its potential impact.
2. Steps to reproduce (or a minimal proof of concept).
3. Affected crate(s), version/commit, and operating system.

Maintainers aim to acknowledge reports within **5 business days** and coordinate a fix before public disclosure.

## Security Model & High-Priority Areas

Rustune enforces the following invariants — violations are treated as security bugs:

- **Zero plaintext secrets (fail-closed keyring):** Tokens and YT Music session cookies are stored strictly in the OS Keyring (`SystemKeyringStore` via `keyring` v3: `windows-native` Credential Manager on Windows, `linux-native` kernel `keyutils` on Linux, `apple-native` Keychain on macOS). If the OS keyring backend is unavailable, operations fail closed with `CoreError::KeyringUnavailable` — there is no fallback to JSON, TOML, SQLite, logs, or CLI arguments. (`InMemorySecretStore` is strictly for in-memory unit tests.)
- **Strict cookie scoping & ephemeral sync staging:** Only `music.youtube.com` and `.youtube.com` cookies are retained; all other domains are discarded immediately from memory. When invoking `yt-dlp` for authenticated playlist sync, cookies are staged to a temporary file solely for `--cookies` and deleted immediately after the subprocess completes.
- **No shell execution & bounded subprocess timeouts:** External sidecars (`yt-dlp`) and update/install helpers are invoked only via `Command` with separate `.arg(...)` arguments — never `sh -c` or `cmd /C`. `yt-dlp` runs with `kill_on_drop(true)` and a 300-second default timeout (`DEFAULT_YTDLP_TIMEOUT`).
- **Fail-closed download defaults & URL allowlist:** `QueueConfig::default()` starts with `offline_strict: true` and `consent_accepted: false`. Only `https://` URLs targeting official YouTube / YouTube Music hosts are accepted.
- **Path traversal & backup integrity protection:** Physical filenames use `yt_video_id`/hash; sanitized titles strip `..`, `/`, `\`, control characters, and Windows reserved names (`CON`, `NUL`, `COM1`, etc.). `.musicbak` imports enforce `contains_credentials == false`, reject `..`, path separators, unexpected filenames, and symlinks inside the bundle, and restore atomically via a migration-validated staging database.
- **Verified sidecar & self-updates:** `yt-dlp` is never bundled; downloaded binaries are verified via `SHA-256` against official `SHA2-256SUMS`. In-app self-updates verify release archives against `SHA256SUMS.txt` with `.bak` rollback.
- **Supply chain & release integrity:** `cargo audit` and `cargo deny check` are mandatory CI gates on every PR; `Cargo.lock` is committed. Tagged releases publish combined `SHA256SUMS.txt` checksums and GitHub artifact build provenance attestations (`actions/attest-build-provenance@v2`, verifiable with `gh attestation verify`).
