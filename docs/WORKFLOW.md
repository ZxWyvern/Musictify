# Rustune Engineering Workflow

Long-term engineering practices for maintainers and contributors.

---

## 1. Branching & Pull Requests

- **`main` is protected:** No direct pushes; all changes arrive via Pull Request with green CI.
- **Branch naming:**
  - `feat/<short-topic>` — new features (reference feature ID, e.g. `feat/f08-fts5-search`)
  - `fix/<short-topic>` — bug fixes
  - `docs/<short-topic>` — documentation & ADRs
  - `chore/<short-topic>` — CI, deps, formatting
- **Small, focused PRs:** One logical change per PR. Changes to the **audio path**, **database migrations**, or **security controls** always require maintainer review.
- **Commit messages:** Conventional style (`feat(library): add FTS5 prefix search`, `fix(downloader): reject non-https URLs`).

## 2. CI Gates (Required Before Merge)

Every PR must pass:

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (`windows-latest` and `ubuntu-latest`)
4. `cargo audit` and `cargo deny check` (blocking CI gates)
5. Database migration tests against sample databases from prior schema versions (v1–v4)

## 3. Phase Gate Exit Criteria

Before opening the next phase on [`docs/ROADMAP.md`](ROADMAP.md):

1. All **P0** features for the current phase are implemented, tested, and merged.
2. Zero open **P0** bugs.
3. KPI and RAM measurements are updated in [`docs/benchmarks.md`](benchmarks.md) and meet pass thresholds (`0` stutter, `<= 250 MB` active RAM).
4. Changelog and any migration notes are written.
5. Tagged release is published with artifacts and SHA-256 checksums.

## 4. Architecture Decision Records (ADRs)

Significant technical decisions (crate choices, schema changes, UI toolkit lock, security boundaries) are proposed as a short ADR in `docs/adr/NNNN-short-title.md` **before** implementation:

- Status (`Proposed` / `Accepted` / `Superseded`)
- Context
- Decision
- Consequences (positive, negative, fallback triggers)

Existing ADRs: [`0001`](adr/0001-workspace-architecture.md) · [`0002`](adr/0002-database-rusqlite-fts5.md) · [`0003`](adr/0003-ui-iced-with-mica.md) · [`0004`](adr/0004-downloader-ytdlp-sidecar.md).

## 5. Release Tagging & Checksums

- Releases use **Semantic Versioning** (`v0.1.0`, `v0.2.0`, …, `v1.0.0`).
- Pushing a version tag triggers automated release builds: Windows x64 Desktop GUI + CLI (`rustune-<tag>-windows-x64-portable.zip`) and Linux x64 CLI-only (`rustune-<tag>-linux-x64.tar.gz`).
- Every release artifact is accompanied by a `SHA256SUMS.txt` checksum file, GitHub artifact build provenance attestations (`actions/attest-build-provenance@v2`), and release notes summarizing features, fixes, and migration steps.
- Unsigned Windows builds may trigger SmartScreen warnings; see the disclaimer in [`README.md`](../README.md).

## 6. `yt-dlp` Sidecar Update Policy

- The `yt-dlp` binary is **never** vendored into the repo or release installer.
- When YouTube changes break downloads (`R-01`), users update via the built-in verified auto-updater (HTTPS download from official `yt-dlp/yt-dlp` GitHub Releases + `SHA-256` verification against official `SHA2-256SUMS`, keeping the previous binary for rollback).
- Do not ship an emergency Rustune app release purely to bump `yt-dlp` unless the sidecar invocation flags or release URL format changed.
- Offline Strict mode skips all `yt-dlp` update checks.

## 7. Community Issue Triage

| Label | Meaning |
| --- | --- |
| `good first issue` | Small, well-scoped task ideal for first-time Rust contributors (normalizer rules, docs, icons, themes, tests) |
| `help wanted` | Open task where community PRs are actively welcome |
| `needs-design` | Requires UI/UX mockup, issue discussion, or ADR before coding starts |
| `P0` / `P1` / `P2` | Release priority matching PRD §4 |
| `security` | Security-sensitive area — handle privately via [`SECURITY.md`](../SECURITY.md) if exploitable |
