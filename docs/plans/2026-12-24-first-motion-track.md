---
branch: worker-motion-create
pr:
title: Create the first motion track
---

## Motion editing

- [x] Create the first track on a layer in a compatible document; exercise editing, playback,
      save, reopen, and undo.
- [ ] Expose the picker for an unanimated layer and verify it through the desktop UI.

## Progress

### 2026-12-24 first-motion-track

- Use the sole internal canvas when there are no tracks and the schema has the track node type;
  the existing transaction validation checks the remaining fields against the file's schema.
- The fig integration regression fails before the change; the first track survives save, reopen,
  undo, and player sampling after the change.
- Not verified: whether Figma itself accepts a first track without a stored timeline definition;
  figstudio's player derives its duration from the longest track.
