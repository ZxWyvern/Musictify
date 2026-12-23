---
name: Feature request
about: Propose a new feature or enhancement aligned with Musictify's offline-first vision
title: "[Feature] "
labels: enhancement, needs-design
assignees: ""
---

## Problem / Motivation
What user problem does this solve? Does it fit Musictify's offline-first, zero-telemetry, native-performance principles?

## Proposed Solution
Describe the desired behavior, UX, or API.

## Scope & Priority
- **Related Feature ID (if any)**: (e.g. `F-01`..`F-28` from `docs/ROADMAP.md`)
- **Target Phase**: Phase 0 / 1 / 2 / 3 / 4 / 5 / Post-v1.0
- **Suggested Priority**: P0 / P1 / P2

## Alternatives Considered
Any alternative approaches or trade-offs you thought about.

## Impact Checklist
- [ ] Keeps audio thread isolated from async runtime / DB / network
- [ ] Respects Offline Strict Mode and zero-telemetry policy
- [ ] Compatible with MIT license and `deny.toml`
- [ ] Stays within the 250 MB active RAM budget (15k tracks)
- [ ] Requires an ADR in `docs/adr/`? (Yes / No)
