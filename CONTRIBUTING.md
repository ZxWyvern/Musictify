# Contributing to Musictify

Thanks for helping build Musictify! Whether you are fixing a typo, improving metadata normalization, writing tests, or tackling a feature, you are welcome here.

---

## 1. Local Setup & One-Command Verification

Prerequisites:

- Rust stable toolchain (`rustup`)
- Git

Clone and verify everything passes:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Try the MVP CLI:

```bash
cargo run -p musictify-ui --bin musictify -- doctor
```

## 2. Architecture Rules to Respect

Before submitting a PR, keep these workspace invariants intact:

- **`musictify-core`, `musictify-audio`, and `musictify-library` MUST NOT depend on `musictify-ui`.**
- **`musictify-audio` MUST NOT depend on `tokio`.**
- **No `sh -c` or `cmd /C`** anywhere in the codebase — use `tokio::process::Command` with separate `.arg(...)` calls.
- **No plaintext secrets** (tokens/cookies) in JSON, TOML, SQLite, logs, or error messages.
- **No bundled `yt-dlp`** binaries in commits or PRs.
- **Relative paths only** in `tracks.file_path` and `tracks.cover_path`.

See [`CONTEXT.md`](CONTEXT.md) and [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for details.

## 3. Code Style & Pull Request Workflow

1. Create a branch from `main`:
   - `feat/<topic>`, `fix/<topic>`, `docs/<topic>`, or `chore/<topic>`
2. Write unit/integration tests for new behavior (and negative security tests where relevant).
3. Format and lint cleanly:
   - `cargo fmt`
   - `cargo clippy --workspace --all-targets -- -D warnings`
4. Open a PR with a clear description of *what* changed and *why*.
5. Wait for CI checks (`fmt`, `clippy`, `test`, `cargo audit`, `cargo deny check`) to pass.

### Review Requirements

Changes touching the **real-time audio path**, **database migrations**, or **security boundaries** require maintainer review before merge.

For large architectural changes, please open an issue or short ADR under `docs/adr/` first.

## 4. Good Areas for New Contributors

- Metadata normalizer rules (`musictify-library`)
- UI themes, icons, and accessibility improvements (WCAG AA `4.5:1`)
- Documentation and translations (Indonesian / English)
- Unit tests and `good first issue` / `help wanted` items

## 5. Community Standards

Participation is governed by our [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md). By contributing, you agree that your contributions will be licensed under the project's [MIT License](LICENSE).
