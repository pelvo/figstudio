---
branch: work/pr91-vector-region-fill-w6h6rt
pr:
title: Edit explicit vector region fills
---

## P1 — Renderer (`crates/render`)
- [x] Edit the explicit solid fill of an independently styled vector region and verify save and reopen on the public vector fixture.

## Progress

### 2026-12-24T021855Z pr91-vector-region-fill
- `set_vector_region_fill` replaces the selected region's existing paint list. In `vector.fig`, five network regions and their cached fill paths point to matching entries in `vectorData.styleOverrideTable`. The operation retains the style ID, inheritance marker, and both cached path lists.
- The integration test failed before the operation existed and caught cache invalidation before the path fields were retained. All 11 vector edit tests passed, including invalid inputs, a shared-style refusal, undo, redo, and `.fig` save and reopen. The macOS CLI renders show the selected region changing from red to cyan with identical alpha across the image.
- Adding a region override, splitting a shared style, and per-segment paint or stroke edits need public Figma before-and-after `.fig` files showing the style references, override entries, and cached path style IDs. Figma reopen and desktop controls were outside this check.
- Rust guidelines applied include M-CANONICAL-DOCS, M-PUBLIC-DEBUG, M-ERR-ERROR-TYPES, M-PANIC-IS-STOP, and M-INTEGRATION-TESTS.
