# Third-Party Dependencies & Licenses

Musictify is licensed under the **[MIT License](LICENSE)** (Copyright © 2026 ZxWyvern / Schreina / Pandu).

All Rust dependencies are audited in CI via `cargo-deny` (`deny.toml`) and `cargo-audit` for license compatibility and known vulnerabilities.

## Core Rust Ecosystem & Stack

| Component | License | Role |
| --- | --- | --- |
| `tokio` | MIT | Async runtime for disk I/O, network, download queue (isolated from audio thread) |
| `symphonia` | MPL-2.0 | Pure-Rust audio decoding (Opus, MP3, FLAC, AAC/M4A, Ogg Vorbis) |
| `cpal` / `rodio` | Apache-2.0 | Cross-platform audio output callback (planned Phase 0 lock) |
| `ringbuf` | MIT / Apache-2.0 | Lock-free SPSC ring buffer for real-time audio |
| `lofty` | MIT / Apache-2.0 | Read/write audio metadata tags & cover art |
| `rusqlite` | MIT | Embedded SQLite with WAL and FTS5 |
| `keyring` | MIT / Apache-2.0 | OS Keyring integration (Windows Credential Manager / Linux Secret Service) |
| `rayon` | MIT / Apache-2.0 | Parallel local folder scanning |
| `clap` | MIT / Apache-2.0 | CLI argument parsing (`musictify` MVP binary) |
| `serde` / `serde_json` | MIT / Apache-2.0 | Serialization for config & open exchange formats |
| `thiserror` / `anyhow` | MIT / Apache-2.0 | Error handling |
| `url` | MIT / Apache-2.0 | Strict URL parsing and validation |
| `sha2` | MIT / Apache-2.0 | SHA-256 verification for sidecar binaries |
| `iced` / `window-vibrancy` | MIT / Apache-2.0 | Planned GPU desktop UI and Windows 11 Mica/Acrylic backdrop (Phase 0 spike) |

## External Sidecar (NOT Bundled)

| Tool | License | Notes |
| --- | --- | --- |
| `yt-dlp` | Unlicense | **Not bundled** in repository or installer. Downloaded optionally from official GitHub Releases after explicit user consent and verified via `SHA-256`. Invoked as a separate process. |

## UI Assets

Any icons, fonts, or visual assets added to Musictify must use permissive open licenses (e.g. MIT, Apache-2.0, SIL OFL, CC0) and be documented in this file before merge.
