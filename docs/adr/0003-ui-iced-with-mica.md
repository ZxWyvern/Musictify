# ADR-0003: UI Toolkit — Iced with Window-Level Mica (Dioxus Fallback)

- **Status:** Proposed (final lock at end of Phase 0 spike)
- **Date:** 2026-12-21
- **Context:** PRD v2.1 §3.3, §5, §8, §10 (`R-04`, `R-05`)

## Context

Musictify targets a `< 500 ms` cold start (`< 1 s` pass) and `130–200 MB` total active RAM (`250 MB` pass) on Windows 11 with a Spotify-style glassmorphism layout. WebView-based toolkits (e.g. Dioxus Desktop with WebView2) simplify CSS styling but add roughly `100–150 MB` RAM and `0.8–1.5 s` cold-start latency. Slint requires additional license review before adoption.

## Decision

Select **Iced** (GPU rendering via `wgpu`) combined with **`window-vibrancy`** for OS compositor **Mica** (primary) or **Acrylic** backdrop blur on Windows 11. In-app panels use lightweight semi-transparent overlays (`rgba(18, 18, 24, 0.65)`) rather than per-panel blur shaders.

To mitigate `R-04` and `R-05`:

- Include a **Performance Mode / Reduce Blur** toggle that disables Mica/Acrylic (and auto-activates if average FPS stays `< 45` for `5 s`).
- Keep **Dioxus (WebView2)** documented as the fallback toolkit if Mica integration or Iced widgets (virtualized lists, drag-and-drop) block Phase 1 for more than a few weeks.

## Consequences

- **Positive:** Native GPU rendering, lower RAM and faster cold start than WebView2, clean Rust-only stack aligned with MIT licensing.
- **Negative:** Smaller widget ecosystem and steeper contributor curve compared to HTML/CSS; requires explicit Phase 0 verification on Windows 11 discrete and integrated GPUs.
