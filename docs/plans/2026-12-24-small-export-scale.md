---
branch: work/pr91-export-z72lwa
pr:
title: Preserve small still export sizes
---

## P6 — Editing (plan in `docs/EDITING-PLAN.md`)
- [x] Check small still exports and slice sizes without changing preview scales.
- [x] Check PNG dimensions and PDF page sizes after saving and reopening export rows.

## Progress

### 2026-12-24T023636Z small-export-scale
- The three fit previews keep their 1% minimum. Still exports, including slices, accept
  smaller positive scales and keep at least one pixel on a nonempty short side.
- A 1000 × 500 frame saved with a width of 4 reopened and exported at 4 × 2 in PNG and
  PDF. Before the fix both measured 10 × 5. At 72 dpi the PDF page also measured
  2000 × 1000 points at 2× and 250 × 125 points at height 125.
- Rust 1.99 passed 29 desktop export tests and 32 CLI, renderer and MCP SVG tests.
  Workspace formatting and Clippy passed. Reviewed the thumbnail sheet at 1× for eight
  fixtures and 0.1× for the two large fixtures to stay within the image reader's limit.
- The 10 public fixtures have 35 export rows. All have `useAbsoluteBounds` off and none
  uses PDF. Non-text bounds and PDF bounds still produce a warning when requested.
  Verification needs paired Figma exports of a shadowed frame, an overflowing frame
  and a stroked shape with the flag off and on for PNG, JPG, SVG and PDF, plus an
  overflowing text layer for PDF.
