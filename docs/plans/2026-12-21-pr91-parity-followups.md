---
branch: work/pr91-main-replay
pr: 91
title: Editing parity follow-ups
---

## P0 — Decoder (`crates/fig`)
- [x] Resolve assigned slot content through the shared instance walker, inspector and picking paths.

## P1 — Renderer (`crates/render`)
- [x] Render rectangular START-aligned pattern fills and strokes using the resolved source.
- [x] Verify cyclic and missing sources are bounded and counted, and review the public thumbnail sheet.

## P3 — Desktop app (`apps/figstudio`)
- [x] Verify configured text export bounding boxes in PNG, JPEG and SVG.

## Progress

### 2026-12-21T024854Z pattern-source-resolution
- Figma's 50% and 100% pattern-spacing samples, including a 200% scaled tile, matched a gap equal to spacing times scaled tile size. A second Figma-authored sample showed slot assignments through a separate `isSlotContent` frame. The shared instance walker now resolves those children, including inspector paths; tests exercise rendered pixels, default slots and invalid assignments.
- The public fixture comparison found three additional Code Connect suggestions through assigned slots. The regression checks their identities and instance counts. Slot descendants with empty override keys use their own IDs. The renderer skips and reports layers with non-finite transforms.
- The thumbnail sheet was reviewed at quarter scale. Configured text bounds, slot path resolution, helper-frame exclusion, SVG tile pixels and cyclic pattern handling have focused tests. Other alignments, negative spacing, non-rectangular tiles and slot assignment authoring remain open.
