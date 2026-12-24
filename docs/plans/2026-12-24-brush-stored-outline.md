---
branch: HEAD
pr:
title: Count stored brush outlines as exact
---

## P1 — Renderer (`crates/render`)
- [x] Count complete stored brush outlines as exact, count generated brush fallback as approximated, and invalidate bound outlines when brush settings change.

## Progress

### 2026-12-24T023725Z brush-stored-outline
- Stored `strokeGeometry` now wins for brush strokes and is not counted as approximated when complete. Brush type and scatter setting edits clear cached outlines for strokes bound to that brush; changing a stroke brush is included in geometry invalidation.
- Checked: stored-outline test fails before renderer change (counter 1 vs expected 0); renderer stroke-style suite (14 passed), brush edit suite (4 passed), formatting, diff whitespace, CLI render of the local sample, and render image review.
- Not verified: full workspace check and full renderer/fig suites.
