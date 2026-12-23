## Summary
Briefly explain what this PR changes and why.

Related issue(s): #

## Type of Change
- [ ] Bug fix
- [ ] Feature (`F-__` in `docs/ROADMAP.md`)
- [ ] Refactor / chore
- [ ] Documentation / ADR
- [ ] Performance / benchmark
- [ ] Security / dependency update

## Architecture & Invariants Checklist
- [ ] **Dependency rule**: `musictify-core`, `musictify-audio`, and `musictify-library` do NOT depend on `musictify-ui`.
- [ ] **Audio thread isolation**: `musictify-audio` does NOT depend on `tokio` and never performs DB/network I/O on the audio callback thread.
- [ ] **Security & privacy**:
  - [ ] No `sh -c` or `cmd /C` shell invocation (direct `Command::new(...).args(...)` only).
  - [ ] No plaintext secrets; credentials go through OS Keyring (`SecretStore`) only.
  - [ ] No bundled `yt-dlp` binaries; URLs and filenames validated/sanitized.
  - [ ] Respects Offline Strict Mode and zero-telemetry policy.
- [ ] **Database safety** (if applicable): WAL mode preserved, versioned migration runs in a single transaction with `library.db.bak.<version>` backup, queries remain paginated.
- [ ] **UI / Accessibility** (if applicable): WCAG AA contrast (`>= 4.5:1`), OS-level Mica/Acrylic (no per-panel blur), Performance Mode respected.

## Verification
- [ ] `cargo fmt --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] `cargo deny check` / `cargo audit` (if dependencies changed)

## Maintainer Review Required For
Check if this PR touches any sensitive area (per PRD §12.2):
- [ ] Audio playback / ring buffer / seek path
- [ ] Database schema or migration runner
- [ ] Downloader sidecar / keyring / cookie filtering / security controls
- [ ] License or `Cargo.toml` dependencies
