---
branch: feat/editing-engine
pr: 91
title: feat(edit): complete the editing engine and its controls
---

## P6 — Editing (plan in `docs/EDITING-PLAN.md`)
Engine first (E0–E3), then the controls (U1–U8). Stacked on PR #90 (`feat/editing`).
- [x] E0 world geometry in `crates/fig`, groups as `FRAME resizeToFit`, group fitting pass (typed specs move to E1 with their ops)
- [x] E1 Group/Ungroup, Frame selection, Align, Distribute, Flip, Rotate pivot, Reorder
- [x] E1 fills/strokes as paint lists (solid, gradients, image), stroke style, effects list
- [x] E1 node-level typography
- [x] E2 component properties, variants, generic instance overrides
- [x] E2 styles (all kinds), variables (collections, modes, all types, binding)
- [x] E3 vertex editing, convert/flatten/outline stroke, N-operand exact booleans
- [x] E3 masks, layout grids, export settings, prototype reactions
- [x] U1 multi-selection model and box select
- [x] U2 canvas interaction (multi-move/resize, rotate handle, nudge, Alt-duplicate, snapping)
- [x] U3 right-click menus and shortcuts for every op family
- [x] U4 design panel sections and widget kit
- [x] U5 layers panel editing
- [x] U6 text editing on canvas
- [x] U7 components and assets UI
- [x] U8 vector edit mode, prototype and export UI

## Progress

### 2026-11-17T113000Z editing-engine-e0
- What changed and how it was checked: `edit::space` (Xform, world transform, layer bounds)
  agrees with the renderer's `absolute_transform` on every fixture node
  (`crates/render/tests/edit_space.rs`). `create_shape GROUP` writes a `FRAME` with
  `resizeToFit: true`, as Figma saves groups. `edit::groups::fit_groups` refits every group above a
  touched node after a batch or paste, inner first, keeping page positions, in the same undo
  entry (`crates/fig/tests/edit_groups.rs`; both behaviour tests seen failing with the change
  reverted). Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: that Figma reopens a group made here (no Figma run); groups with rotated or
  flipped children were reasoned, not tested.

### 2026-11-18T020000Z editing-engine-e1-arrange
- What changed and how it was checked: new ops `group`, `frame_selection`, `ungroup`, `align`,
  `distribute`, `flip`, `reorder` and a `pivot` on `rotate` (`compile_arrange.rs`); `reparent`
  now shares the placement helper. Engine tests in `crates/fig/tests/edit_arrange.rs` (page
  positions kept, z order, refusals, JSON forms), a pixel test in
  `crates/render/tests/edit_arrange.rs` (grouping draws the same, flip mirrors, align moves) and
  one MCP batch using every op (`apps/figstudio-mcp/tests/editing.rs`). Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed (a first run failed only because the
  build cache evicted rlibs mid-link).
- Not verified: align/distribute across layers with different rotated parents beyond the
  page-space maths; Figma reopening the results.

### 2026-11-18T040000Z editing-engine-e1-style
- What changed and how it was checked: `edit::specs` (PaintSpec solid/gradient/image, PaintPatch,
  EffectSpec, EffectPatch, TextLength, TypographyExtra). New ops `set_paints`, `add_paint`,
  `update_paint`, `remove_paint`, `move_paint`, `set_stroke_style`, `add_effect`,
  `update_effect`, `remove_effect`, `move_effect`; `set_effects` takes a full list; whole-node
  typography on `set_typography`. Editing a styled list detaches its style. The renderer
  restrokes a VECTOR from its network when its stored stroke geometry was dropped. Image "Crop"
  is stored as Figma's `STRETCH` (was an invalid `CROP`). Tests:
  `crates/fig/tests/edit_style.rs`, pixel tests `crates/render/tests/edit_style.rs` (gradient
  direction, dash gaps, drop shadow, vector restroke), one MCP batch; the vector restroke, the
  crop mapping and the run-clearing typography tests fail with their change reverted. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: Figma reopening edited paints/effects; image crop transforms and filters drawn
  by the renderer (stored only); per-side stroke weights on non-box shapes.

### 2026-11-18T060000Z editing-engine-e2-components
- What changed and how it was checked: `edit::component_props` and ops `add_component_prop`,
  `edit_component_prop`, `remove_component_prop` (drops bindings and instance assignments),
  `bind_component_prop` / `unbind_component_prop` (BOOL → visible, TEXT → characters,
  INSTANCE_SWAP → nested instance), `combine_as_variants` (a `FRAME isStateGroup` with VARIANT
  definitions and `variantPropSpecs`; names only for files whose schema has neither),
  `add_variant`; `set_instance_override` takes schema-checked `fields` and refuses structural
  ones. Tests `crates/fig/tests/edit_components.rs` (instances resolved through
  `resolve_instance`, the renderer's merge) on an old and a new schema, and an MCP batch; the
  binding removal, structural-field refusal and old-schema handling fail when reverted. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: Figma reopening a set or properties made here; NUMBER/COLOR and other newer
  property kinds (not offered yet).

### 2026-11-18T090000Z editing-engine-e2-design
- What changed and how it was checked: `edit::styles` (create from specs or a layer, update
  propagated to every user for fill, stroke, effect, grid and text styles, delete detaches with
  the look kept; text-style binding copies its text fields) and `edit::variables` (collections,
  modes add/rename/remove, COLOR/FLOAT/STRING/BOOLEAN variables with literal or alias values,
  rename, delete keeping users' values, `bind_variable` for radius, opacity, stroke weight,
  gaps, padding, size, font size, paragraph spacing, visibility and characters). Value and mode
  changes refresh bound layers in the same undo entry. Unhandled ops now fail instead of being
  ignored. Tests `crates/fig/tests/edit_design.rs` and an MCP batch; propagation, text-style
  fields, the refresh and alias-keeping fail when reverted. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: Figma reopening files with collections or styles made here; published
  (library) styles and variables are read-only to these ops.

### 2026-11-18T130000Z editing-engine-e3-vectors
- What changed and how it was checked: `edit::outline` (layer outlines as kurbo paths, stroke
  outlines with align/caps/joins/dashes, path → vector network) and `edit::vector_ops`. Ops
  `boolean_combine` on 2+ siblings (live: the group-fitting pass refits the box and recomputes
  the result when an operand changes; a text operand drops the stored result so the renderer
  draws the operands and counts it), `convert_to_vector` (shape's own vertex order),
  `flatten`, `outline_stroke`, `edit_vector_network`. Decision: exact curve booleans use
  `linesweeper` 0.5 (Linebender, MIT/Apache, no unsafe, on the kurbo 0.13 already in the
  tree); `i_overlay` was rejected because it flattens curves. The hand-rolled 16-segment
  boolean is removed. Fix: Exclude is stored as the file format's `XOR` (was `EXCLUDE`, which
  failed schema validation). Tests `crates/fig/tests/edit_vectors.rs` (areas on stored
  geometry), pixel test `crates/render/tests/edit_vectors.rs`, MCP batch; live refresh, XOR,
  vertex order and inside-stroke clipping fail when reverted. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed, plus `--test-one wasm32`.
- Not verified: Figma reopening booleans made here; outline of text (refused: needs fonts);
  vertex corner radii in networks.

### 2026-11-24T110000Z editing-engine-e3-proto
- What changed and how it was checked: `compile_proto.rs` ops `set_mask` (alpha, outline,
  luminance; clearing drops `maskType`), `set_layout_grids` (columns, rows, square grid; frames
  only; detaches a grid style), `set_export_settings` (png, jpg, svg, pdf by scale, width or
  height), `set_reactions` (triggers incl. after-timeout in seconds, navigate/overlay/swap/
  scroll-to/back/close/URL, transition, duration, easing; destinations must exist),
  `set_flow_start` (top-level frames only), `set_scroll_behavior`. Tests
  `crates/fig/tests/edit_proto.rs`, `crates/render/tests/edit_proto.rs` (the prototype player
  lists the flow and plays the link), MCP batch; four behaviours fail when reverted. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed incl. wasm32. The engine phase E0–E3 is
  complete.
- Not verified: Figma reopening reactions or grids made here; variable-driven reactions
  (set variable, conditionals) are not offered.

### 2026-11-27T010000Z editing-engine-u1-selection
- What changed and how it was checked: `Tab.also` holds the layers selected besides the
  primary `selection` (which every existing reader keeps using); `selected()`,
  `toggle_selected()`, `select_all_of()` and `prune_selection()` (after edits and undo).
  Shift-click adds or removes a layer; a marquee drag also selects the top-level layers it
  encloses (sections looked into, hidden and locked skipped) and keeps the region menu; ⌘A
  outside text editing selects the page's layers; delete and duplicate act on the whole
  selection in one undo step. The canvas outlines every selected layer and the box around
  them. The Live MCP snapshot carries every selected id (`list_tabs.selectionIds`,
  `get_selection.nodes`). kittest tests in `ui_multi_select_tests.rs` (real pointer and key
  events) each fail when their behaviour is reverted; existing copy/pick/marquee/menu tests
  pass. Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: the multi-selection outlines in a real window. (Correction, 2026-11-27: the
  computer-use run had driven the installed figstudio.app, to which the test build handed the
  file, not the new build; on a separately bundled build, accessibility clicks still carry no
  Shift.) Figma-style "touch" box select
  (this selects only fully enclosed layers).

### 2026-11-27T050000Z editing-engine-u3-menus
- What changed and how it was checked: `editor::commands` (one `EditCmd` per command, with
  label, enabled-for-selection and a single-batch `run`); `Action::Edit`; the Edit menu gains
  Group, Ungroup, Frame selection and Arrange (z-order, flip, rotate 90°), Align (six edges,
  distribute), Show/Hide, Lock, Create component, Detach, Boolean (four ops, flatten, outline
  stroke, use as mask) submenus. The canvas and layer-row right-click menus show Duplicate,
  Delete and the same items above the Copy items; a right-click on a selected layer keeps the
  selection, one on another row selects it. Rebindable shortcuts in a new "Arrange" section:
  Figma's defaults except group ⌥⌘G / ungroup ⇧⌥⌘G (⌘G is Find next here) and lock ⇧⌥L
  (⇧⌘L is Open Figma link); they wait while a text field has focus (⌥A types å). kittest tests
  in `ui_multi_select_tests.rs`; keep-selection, row select, the text-field guard and
  ungroup selecting its children fail when reverted; all 738 app tests pass. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: the submenus in the native macOS menu bar and the menus in a real window.

### 2026-11-27T090000Z editing-engine-u4a-design
- What changed and how it was checked: `editor::widgets` (number field with a scrubbing label,
  typed numbers and one-operator expressions, `Mixed` for differing values; colour row with
  swatch picker, draft-keeping hex and opacity) and `editor::design`: Position (six align
  buttons, X/Y, rotation, flip), Layout (W/H with aspect lock, clip content), Appearance
  (opacity, visibility, blend mode, corner radius with per-corner split), Fill and Stroke
  lists (top paint first; colour or gradient/image label, opacity, show/hide, remove, add in the
  title row; stroke position and weight), Effects list (blur, show/hide, remove; shadow offset,
  spread and colour). They replace the read-only Layout, Layer, Fill, Stroke and Effects
  sections; "Edit Layer" is now a collapsed "More" (rename, auto layout, text, components).
  Each control edits every selected layer as one undo step (scrubbing coalesces).
  `SetLayerProps` gains `proportions_locked`. kittest tests `ui_design_tests.rs`; editing
  every selected layer, Mixed, the aspect lock and top-first order fail when reverted; the
  shared test helper scrolls a control into view before clicking. Screenshot of a bundled
  build reviewed (section + buttons moved into the title row, "-0" fixed). Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: the colour picker popup and the blend menu opened in a real window; gradient
  stops and image settings are shown but not editable yet (U4b).

### 2026-11-27T120000Z editing-engine-u4b-sections
- What changed and how it was checked: `editor::design_more`: a name field; Auto layout ("+"
  adds Figma's default: vertical, 10 gap and padding, hug; direction, wrap, remove, gap, four
  paddings, alignment per axis, Fixed/Hug per axis); "In auto layout" (fill container,
  stretch, absolute) or Constraints for a child; Text (font, style, size, line height with an
  Auto hint, letter spacing, horizontal and vertical alignment, resizing, decoration, case,
  characters); Instance (reset, detach); Export (settings list, scale and format, an export
  button that runs the app's PNG/SVG export). The collapsed "More" block and
  `inspector_sections.rs` are gone. Title-row "+" buttons now clear the floating scroll bar
  (a click could land on the bar). kittest tests in `ui_design_tests.rs`; the export button,
  padding kept per side, the scroll-bar gap and the Constraints section fail when reverted.
  Screenshots of a bundled build reviewed: the gap icon follows the direction, the
  alignment/sizing/constraint menus got axis tags, and Auto line height no longer reads
  "Mixed". Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: the colour picker popup, the blend menu and the combo popups opened in a real
  window; the Auto line-height hint has no test (seen in a screenshot); the export button test
  covers PNG only.

### 2026-11-27T150000Z editing-engine-u2-canvas
- What changed and how it was checked: `editor::canvas_select` takes over the Select tool's
  gestures from `canvas_gizmos`: dragging moves every selected layer (an unselected one is
  selected once its drag starts; a top-level frame or section with layers still draws a box);
  Alt-drag moves copies (one undo step); the handles resize one layer along its own axes or
  several inside their page box (Shift or the aspect lock keeps the ratio); just outside a
  corner rotates about the centre (several about their shared centre; Shift: 15° steps);
  one rotated layer gets its own turned box; moves snap edges and centres to siblings and the
  parent frame within 5 points, with red guides and distances (⌘/Ctrl moves freely; Settings
  → Canvas → Snapping); arrow keys nudge by 1, Shift by 10. The inspector leaves a canvas
  gesture's undo step to the gesture (it sealed an Alt-drag midway when the copies became
  selected). Tests: `canvas_select_tests.rs` (box resize, snap, gaps, multi resize, shared
  rotation, the turned box) and `ui_canvas_gesture_tests.rs` (seven gestures driven frame by
  frame on the app); twelve reverts each fail. Screenshot of a bundled build: the turned box
  and handles on a rotated layer. Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: drags in a real window (computer use does not deliver drags to the background
  app; the UI tests drive them). Not done: resize does not snap; Alt-resize from the centre.

### 2026-12-02T001100Z editing-engine-rotated-multiselect-resize
- Non-uniform shared-box resize now applies the page-space affine transform to rotated layers,
  and resizes their geometry in the same atomic batch. Single-layer and axis-aligned multi-layer
  resize keep their existing behavior.
- The baseline left a rotated corner unmoved. All 13 canvas gesture tests passed, including
  all four rotated corners and one-step undo; the Rust 1.99.0 full gate passed. Ten public
  fixtures and both large fixtures were rendered and inspected.
- Not verified in the native app: modified clicks did not retain both selected layers, so the
  multi-selection resize gesture was not exercised there.

### 2026-11-27T180000Z editing-engine-u5-layers
- What changed and how it was checked: `layers_edit` and the rows in `panels.rs`: Cmd/Ctrl-click
  adds or removes a row, Shift-click selects the rows between the primary layer and the one
  clicked; double-click renames in place (Enter or clicking away keeps it, Escape drops it;
  the global Escape waits while a rename is open); eye and lock buttons on hover, and always
  on a hidden or locked layer; dragging rows reorders and reparents (top/bottom quarter of a
  container row: above/below, middle: inside at the top; below an open container: inside),
  several keep their order, never into themselves or an instance. `EditOp::Reparent` gains
  `keep_position` (opt-in, serde default false): the layer stays put on the page.
  Tests: `layers_edit_tests.rs`, `ui_layers_edit_tests.rs`, and an engine test in
  `edit_arrange.rs`; ten reverts each fail. Real window (bundled build): the eye-off and lock
  icons on a hidden, locked row; a double-click opens the name field and Escape keeps the
  name. Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: dragging rows in a real window (computer use cannot drag the background app).
  Not done: a collapsed frame does not open while hovered during a drag; no autoscroll at the
  list edges; rows do not drag in the filtered list.

### 2026-11-27T210000Z editing-engine-u6-text
- What changed and how it was checked: `text_edit`: in text mode on a plain text layer,
  typing and IME commits insert, Backspace/Delete remove whole characters, Enter breaks the
  line, arrows move (Shift extends; ⌘←/→, Home/End: line ends; ↑/↓: lines), ⌘A selects all,
  ⌘C/⌘X/⌘V use the text, Escape leaves the text; all as `SpliceText`, one undo step per
  typing run (a caret move ends it). These keys reach the text before the app's shortcuts
  (letters no longer pick tools, Backspace no longer deletes the layer). The caret is drawn
  and the IME output set. `Renderer::text_glyphs` (render, via `SystemFonts::carets`) lays the
  text out again when an edit dropped `derivedTextData`, so carets and hit tests keep working;
  text without stored glyphs now gets a caret where clicked instead of a whole selection.
  Line breaks end the cluster before them in `text_select`. The Design panel's Text section
  styles a selected range with `StyleTextRange` (font, size, line height, letter spacing,
  decoration, case). Tests: `text_edit_tests.rs`, `ui_text_edit_tests.rs`, the updated
  `ui_text_select_tests.rs`; nine reverts each fail. Real window (bundled build): typing
  appended to a text layer on the canvas and in the panel. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: the caret drawing and the IME candidate window in a real window. Not done:
  word-wise moves (⌥←/→) and double-click to select a word; with a range selected the panel
  shows the layer's values, and a range's fill colour is not wired; text inside instances
  stays read-only.

### 2026-11-28T000000Z editing-engine-u7-components
- What changed and how it was checked: fig `component_props::{component_props,
  instance_props}` read a component's or instance's properties (values, variant options) and
  `Tokens` gains `collections()`/`styles()`. Design panel: Instance (swap the main component,
  go to it, variant drop-downs, boolean/text/instance-swap values, reset, detach), Component
  properties (rename, default, remove; add boolean/text/swap; add a variant), Combine as
  variants for several components, and Component property bindings (visibility, text, swap)
  for a layer inside a component. Sidebar: a Layers | Assets switch; Assets lists components
  (click: place in the middle of the view; drag onto the canvas), styles (click applies; a
  colour style with Shift goes to the stroke) and variables (a table per collection with a
  column per mode: edit values, rename, delete, add variables, modes and collections), built
  once per document revision. Tests: an engine test in `edit_components.rs`,
  `assets_tests.rs`, `ui_components_tests.rs`; ten reverts each fail; the accessibility test
  caught the new tab labels without a focus ring (fixed). Real window (bundled build): the
  Assets tab, an instance's section, the variables table (columns widened after a look).
  Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: dragging a component onto the canvas in a real window; the colour picker
  popups. Not done: a dropped component lands on the page, not in the frame under the
  pointer; aliases are shown read-only; no variable binding on layer fields; text, effect
  and grid styles have no preview; creating a style from the selection.

### 2026-11-28T030000Z editing-engine-u8a-vectors
- What changed and how it was checked: `editor::vector_edit`. Vector edit mode (double-click
  a vector, or Enter): drag points and the selected point's curve handles (a straight point's
  handles sit on it and are hidden, so it stays draggable); Delete removes a point, arrows
  nudge it (Shift: 10); Enter, Escape or a click away leaves; canvas clicks do not pick other
  layers meanwhile. Pen tool (P): click adds a point, dragging pulls out mirrored handles,
  clicking the first point closes the path (with a region), Enter or Escape finishes it
  open, another tool keeps what was drawn; one undo step; a 1 pt black centred stroke, no
  fill. fig: `EditVectorNetwork` refits the layer to its curves (size and transform, the
  network re-expressed in layer units) so nothing moves on the page. Tests:
  `vector_edit_tests.rs`, `ui_vector_tests.rs`, an `edit_vectors.rs` refit test; ten reverts
  each fail (two tests strengthened after a revert passed). Real window (bundled build): the
  points of a logo vector in edit mode, the Pen tool in the toolbar. Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed.
- Not verified: dragging points in a real window (computer use cannot drag the background
  app). Not done: adding a point on a segment; Alt-dragging a straight point into a curve;
  the pen's new layer is sized to its points, not its curves. U8 stays open (U8b: boolean and
  mask buttons, prototype).

### 2026-11-28T060000Z editing-engine-u8b-prototype
- What changed and how it was checked: fig `reactions_of` reads stored reactions back as
  specs, `None` when one holds several actions or an unknown kind, so the panel never
  rewrites (and loses) what it cannot say. Design panel: Boolean & mask (union, subtract,
  intersect, exclude; mask with the bottom layer; mask type; stop masking) and Prototype
  (add and remove interactions; trigger, delay, action, destination or link, animation,
  duration; flow start with its name; overflow scrolling; position when scrolling; a
  read-only note for interactions it cannot edit). The canvas draws the selected layer's
  connections between the sides facing each other, with an arrow. Tests: an `edit_proto.rs`
  round trip and `ui_proto_tests.rs`; eleven reverts each fail (the add test strengthened
  after a revert passed). Real window (bundled build): the Prototype section and a
  connection to a frame on the left (first drawn looping across the canvas; fixed). Gate:
  `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed. With this the controls phase
  (U1–U8) is done.
- Not verified: the drop-down popups in a real window. Not done: dragging out a connection on
  the canvas; overlay settings (position, close when clicking outside); choosing the easing
  in the panel (a written easing is kept).

### 2026-11-28T120000Z editing-engine-real-window-qa
- What changed and how it was checked: a real-window pass on a bundled build, with slow
  window-scoped drags from a native automation driver (computer use sent drags too fast for
  the app to see the button held). Launched directly with a fresh HOME and a copy of a public
  fixture, so no saved workspace was read. Seen working: move and Alt-drag copy (each one undo
  step), Shift-resize keeping a square, Shift-rotate snapping to 45°, a box select of two
  layers then moving both (one undo), snapping a move to a neighbour's edge, a row dragged
  into a frame keeping its page position and a sibling reorder (each one undo), a component
  dragged from Assets onto the canvas, a vertex dragged in point edit mode (the box grows to
  fit), the blend menu, the colour picker, and the text caret at high zoom.
  Fixed from what it showed, each with a test that fails when its fix is reverted:
  - Layers listed rows bottom first (they now follow paint order, reverse stacks included),
    and drops into a reverse-stack frame land where the line shows.
  - A group (a fit-to-content frame) offered Clip content, Auto layout and Overflow
    scrolling, and its children "When scrolling".
  - Closing a pen path with a real click (press and release in separate frames) let the
    release pick the frame under it, so the new path lost the selection.
  Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed (a first run ran out of disk in
  the tests; rerun after clearing build caches).
- Not verified: Japanese IME candidate placement (the automated input arrived as Latin
  text); snapping guides and distance labels mid-gesture; the final reverse-stack drop
  adjustment in a real window (unit test only). Seen but left: a vertex can be dragged
  outside a clipping parent.

### 2026-11-30T120000Z editing-engine-real-window-qa-2
- What changed and how it was checked: a second real-window pass on a bundled build (fresh
  HOME, a public fixture plus a test-made reverse-stack frame, slow window-scoped drags from a
  native automation driver). Two bugs found and fixed, each with a test that fails when its fix
  is reverted:
  - The canvas went blank during a drag: every drag tick is an edit, which gives the document
    a new number with no rendered tiles yet. The last complete picture now stays drawn under
    the edited document's tiles until they arrive, as Preview already did for its states.
  - A vector point drag took two undos: the inspector sealed the undo step when egui marked
    the canvas as dragged, after the drag's first edit. It no longer seals during a vector
    gesture.
  Seen working in the window, each undone by one ⌘Z: a row dragged to the top of a
  reverse-stack frame (paints in front, list and canvas agree), a snapped move (guide and
  distance label captured mid-drag), Shift-resize (square and 3:2), Shift-rotate to 45°, a
  component dropped from Assets, blend mode, a colour from the picker, typing at the canvas
  caret, and a vector point drag (all four bounds restored exactly).
  Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` passed on this source, run as the lint
  half, the release slice and the test half with task-owned target directories (the disk
  filled on single runs).
- Not verified: the input method's candidate window at the canvas caret. Japanese composition
  showed (marked text) in the Design panel's text field only.

### 2026-12-01T000000Z editing-engine-rebase-on-pr90
- What changed and how it was checked: the branch was rebased onto PR #90's head (`933e45d`).
  The 20 commits were replayed as they were, followed by one commit that reconciles the code
  where the two branches overlapped:
  - Booleans: #91's exact curve booleans keep #90's input checks. A shape is refused if its
    coordinates are not finite or don't fit in f32, or if it is a frame with children. A
    boolean with a stroke or a corner radius still refuses to recompute. The old
    `{operation, a, b}` request form is still accepted: `a` stays the bottom layer and only
    its fill is copied. A new `ordered` field (only written when true) records this.
  - Edits in a batch: groups now refit once, after every op in the batch has run. Refitting
    between ops moved the group's origin, so later ops in the same batch landed in the wrong
    place. Booleans still recompute after each op. Rotating about the centre keeps scale,
    shear and mirroring. The `fit_groups` path was removed because it skipped #90's boolean
    checks.
  - Text: drawing and carets share one layout pass, keeping #90's per-run fills and
    decorations.
  - App: #90's hit testing, drag anchoring, focus guards and undo boundaries apply to #91's
    canvas gestures and Design panel. The native ⌘V shortcut for HTML-only clipboards is
    still deferred, as decided on #90.
  #90's regression suites were updated for #91's new op fields and pass (98 tests in 11
  suites). The full repository gate passed on Rust 1.99.0 after the group origin fix. All ten
  public fixture renders were inspected alongside their stored thumbnails. The two large
  community fixtures were rendered at quarter scale.
- Not verified: the 20 replayed commits were not built or tested one by one; only the final
  head was. No real-window pass was done after the rebase.

### 2026-12-01T021512Z editing-engine-centred-resize
- Alt-resize keeps the starting centre for a single layer or a multi-selection. Shift and
  the single-layer aspect lock still constrain proportions. Both new gesture tests failed
  on the rebased app and passed after the change. All 22 focused canvas tests passed.
- In the macOS release app, an Option-drag widened a test rectangle from 180 to 205 while
  its centre stayed at (190, 170). One Command-Z restored its original position and size.
  Multi-selection with Shift was checked in the gesture harness. The full repository gate
  passed on Rust 1.99.0, and all ten public fixture renders were inspected.

### 2026-12-01T030000Z editing-engine-resize-snapping
- Resize handles snap to sibling and parent guides. The resize follows the handle's axes,
  keeps the opposite edge or Alt centre anchored, and respects Shift and the aspect lock.
  Command or Control bypasses snapping, as does the Canvas setting.
- The two new gesture tests failed before the change. All 26 focused canvas tests passed,
  including the rotated-handle and aspect tests. The full gate passed on Rust 1.99.0, and
  all ten public fixture renders were inspected.
- In the macOS release app, a rectangle at X 100 snapped to a neighbour at X 340, making
  its width 240. One Command-Z restored width 180 at the same position. Live guide
  pixels were not captured during the drag; guide coordinates were checked in tests.

### 2026-12-01T040000Z editing-engine-component-drop
- Dragging a component from Assets places the instance in the deepest frame under the pointer.
  The placement uses the frame’s local coordinates. Clicking an asset still places it on the page.
- The app test reproduced placement on the page before the fix. It now checks the rotated
  nested parent, the page-space centre, and one-step undo. All seven focused tests and the full
  Rust 1.99.0 gate passed. All ten public fixture renders were inspected.
- In the macOS release app, the dropped instance appeared under the rotated nested frame in
  the canvas accessibility tree. One Command-Z removed the instance. The live check covered
  a regular frame. Placement in Auto Layout uses the existing layout solver.

### 2026-12-01T034151Z editing-engine-layers-autoscroll
- Holding a dragged row near either vertical edge scrolls the Layers list. The speed follows
  the pointer’s distance into the edge zone. Releasing outside the viewport cancels the drop.
- The Layers gesture test failed before the change and now checks both edges and an unchanged
  document revision after the outside release. All 12 focused Layers tests and the full gate
  passed on Rust 1.99.0.
- In the macOS release app, dragging near the bottom scrolled the 48-row fixture down and
  dragging near the top returned it to the start. Both releases were outside the list. The
  accessibility tree kept all rows in their original order and no undo entry appeared.

### 2026-12-01T035212Z editing-engine-layers-open-on-hover
- Holding a row over the centre of an eligible collapsed container for 500 ms opens it.
  Leaving the target resets the timer. Opening changes the Layers list and leaves the document
  and undo history untouched.
- The expansion assertion failed before the fix. All 13 focused Layers tests and the full
  Rust 1.99.0 gate passed, including the timer reset and one-step drop undo.
- In the macOS release app, a drag opened a frame and revealed its child before an outside
  release canceled the drop without an undo entry. A subsequent drop was undone in one step.

### 2026-12-01T042603Z editing-engine-filtered-layers-drag
- Dragging works in the filtered Layers list. Targets use the full document hierarchy, so
  layers omitted by the filter keep their relative order. The filtered list stays flat.
- The reorder assertion failed before the fix. All 14 focused Layers tests and the full
  Rust 1.99.0 gate passed, including one-step undo.
- In the macOS release app, dragging a matching row above the other result reordered both
  in the full list after clearing the filter. The omitted sibling was preserved, and one
  Command-Z restored the original order. Native verification covered sibling reorder.

### 2026-12-01T044740Z editing-engine-word-caret
- Option on Mac and Control on other platforms move the canvas text caret by Unicode word.
  Shift extends the selection. The editor uses the existing Unicode segmentation library.
- Native testing exposed an undo crash when restored text put the old caret offset inside a
  multibyte character. The app now repairs selection offsets after edits and undo or redo.
- Both regressions failed before their fixes. All 33 focused text tests and the full Rust 1.99.0
  gate passed. The macOS release app verified Option-Left insertion, Shift-Option-Left word
  replacement, and undo of both. The Control chord was verified in the app harness.

### 2026-12-01T050600Z editing-engine-double-click-word
- In text mode, double-click selects the Unicode word under the clicked glyph. The first
  double-click enters text mode. Selection ends the typing run so replacing the word has
  its own undo entry.
- The gesture failed with an empty selection before the fix. A second regression caught
  the replacement undo rolling back earlier typing. All 35 focused text tests and the full
  Rust 1.99.0 gate passed. The gesture harness verified selection, replacement and undo.
- Native pointer automation reached the text caret but did not confirm the second click
  pair, so live word selection remains unverified.

### 2026-12-01T053644Z editing-engine-text-range-fill
- The Fill hex field and picker apply a solid fill to the selected characters. The layer
  fill and unselected characters keep their existing paints. A range with different fill
  lists displays Mixed with a blank hex field.
- The baseline changed the base fill and failed the range assertion. The fixed test covers
  the unchanged base fill, the run override, the Mixed display and one-step undo. All 35
  text and Design-focused tests and the full Rust 1.99.0 gate passed.
- In the macOS release app, using the picker coloured only the selected word. One Command-Z
  restored its original colour. The hex field was verified in the app harness.

### 2026-12-01T055548Z editing-engine-selected-run-typography
- The Text panel reads run-capable typography from the selected characters. Font family,
  style, size, line height, letter spacing, decoration and case show Mixed by property when
  values differ. Alignment, resizing and text content still read from the layer.
- The baseline showed the layer size instead of the selected run size. All 36 focused tests
  and the full Rust 1.99.0 gate passed. Invalid or missing run IDs fall back to layer values.
- In the macOS release app, layer selection showed Regular and 28. The styled word showed
  Bold, size 40 and line height 50. Selecting both words showed Mixed for all three fields.

### 2026-12-01T061724Z editing-engine-instance-text
- Canvas typing inside an instance writes a character override on its nested path. The main
  component and sibling instances keep their text. A typing run shares one undo entry.
- Resolved text paths regenerate carets after stored glyphs become stale. Undo clamps the
  range to the restored text. Shift-Enter still navigates to the parent inside an instance.
- The baseline ignored typing. All 54 focused tests and the full Rust 1.99.0 gate passed.
  Tests exercised a saved and reopened override, sibling and component isolation, and undo.
- In the macOS release app, editing the first instance updated only its text. One Command-Z
  restored it. This slice implements character overrides. Range styling stays on plain layers.

### 2026-12-01T090510Z editing-engine-option-split-segment
- In vector edit mode, Option-click splits the nearest segment within the handle hit distance.
  Double-click still enters edit mode or drills into the current selection. The split keeps the
  straight or cubic path, appends the point and second half, and preserves fill-loop traversal.
- The Option-click regression failed with the handler removed. Seven vector gesture tests,
  eleven engine and renderer tests, and the full Rust 1.99.0 gate passed. The tests check one
  undo, both fill-loop directions and sampled cubic geometry. All ten fixture renders were inspected.
- The macOS release app reached vector edit mode. The native input service stopped before
  the insertion could be verified. The gesture and undo are covered by the app harness.

### 2026-12-01T101009Z editing-engine-option-bend-vertex
- In vector edit mode, Option-drag at a straight vertex pulls out handles and leaves the
  vertex anchored. A simple interior point gets opposite handles, an endpoint gets one,
  and a branched junction is left unchanged. Each drag is one undo step.
- The baseline moved the point and failed the anchor assertion. All eleven focused vector
  tests and the full Rust 1.99.0 gate passed. All ten fixture renders were inspected.
- In the macOS release app, Option-drag curved the edges around the anchored tip. One
  Command-Z restored the straight edges. Endpoint and junction cases were checked in tests.

### 2026-12-01T140200Z editing-engine-pen-curve-bounds
- New Pen paths fit the actual curve extrema. Rebasing the network keeps the vertices in
  the same page positions. Creating and styling the path is one atomic undo entry.
- The old code missed the curve origin and could leave an empty layer after a rejected path.
  Both cases failed before the fix. The closed-curve regression now checks the calculated
  cubic minimum. All 13 focused vector tests and the full Rust 1.99.0 gate passed.
- All ten public fixture renders were inspected. In the macOS release app, a new open path's
  box reached the curve between the endpoints. One Command-Z removed the entire path.

### 2026-12-01T141952Z editing-engine-drag-prototype-connection
- A selected layer has a canvas connection handle. Dragging previews the connection and
  dropping on an eligible frame appends On Click → Navigate in one undo step. Invalid targets
  leave the document and selection unchanged. Unreadable actions keep the handle hidden.
- The baseline drag created no reaction. All 21 focused prototype and canvas tests and the
  full Rust 1.99.0 gate passed.
- In the macOS release app, dragging from the source to the destination produced a visible
  connection and the expected panel settings. One Command-Z removed it. The native check
  covered editing the connection.

### 2026-12-01T143536Z editing-engine-prototype-easing
- Animated interactions offer Default, Linear, Ease in, Ease out and Ease in and out.
  Changing the choice preserves the other reaction settings and is one undo step.
- The missing chooser failed the baseline test; all ten focused prototype tests and the
  full Rust 1.99.0 gate passed. The test checks saving, reopening and undo.
- In the macOS release app, Ease in and out appeared after selection, and one Command-Z
  restored Default. The preview's playback of easing was not verified.

### 2026-12-02T000339Z editing-engine-prototype-overlay-settings
- A destination frame's Prototype section exposes overlay placement and outside-click
  dismissal. Each control updates only its field and takes one undo step. The shared
  `set_overlay_settings` operation preserves existing coordinates and incoming reactions.
- The overlay position control was missing on the baseline. Four engine and eleven
  prototype UI tests passed, covering invalid edits, coordinate preservation, save/reopen
  and undo. The full Rust 1.99.0 gate passed.
- In the macOS release app, the overlay destination showed Top left with dismissal checked.
  One Command-Z cleared the checkbox and a second restored Center. Manual coordinate editing
  and overlay playback were outside this check.

### 2026-12-02T024619Z editing-engine-layer-variable-binding
- The Design panel binds compatible number, boolean, or text variables to supported fields on
  a single selected layer. It uses the cached Assets catalog and shows the collection with
  each variable name. Unbinding keeps the resolved value.
- The opacity picker was missing on the baseline. All six focused component tests passed,
  including save/reopen and separate undo steps for binding and unbinding.
- In the macOS release app, binding opacity changed 100% to 40%, unbinding kept 40%, and two
  Command-Z presses restored the binding and then the original 100%. The full Rust 1.99.0
  gate passed after rebuilding the missing build artifacts.

### 2026-12-02T043338Z editing-engine-variable-mode-aliases
- Each variable mode in Assets can point to a compatible variable from a local collection.
  Choosing Use literal value stores the value resolved in that mode and keeps the other modes intact.
- The baseline lacked the alias chooser. All seven focused component tests passed. The pointer
  test opened the picker in a widened sidebar, saved and reopened the alias, rejected a circular
  reference, converted the alias to a literal, and undid the conversion.
- The full Rust 1.99.0 gate passed. In the macOS release app, Light displayed the alias,
  converting it produced the resolved value while Dark stayed unchanged, and one Command-Z
  restored the alias. Save/reopen was covered by the focused test.

### 2026-12-02T062600Z editing-engine-create-styles
- Assets offers Fill, Text, Effect and Grid style creation for one selected layer when it
  has the relevant properties. Styles use the layer name and kind; creation is one undo step.
- The fill control was absent on the baseline. Eight focused component tests and the full
  Rust 1.99.0 gate passed. The regression checks the copied paints, save/reopen and undo.
- In the macOS release app, creating a fill style added it to Assets and one Command-Z removed
  it. Text, effect and grid creation were not separately checked in the native app.

### 2026-12-02T064224Z editing-engine-style-previews
- Assets shows stored text font and size, the first effect and radius, or grid pattern and
  size/count below each style; additional entries are counted. Apply controls remain available.
- The text preview was missing on the baseline. All nine focused component tests and the
  full Rust 1.99.0 gate passed. The test covers text, blur and square-grid summaries.
- The macOS release app displayed all three summaries in the Assets list. The preview describes
  stored settings; it does not render a sample of the actual font, effect or grid.

### 2026-12-02T071705Z editing-engine-figma-and-ime-verification
- Generated an edited copy of a public fixture with the fig decoder/writer at `b71cd67`.
  It contains a new text layer, a layout grid, and local text, effect and grid styles.
  Verified the file hash and a byte-identical figstudio CLI reopen and resave. Figma Desktop
  displayed its import location picker, but Select stayed disabled with Drafts focused. The
  same step blocked an unedited public fixture. Import and reopening in Figma remain unverified.
- With the Japanese input source active in the macOS release app, automated keys produced
  Latin text in the canvas editor. The Design panel text field showed Japanese composition
  and accepted the converted text with the same input source. No canvas candidate window was
  observed. The test run restored the original keyboard input source.
- All eight focused text-editing tests passed. The harness checks that the caret is inside
  the canvas, preedit leaves the document and undo history intact, and the Japanese commit
  inserts the converted text in one undo step. The Rust 1.99.0 gate passed in slices: lint,
  accessibility and release; workspace, GPU and MCP tests; then npm, browser-font and wasm.
  A first npm run timed out in launcher signal tests; all 12 npm tests passed on rerun.

### 2026-12-08T023622Z editing-engine-figma-import-session-id
- Figma Desktop imports a `.fig` dropped onto its Drafts page; the Select-location route
  stays disabled for both edited and unedited files, so use drag and drop. An unedited public
  fixture and a resave with no edits imported.
- A bisect of eight single-edit variants of a public fixture found the cause. Property edits
  (rename, layout grid) imported. Every variant that creates a node or style (rectangle, text
  layer, effect, text and grid styles) was refused with "Server temporarily unavailable".
  New nodes got session 3,000,000,000, above `i32::MAX`. With the base at 1,000,000 all eight
  imported; with the fix at 2,000,000,000 all eight imported again.
- Fix: `EDIT_SESSION_BASE` is now 2,000,000,000. Test
  `created_node_ids_use_a_session_figma_accepts` failed at 3,000,000,000 and passes now.
  Gotcha added to `docs/IMPLEMENTATION.md`.
- Import was checked only for the import step (the file was accepted and listed in Drafts).
  Not opened in the Figma editor, so the rendered result of the new layers and styles in
  Figma is unchecked. Explicit client-supplied ids above `i32::MAX` are still not rejected.

### 2026-12-08T032243Z editing-engine-figma-rendered-output
- Built one edited copy of a public fixture through `EditOp`s: a new page with a frame, a
  rounded rectangle, an ellipse with an inside stroke, a star, an Inter text layer and a
  20 px layout grid, plus local paint, effect, text and grid styles; the ellipse fill and the
  rectangle effect are bound to the paint and effect styles. figstudio-cli rendered it, then
  Figma Desktop imported it by drag and drop and opened it in the editor.
- Figma matched the figstudio render: positions, sizes, corner radius, colours, the stroke,
  the drop shadow, the star, the text and the layer order. Figma listed all four styles and
  showed the ellipse fill and rectangle effect as bound to them. The frame kept its Grid 20px
  layout guide; it draws when Figma's own layout-guide toggle is on (that toggle was off and
  was restored after the check). Page 1 was unchanged.
- Defect found: a page made by `CreatePage` had no background fields, so Figma showed an
  empty page colour and a transparent canvas. `CreatePage` now writes Figma's new-page
  background (`backgroundColor` #F5F5F5, `backgroundOpacity` 1, `backgroundEnabled`).
  With the colour alone Figma still showed a transparent canvas; with all three it showed
  F5F5F5 at 100% like its own pages. Test `created_page_has_figma_default_background` fails
  at the previous head and with the colour alone, and passes now.
- Not checked in Figma: the text style's line height beyond the "32/120" summary, vectors,
  booleans, components and instances, prototype links, and variables. Figma's import route
  was drag and drop only.

### 2026-12-08T043000Z editing-engine-figma-features-check
- Built a second edited copy of a public fixture through `EditOp`s and compared figstudio's
  render with Figma Desktop after a drag-and-drop import: a union and a subtract boolean, a
  star converted to a vector with a moved vertex, three text layers (default, 48 px and 200%
  line height), a component with two instances (one text override), a colour and a number
  variable in Light/Dark modes with a frame set to each mode, a click-to-navigate link
  (dissolve, ease out, 0.4 s) and an overlay link (bottom right, close-on-outside off,
  ease in and out, 0.3 s).
- Matched in Figma: both booleans, the vector, the line heights (Figma shows 48 and a 96 px
  box for two lines), the component, both instances and the override, the variables and their
  values, the Light/Dark mode badges on the frames, the navigate and overlay interactions with
  their transition, easing, duration and overlay settings.
- Defect found: a paint bound to a colour variable kept its old stored colour, so Figma drew
  black swatches while figstudio drew the variable's colour. Binding, a variable value edit
  and a mode change now write the resolved colour into the paint (its alpha stays in the
  paint opacity). Test `colour_bound_paints_store_the_resolved_colour_for_figma` fails at the
  previous head and passes now. After the fix Figma showed the Light and Dark colours.
- Figma shows "Old state management in use" with an Update button on both interactions. Pressing
  Update was not tried; whether the stored reactions need extra fields is open.
- Not checked in Figma: boolean intersect and exclude, flatten, outline stroke, component
  properties and variants, swap and detach, string and boolean variables, aliases between
  variables, playing the prototype, and overlay behaviour at run time.

### 2026-12-08T051859Z editing-engine-transition-playback
- Preview played every link as an instant cut and ignored the stored duration and easing.
  `Link` now carries `duration` (whole milliseconds; 0.3 s when none is stored) and
  `easing`. `Player` starts a `Transition` when a played link changes the screen and is not
  `INSTANT_TRANSITION`; `Player::transition(now)` reports the eased progress and
  `Transition::placement()` gives both screens' offsets and alpha for dissolve, move/slide
  in, push and move/slide out. Ease in, ease out, ease in and out, linear and the back curves
  use the same control points as the motion export.
- Preview draws it: the entering screen is moved or faded through its frame's final place
  (`DrawLayer` shift and clip, painter opacity), and the old screen is painted from the tiles
  it left in the cache, so no screen re-renders.
- Shortcuts, all noted in code: smart animate, magic move and scroll animate play as a
  cross-fade (their layers are not matched); a slide moves like a move (the old screen stays);
  spring presets and custom curves play as ease out. Overlay links are still not played, and
  `SetOverlaySettings` only stores placement.
- Native check (macOS release app, synthetic file made from a public fixture, a 12 s linear
  push-from-right link): mid-transition the new screen was about 29% in from the right edge
  and the old screen was pushed left by the same amount, both cut at the frame; the finished
  state matched the instant result. Two defects found and fixed in this check: the old screen
  was looked up under the canvas page instead of its frame, and the entering screen's tiles
  carry the preview background, so they covered the old screen until cut to the moved frame.
  Only push-from-right was looked at natively; dissolve, move, slide and move-out are covered
  by tests alone.
- Tests: the render `prototype` suite (curves, placement, a click through the pointer path,
  instant and zero-duration links, the 300 ms default, restart) and
  `a_link_with_a_push_transition_slides_the_new_screen_in_and_then_settles`, which fails when
  the player stops starting transitions.

### 2026-12-08T060836Z editing-engine-overlay-playback
- Preview listed overlay links but never played them. `Step::Overlay` and `Step::Close` are
  now played for every trigger except hover (a hover overlay lasts only while the pointer is
  over the layer; it stays listed and counted). `Player` keeps a stack of open overlays: Back
  and Close pop the newest, opening one already open does nothing, a new screen closes them
  all, and a click outside the newest overlay closes it when its frame stores
  `CLOSE_ON_CLICK_OUTSIDE`; the click never reaches the screen below.
- `overlay_offset` places the frame over its screen from `overlayPositionType` (centre by
  default, the corners and edge centres, or manual from the frame's `overlayRelativePosition`).
  `Screen::moved` carries its links to where it is placed, and Preview reads those as the
  screen that takes the pointer while an overlay is open.
- Preview draws an overlay as one more `DrawLayer` with its own tile document number and root
  frame (`DrawLayer::root`). The worker now renders the frame its tile key names, so
  `RenderJob::root` is gone.
- Shortcuts, noted in code: manual placement is taken from the screen's top left (Figma may
  anchor it to the trigger layer, unchecked); the overlay's background dim is not drawn;
  overlays do not animate in or out.
- Native check (macOS release app, synthetic file from a public fixture: a click opens a
  200 by 150 frame as a bottom-right overlay that closes on an outside click): the overlay
  drew at the screen's bottom right corner, clipped to its frame, with the screen still the
  current one; a click outside closed it. Not looked at natively: the other positions, manual
  placement, a close link inside the overlay, stacked overlays and Back.
- Tests: render `prototype` suite (open, placement, close link, click outside with and
  without the setting, Back and Close, new screen, centred default) and
  `an_overlay_link_draws_the_frame_over_the_screen_takes_the_pointer_and_closes`, which fails
  when the overlay layers are dropped.

### 2026-12-08T070028Z editing-engine-figma-state-and-overlay-details
- "Old state management in use": pressed Update on both interactions of a file figstudio
  wrote, saved a local copy from Figma, and read it back. Update adds
  `stateManagementVersion: 1` to the interaction and `transitionResetScrollPosition: true` to
  navigate and overlay actions. `set_reactions` now writes both, so Figma shows no Update
  notice for a new interaction (checked in Figma: Manual, close on outside and the other
  settings read back as set). Test `written_reactions_use_figmas_new_state_management` fails
  at the previous head. Interactions written before this change still show the notice.
- Manual overlay position: played a file in Figma with a trigger at (200, 150) and a stored
  offset of (10, 10). The overlay's top left landed at the trigger's top left plus the offset,
  not at the screen's. The offset lives on the link's action (`overlayRelativePosition`),
  not on the frame, which is where Preview had read it. `Step::Overlay` now carries it and
  `overlay_offset` places the frame there; a manual overlay with no stored offset centres.
- The overlay's background: Figma stores it on the overlay frame as
  `overlayBackgroundAppearance { backgroundType: SOLID_COLOR, backgroundColor }` (its default
  is black at 25%). Preview now dims the screen under the overlay with it.
- Navigation type `SWAP` (swap overlay) and `SWAP_STATE` (change to) are separate values in
  the schema; `set_reactions` writes `SWAP` for its swap action while Preview plays
  `SWAP_STATE`. Not changed here.
- Native checks (macOS release app, synthetic files from a public fixture, one file with a
  screen of eight overlay buttons): all six fixed positions (top left, top centre, top right,
  bottom left, bottom centre, centre) opened where they should and closed on an outside
  click; a manual overlay opened at its trigger plus (15, 40) with the screen dimmed to 60%
  brightness (40% black) and the overlay itself undimmed; a stacked pair behaved as set:
  the outside click left the unclosable overlay open, its Next button opened the second one
  over it, Backspace closed only the newest and then the first, and its red Close button
  closed it. Option-click on a vector segment added a vertex on the edge without moving it
  (the layer's box then refit to the shape's true bounds); selecting a flat and a 30-degree
  rotated rectangle with Command-A and dragging the right-middle handle left resized the
  flat one and skewed the rotated one inside the new box, and one Undo restored both
  ("Undid: Resize layers"); in text edit mode, a selected word took a colour from the fill
  picker popup while the other words kept theirs.
- Not seen natively: the other prototype transitions (only push), overlays opened by
  triggers other than a click, a close link inside a manual or stacked overlay beyond the one
  tried, and the picker's other popups (gradient, image, variable).

### 2026-12-08T075136Z editing-engine-swap-overlay-and-change-to
- Looked again at what was called a `SWAP` / `SWAP_STATE` mismatch: they are two different
  Figma actions. Figma's Action menu lists "Swap overlay" and "Change to" (greyed out for a
  layer outside a component set); a file saved after choosing "Swap overlay" stored
  `navigationType: SWAP`. `SWAP_STATE` is "Change to" (variants).
- Gaps found: the spec could write `SWAP` but not `SWAP_STATE`, so `reactions_of` treated a
  Figma "Change to" interaction as unknown and the panel could not edit it; Preview played
  `SWAP_STATE` but not `SWAP`; the panel called swap overlay "Swap with".
- `set_reactions` has a new `change_to` action (`SWAP_STATE`); `swap` stays as swap overlay.
  The panel labels it "Swap overlay", shows and keeps an existing "Change to" (its destination
  list is the variants beside the current one; a new one is not offered, as in Figma outside a
  component set). Preview plays Swap overlay: it replaces the newest overlay, or goes to the
  frame as a screen when none is open (played in Figma: with no overlay open it showed the
  destination frame alone). Swapping with an overlay open was not played in Figma; replacing
  it follows from the action's name.
- Native check (macOS release app, synthetic file from a public fixture): a button opened a
  centred overlay; its inner "swap" button replaced it with a second overlay at the top left
  (the first gone); Backspace closed that one; with no overlay open, a "swap" button on the
  screen showed the destination frame as the screen and Backspace returned. Gate passed.

### 2026-12-08T084431Z editing-engine-overlay-animation
- Overlays opened and closed instantly whatever transition their link stored. Played two
  files in Figma with 10 s linear transitions and captured frames: an overlay with
  `MOVE_FROM_BOTTOM` came in from just below the screen's bottom edge (cut at the screen)
  while the 50% black background faded in; closing played the same motion backwards and the
  background faded out. A `DISSOLVE` overlay faded in place and faded out when closed. Closing
  used the opening link's transition (the outside click carries none).
- `Player` now keeps each open overlay's transition (`Motion`: kind, easing, duration) from
  its opening link; closing (Close, Back, outside click) moves it to a closing list that plays
  it with time reversed, and `overlay_views(now)` lists open and closing overlays with their
  eased progress. `motion_end` tells the app when to stop repainting. `overlay_pose` gives
  the pose: dissolve is an alpha; `MOVE_FROM_x` and `SLIDE_FROM_x` shift the frame from the
  screen's edge `x` (the overlay is cut at the screen).
- The app draws each as an overlay layer with its shift, a clip (the moved frame inside the
  screen), an opacity (`DrawLayer::alpha`) and its dim scaled by the progress.
- Shortcuts, noted in code: a slide moves like a move; smart animate and the other kinds play
  as a dissolve; an overlay replaced by Swap overlay goes at once; closing plays the same
  curve with time reversed (Figma's choice for an eased curve was not checked, as the files
  were linear).
- Tests: render `prototype` suite (lifecycle through the pointer path: opening progress,
  closing progress, gone at the end, instant and dissolve cases, a new screen ends them; the
  poses) and two app tests; the closing test fails when closing overlays are not drawn.
- Native check (macOS release app, the 10 s fixture): the move overlay rose from just below the
  screen's bottom edge, cut at the screen, while the 50% dim faded in; closing sank it back and
  the dim faded out, and it was gone at the end. The dissolve overlay faded in place and out on
  close. Both matched the Figma frames captured earlier. Not looked at natively: eased curves
  (the fixture is linear), smart animate and other kinds, swap overlay while another overlay is
  open, and the closing motion for a manual or stacked overlay.

### 2026-12-09T041629Z editing-engine-paste-any-clipboard
- ⌘V did nothing when the clipboard held only HTML (what Figma's Copy writes): egui-winit
  turns ⌘V into `Event::Paste` only when the clipboard has text, and sends no key event, so
  the app never saw it. The menu item worked because it reads the system clipboard itself.
- Added the binding "Paste layer from Figma (any clipboard)", default ⌥⇧P, with its own
  `Action::PasteAnyClipboard` running the same paste (system HTML clipboard first). It is off
  in text fields, modals and Preview, like ⌘V. ⌥⇧V was taken (⌥V aligns vertical centres and
  shortcuts match logically); ⌃⇧V would be paste on Windows and Linux.
- Test `alt_shift_p_runs_paste_from_figma_when_the_clipboard_has_no_text` failed before the
  binding existed. Native check (macOS release app, a public fixture, a clipboard holding only
  `public.html` from `figstudio-cli clip`): ⌘V did nothing, ⌥⇧P pasted the layer. ⌘V itself
  still cannot paste an HTML-only clipboard; that needs a change in egui-winit.

### 2026-12-09T041653Z editing-engine-eased-close-and-swap-placement
- Eased overlays in Figma: played a file with two 6 s move-from-bottom overlays (ease out,
  ease in), captured timestamped frames and fitted the overlay's top edge. Opening matched
  OUT_CUBIC and IN_CUBIC (rms 0.004 each). Closing matched `1 - ease(t)` (rms 0.005), not the
  curve reversed in time `ease(1 - t)` (rms 0.26), which Preview played. Preview now closes
  with `1 - ease(t)`. Test `a_closing_overlay_mirrors_its_opening_curve_as_figma_plays_it`
  fails on the old code. Native check (macOS release app, same file, window kept frontmost):
  opening fitted OUT_CUBIC (rms 0.005), closing fitted `1 - OUT(t)` (rms 0.0045; the old
  reversed curve 0.16).
- Swap overlay with an overlay open, played in Figma: the new overlay opened where the
  replaced one stood (a centred overlay swapped to a centred one; a bottom-right one to a
  bottom-right one), ignoring its own top-left setting. Open overlays now keep the placement
  of the overlay they replaced (`style`), and `overlay_offset` takes it. Test
  `a_swapped_in_overlay_is_placed_as_the_overlay_it_replaces` fails when the swap keeps its
  own placement. Native check: a bottom-right overlay swapped to a bottom-right one.
- Picker popups: the fill picker has no gradient or image popup (those rows are labels). The
  colour picker was seen natively earlier; the variable-binding popup lists only the
  variables that fit the field (a number variable for Opacity, not the colour one).
- QA note: frames frozen mid-animation in earlier captures were the harness, not the app: macOS
  stops redrawing the window while another app is in front. With figstudio frontmost the
  animations ran to the end. Once, a selected frame was deleted between selecting it and
  pressing Shift+Space ("Delete layer" in the undo toast); it did not happen again in the
  same steps and its cause is unknown.
- Not checked: a swap whose replaced overlay had a manual position, the replaced overlay's
  own exit animation (it goes at once), eased curves other than ease in and ease out.

### 2026-12-09T045712Z editing-engine-menu-bar-paste
- ⌘V did nothing when the clipboard held only HTML (what Figma's Copy writes). egui-winit turns ⌘V into `Event::Paste` only for a clipboard with text and sends no key event, so the app never saw it. The Paste from Figma menu item worked because it reads the system clipboard.
- On attached macOS the Edit menu now owns ⌘V (`Action::PasteFromFigma` is native-owned). `menu_paste_reaches_canvas` routes it: with an egui field focused, or a text layer being edited on the canvas, the clipboard text goes to that field (as an `Event::Paste` this frame); otherwise it pastes layers, except in Preview or with a panel open. The menu item stays enabled with no file open so ⌘V reaches fields then.
- Alt+Shift+P (added earlier) is removed; ⌥⇧V was taken and ⌃⇧V would collide on Windows and Linux.
- Tests that failed first: `menu_bar_paste_pastes_layers_but_leaves_a_focused_field_and_preview_alone` and `menu_bar_paste_while_editing_text_goes_to_the_text_not_the_layers`, plus the native-owned list in `only_command_actions_are_native_owned_on_attached_macos`.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Native check (macOS release app, public fixture, clipboard restored afterwards): (1) an HTML-only clipboard and ⌘V on an empty canvas pasted "Group 2"; (2) plain text and ⌘V in the Layers filter field left the text once in the field and pasted no layer; (3) plain text and ⌘V on the canvas created a text layer.
- Not covered: Windows and Linux still miss ⌘V with an HTML-only clipboard and use the menu item only; the canvas-text case was covered by a test, not natively.

### 2026-12-09T050748Z editing-engine-ime-candidate-window
- The canvas text editor reported the whole canvas as the IME input area. egui-winit passes only that rectangle to macOS, which places the candidate window beside it, so with a Japanese input method the candidate list was off-screen.
- Fix: the input area is the caret rectangle (`canvas_text.rs`). Test `canvas_ime_candidate_area_is_the_caret_not_the_whole_canvas` failed with the whole-canvas rect and passes now.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Native check (macOS release app, a synthetic text layer, Japanese Romaji input selected via the input-source API): typing the romaji for a Japanese word in text edit mode opened the candidate list directly under the caret, with the expected entries. The older binary, built before the fix, showed no candidate list in the same steps. In that run no composition text appeared either, so the comparison is not fully controlled.
- Not checked: the composition text itself on the canvas, the candidate window when the layer is inside an instance, and other input methods (Chinese, Korean).

### 2026-12-09T063627Z editing-engine-ime-composition
- While a Japanese input method composed text on a canvas text layer, macOS showed the candidate list at the caret but the composition itself was not drawn; it appeared only after a candidate was committed.
- Fix: `text_edit::preedit` tracks the input method's uncommitted text from the frame's IME events; `canvas_text::overlay` paints it at the caret with an underline and moves the candidate area after it.
- Tests: `canvas_composition_is_tracked_while_typing_and_cleared_on_commit_and_escape` (fails with the tracking call disabled, passes with it), plus the caret-area test from the previous commit.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Native check (macOS release app, synthetic text layer, Japanese Romaji input): typing n i h o n in text edit mode drew \"にほん\" at the caret with the candidate list under it.
- Limits: the composition is painted over the text that follows the caret rather than pushing it aside. Not checked: layers inside instances, other input methods.

### 2026-12-09T072830Z editing-engine-preview-first-frame
- A link that starts a screen transition drew one black frame in Preview. The click's frame started the transition with the view still on the old screen (the fit to the new screen ran at the top of `preview::show` before the pointer was handled), so the leaving screen was drawn at its new place, off the canvas, and the entering screen had no tiles yet.
- Fix: the fit runs after the pointer handling, so the link's new screen is fitted on the frame that fires it (`preview.rs`).
- Test: `a_link_fits_the_new_screen_in_the_frame_that_takes_it` steps the press and release one frame at a time and checks the view on the frame that starts the transition. It failed before the fix (view pan 88, settled −466) and passes now.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Native check (macOS release app, public fixture, dissolve link, 10 s linear): the press on the link shows no black frame in a 4 s screen recording (lowest brightness of the preview area 0.88, against 0.93 before the press; no frame-to-frame drop over 0.1). The Groups screen stays visible while the Symbols screen fades in.
- Not checked: other transition types natively, and a link fired from a scrolled or overlaid screen.

### 2026-12-09T083255Z editing-engine-move-out-direction
- Preview moved the leaving screen of a Move out link toward the named side (`MOVE_OUT_TO_LEFT` moved it left). Figma does the opposite.
- Evidence from Figma: a link set to Move out with the direction ← was saved by Figma as `MOVE_OUT_TO_RIGHT`. The imported `MOVE_OUT_TO_LEFT` link played in Figma's presentation with the old screen moving right at 100 px/s over a 1000 px frame (a 10 s linear move). The suffix names the side the new screen comes from.
- Fix: `Transition::placement` moves the old screen toward the side opposite the named one, for `MOVE_OUT_TO_x` and `SLIDE_OUT_TO_x` (`prototype.rs`).
- Test: `transitions_place_both_screens_as_figma_names_them` now expects the old screen to move right for `MOVE_OUT_TO_LEFT`. It failed before the fix (left (-0.5, 0.0, true), right (0.5, 0.0, true)) and passes now.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not checked: `SLIDE_OUT_TO_x` in Figma (the same rule is applied without a Figma recording); the Figma move-out playback after the fix.

### 2026-12-10T024945Z editing-engine-slide-under
- Checked against Figma's presentation (timed window stills of a 10 s linear link, decoded from local copies Figma saved): "Slide in" with the direction left is stored as `SLIDE_FROM_RIGHT` and brings the new screen in from the right; "Slide out" with the direction left is stored as `SLIDE_OUT_TO_RIGHT` and moves the old screen off to the left (the rule of the move-out fix). The fixed build plays `MOVE_OUT_TO_LEFT` with the old screen leaving to the right, as Figma does.
- Found: a Figma slide also moves the screen underneath a quarter of the frame, the same way (slide in: the old screen to -0.25 p; slide out: the new screen in from +0.25 (1 - p)), and darkens it with black up to half (0.5 p over the old screen, 0.5 (1 - p) over the new one). Preview drew that screen still and undarkened.
- Fix: `Pose` gains `dim`; `Transition::placement` moves and darkens the screen under `SLIDE_FROM_x` and `SLIDE_OUT_TO_x` (moves are unchanged); Preview lays black at that opacity over each screen it draws (`preview.rs`, `darken`).
- Tests: `transitions_place_both_screens_as_figma_names_them` checks both slides and that a move darkens nothing; it failed with the travel and dim set to 0. `a_slide_darkens_the_screen_it_passes_over_and_a_move_does_not` (app) checks the painted dim; it failed with `darken` disabled.
- Native check (release build, same stills method): slide in measured old dx -0.036/-0.120/-0.234 and dim 0.078/0.243/0.475 at p 0.15/0.49/0.95 (expected -0.038/-0.122/-0.236 and 0.077/0.244/0.473); slide out measured dim 0.424/0.294/0.141/0.027 and new dx 0.028/0.014 where the expected values are 0.423/0.296/0.142/0.027 and 0.028/0.013. No black or missing frame in the stills.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not checked: up and down slides in Figma; eased (non-linear) slides, where the dim is assumed to follow the same eased progress; overlays opened with a slide, which keep their own motion and do not darken.

### 2026-12-10T040045Z editing-engine-slide-checks
- Follow-up checks of the slide change, against Figma's presentation (timed window stills, 10 s links) and the release build.
- Up and down: Figma saved "Slide in" with the direction up as `SLIDE_FROM_BOTTOM`. Slide in up and down moved the new screen as named, moved the old one a quarter of the frame the other way (measured -0.142 at 0.55 progress against -0.1375) and darkened it by half the progress (0.275 at 0.55). Slide in down saw the old screen only at the start (+0.013 at 0.054 progress, expected +0.0135), as the new screen covers it. The build matched on both: dim within 0.002 of half the progress and the old screen within 0.006 of a quarter of it, with the progress taken from the new screen's offset. The down name was not read back from a saved file (mirror of up).
- Eased: with "Ease in and out" (saved as `INOUT_CUBIC`) the old screen's shift and the dim follow the eased progress (progress 0.570: old -0.141, dim 0.286; progress 0.928: old -0.230, dim 0.463), so the existing code, which places both screens from the eased progress, is right. The build matched at four progress values (within 0.003 on the dim). Back easings, whose progress passes outside 0 to 1, were not played in Figma.
- Overlays: Figma offers only Instant, Dissolve and Move in for an overlay (Slide in, Move out, Push and Slide out are greyed out), so a slide on an overlay cannot be made in Figma. With a Move in overlay the screen underneath neither moves nor darkens, as Preview draws it. A stored `SLIDE_FROM_x` on an overlay (from another tool) keeps playing as a move.
- Static render: all ten fixtures render byte for byte the same with the CLI built before and after the slide change (scale 0.25), and the `scripts/thumb-sheet.py` sheet shows no difference. The default scale 1 fails in Pillow on the largest fixture (decompression-bomb limit), so the sheet was made at scale 0.25.
- Not checked: back easings, slide out up and down, `SLIDE_OUT_TO` on a non-linear curve in Figma, and the stored name of slide in down.

### 2026-12-10T043352Z editing-engine-linux-ci
- CI had failed on every run of this branch. Two causes, both fixed here.
- `fmt + clippy` (Linux): `clipboard_text` was re-exported from `editor/mod.rs` on every platform but only used on macOS and Windows, so clippy with `-D warnings` rejected the unused import. The re-export is now gated like its definition.
- `build + test` (Linux): `overridden_text_with_stale_glyphs_uses_fallback_carets` and `missing_glyphs_are_laid_out_again_and_non_text_never_fits` double-clicked the node centre. Whether that lands inside the text depends on the platform's fallback font width. Both now aim at the middle of a laid-out character, from `Renderer::text_glyphs` (the layout the app uses when stored glyphs are missing). They still check the same things.
- Proof, in an Ubuntu 24.04 container with clippy and the two tests: the new tests pass with the full font set (295 faces) and with DejaVu only (27 faces). The old `missing_glyphs` test fails with both (selection head 3, the CI failure). The old `overridden_text` test passes with the full set and fails with DejaVu only.
- Gate on macOS: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not checked: the GitHub run for this commit at the time of writing.

### 2026-12-14T043527Z editing-engine-design-panel
- Design panel rebuilt on a shared kit (`apps/figstudio/src/kit.rs`): section cards with icons and folding, pill tabs, capsule icon groups, selects, switches, sliders, a colour picker, and glass menu rows with custom submenus.
- Pinned header (layer tile, name, caption, Design / Prototype / Export tabs). Undo, Redo, rev and the change list live in a History popover (`editor/history_view.rs`); with nothing selected the list shows as a card.
- Text: Font and Style are searchable dropdowns; the ABC text box and the read-only Text and Component cards are removed.
- No selection: the page's frames are listed as buttons (a click selects one).
- Right-click menu: layer header, icons, shortcut chips, red Delete, divider before Copy, fixed-width submenus.
- Properties panel sits inside the canvas card in the page's colour.
- Tests: menu row highlight, History jump list, focus does not widen the panel, page frame buttons, and the existing UI tests updated for the tabs and removed cards.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not checked: light mode, the web build of this UI, Windows and Linux, and History / Frames at very narrow panel widths.

### 2026-12-14T062152Z editing-engine-engine-ui
- Design panel UI for what the engine already wrote: fill and stroke type picker (solid, linear, radial, angular, diamond gradient), gradient stops (colour, opacity, position, add, remove) and start and end handles; image fill scale mode and rotation; an Effects menu (drop shadow, inner shadow, layer blur, background blur); a Layout grid card on frames (square, columns, rows; count, gap, alignment, width, visibility); stroke caps, joins, dash pattern and weight per side; Star and Polygon tools.
- Tests: one UI test per control drives the real panel or canvas and checks the stored values; a unit test for retyping a layout grid.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not checked: light mode, the web build, Windows and Linux, comparison with Figma. Open then: canvas gradient handles, an image picker, tool shortcuts, the polygon side count.

### 2026-12-14T071605Z editing-engine-paint-and-shape-controls
- [x] Drag either endpoint of a selected gradient fill or stroke using Edit on canvas. Escape cancels a drag and each drag has its own undo step. The numeric fields remain available.
- [x] Choose or replace a PNG, JPEG, GIF or WebP in a paint. The transaction embeds the image and changes the selected paint together, preserving crop and filters on replacement and dropping its stale thumbnail.
- [x] Star (S) and Polygon (Y) have remappable shortcuts. The Design panel edits point and side counts from 3 to 512, and star inner radius from 1% to 100%.
- Verified the new UI tests fail on the prior code. Retaining a stale thumbnail in a scratch build broke the save and reopen test as intended. The full gate passed with Rust 1.99.0 and four test threads after a preview tile assertion failed once. Inspected the ten-fixture sheet at quarter scale.
- Checked native dark and Chromium light appearances using public inputs. Chromium handled a corrupt replacement, a successful WebP retry and Undo. The threaded web build produced a 20,887,634-byte Wasm asset with local fallback font opt-outs.
- Windows, Linux and Figma import of the edited files remain unverified.

### 2026-12-15T011934Z image-crop-and-adjustments
- What changed and how it was checked: an image fill's crop can be dragged on the canvas (Edit fill crop on canvas, one undo step, Escape cancels). Crop and gradient editing cannot both be active. The engine validates the crop transform (finite, invertible; an invalid one leaves the file unchanged) and filter updates keep the other fields. The Image adjustments card shows the seven Figma adjustments disabled: the renderer does not draw them yet, so the values stay in the file and each adjusted paint is counted in `approximated_paints` (docs/APPROXIMATIONS.md).
- Tests: fig `image_crop_transform_round_trips_and_rejects_singular_values` and `image_filter_updates_preserve_other_fields_and_reject_unknown_removals`; render `image_adjustments_are_counted_until_the_renderer_applies_them` (failed before the counter was added, passed after); app `dragging_image_crop_repositions_it_without_moving_the_layer_and_undoes` and `an_image_fill_changes_its_scale_mode_and_rotation`, where the slider drag became a check that the disabled notice is shown.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0, on the second run. The first failed clippy (unused variable, complex type, eight arguments), which is fixed.
- Not verified: adjustment rendering (still open in P1), crop in the app's save and reopen flow beyond the engine round-trip, screenshots, light mode, the web build, Windows and Linux, comparison with Figma.

### 2026-12-15T015143Z image-adjustments-render
- What changed and how it was checked: the seven Figma image adjustments (exposure, contrast, saturation as stored `vibrance`, temperature, tint, highlights, shadows) are applied to the decoded pixels in `crates/render/src/image_adjust.rs`, and the Image adjustments sliders are live again. The equations are estimates because Figma does not publish its own, so an adjusted paint is still counted in `approximated_paints`. An adjusted paint exports to SVG as its adjusted pixels, not the original file.
- Tests: render `an_exposure_adjustment_brightens_the_drawn_pixels` failed before the change (the drawn pixel stayed at its original colour) and passes now; unit tests in `image_adjust` cover neutral values and direction; app `an_image_fill_changes_its_scale_mode_and_rotation` drags Exposure and checks that `paintFilter` is written. The SVG test `an_svg_of_an_adjusted_image_embeds_the_adjusted_pixels_not_the_file` passes; it was not run against the prior code.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0. Two earlier runs failed clippy (`chunks_exact` with a constant size); fixed with `as_chunks`.
- Not verified: comparison with Figma's output, a screenshot of an adjusted image (ground rule 4), the cost of rebuilding the adjusted copy each frame on large images, light mode, the web build, Windows and Linux.

### 2026-12-15T020332Z layout-grids-on-canvas
- What changed and how it was checked: a selected frame's layout grids are drawn over it in `apps/figstudio/src/editor/canvas_grids.rs`, using each grid's colour and alpha and hiding hidden grids. Square grids draw lines (at most 400 per axis); columns and rows draw bands with Figma's stretch, min, center and max alignments and gutters. Colour editing in the panel is still open: the grid colour is read and kept, but cannot be changed yet.
- Tests: unit tests for the span arithmetic in `stripe_spans` (stretch with margins and gutters, max, center, min). These cover new code, so they were not run against the prior code.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: the drawn overlay itself. The cua-driver daemon was not running, so the app could not be driven or screenshotted; the overlay needs a picture (ground rule 4). Also not verified: light mode, the web build, Windows and Linux, and comparison with Figma.

### 2026-12-15T022302Z layout-grid-colour
- What changed and how it was checked: each layout grid row in the Design panel has a colour well and opacity field. A hex change keeps the grid's alpha; an opacity change keeps its RGB. Stored as `#RRGGBBAA` in `layoutGrids`, one undo step per edit.
- Tests: unit `recolouring_a_grid_keeps_the_other_channel`; UI `a_frame_gets_a_layout_grid_that_can_change_kind_and_count` extended to type a hex colour and an opacity and check the stored values.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: the grid colour's appearance on canvas after editing (no screenshot), light mode, the web build, Windows and Linux, comparison with Figma.

### 2026-12-15T023737Z export-page-jpg
- What changed and how it was checked: File → Export page as JPG… writes the page at 1x as a JPEG (quality 92). Transparent areas are flattened onto white (`apps/figstudio/src/jpeg_export.rs`); the alpha was taken from vello's premultiplied buffer, so no unpremultiply is needed.
- Tests: unit tests `transparent_pixels_come_out_white_and_opaque_ones_keep_their_colour`, `a_half_transparent_pixel_blends_towards_white` and `a_buffer_of_the_wrong_size_is_an_error_not_a_panic`. These cover new code, so they were not run against a prior state.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0, on the second run (the first failed clippy: `chunks_exact` with a constant size, now `as_chunks`).
- Not verified: the menu item in the running app, a screenshot, the JPEG opened in an external viewer, choosing a scale, background or batch export (not implemented), and PDF (not implemented; needs a maintained PDF crate). Light mode, the web build, Windows, Linux, and comparison with Figma.

### 2026-12-15T025920Z export-page-jpg-2x
- What changed and how it was checked: File → Export page as JPG at 2x… is a new menu item next to the 1x item. `ExportFormat::Jpeg` now carries the scale, and the encoder receives the scaled frame. The change began as a swarm worker patch; that worker was interrupted, and the parent finished the enum, menu action, `command.rs` and `main.rs` changes.
- Tests: `a_jpeg_export_at_2x_is_twice_the_size_of_1x` (worker.rs export tests). It could not compile before the change, since the scale parameter did not exist; that is compile-time evidence, not a failing assertion on the old code.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: the menu item in the running app, a screenshot, a JPEG opened in an external viewer. Light mode, the web build, Windows, Linux, and comparison with Figma.

### 2026-12-15T030129Z effect-style-bind-checks
- What changed and how it was checked: `styles::check_bind` refuses a style bind the slot cannot use (an unknown style, a style of the wrong kind for the slot, or an effect style on a page, the document, a slice, a variable node or a style node). The `BindStyle` op calls it before writing, so a refused bind leaves the document unchanged. Effect styles already worked for create, apply, edit (styled layers follow), detach and save/reopen; that is now covered by `crates/fig/tests/effect_styles.rs`.
- Tests: `applying_an_unknown_or_wrong_kind_style_is_refused` and `applying_an_effect_style_to_a_layer_that_cannot_carry_effects_is_refused` fail without the change (a page and a paint style were accepted for the effect slot) and pass with it. `an_effect_style_is_created_applied_edited_detached_and_survives_a_save` passes both ways.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: the effect style UI in the app, Figma opening the saved file. Grid, text and paint style binds beyond the kind match are still open.

### 2026-12-15T045651Z prototype-spring-and-bezier-easing
- What changed and how it was checked: prototype transitions play a stored custom bezier (`easingFunction` on CUSTOM_CUBIC, read as x1, y1, x2, y2; x clamped) and the spring presets GENTLE, QUICK, BOUNCY and SLOW as a closed-form damped spring normalised to end at 1, instead of ease-out. Unknown names still fall back to ease-out. Built by a swarm worker; the parent re-ran the failing-before check.
- Tests: `a_custom_bezier_plays_its_stored_control_points` and `a_bouncy_spring_overshoots_one_then_settles_at_one` fail with the source change backed out (0.441 instead of 0.156; no overshoot) and pass with it; `an_unknown_easing_name_falls_back_to_ease_out_without_panicking` passes both ways. The whole prototype suite passes (44).
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: the stored field layout against a Figma-saved prototype (no public fixture has prototype actions), where a custom spring's constants are stored (SPRING and CUSTOM_SPRING play the GENTLE stand-in), the preset constants against Figma playback (estimates, docs/APPROXIMATIONS.md). The player has no Stats path, so the estimated easings are documented but not counted; the previous ease-out fallback was not counted either.

### 2026-12-15T051601Z diamond-gradient
- What changed and how it was checked: GRADIENT_DIAMOND is drawn exactly (colour from the L1 distance to the centre in the paint's unit space, per pixel at output size) instead of as a radial, and no longer counts as approximated. A singular paint transform draws nothing and counts one unsupported paint. SVG export embeds the diamond as an image (not counted). Built by a swarm worker; the parent re-ran the failing-before check.
- Tests: the four tests in `crates/render/tests/diamond_gradient.rs` fail with the source change backed out and pass with it.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: comparison with Figma's diamond, a visual sheet, the per-draw cost on large nodes (no cache), the blur of hard stops when zoomed far in.

### 2026-12-15T055509Z arrow-caps-and-arc-card
- What changed and how it was checked: c406fe8 draws ARROW_LINES, ARROW_EQUILATERAL, TRIANGLE_FILLED, CIRCLE_FILLED and DIAMOND_FILLED at the open ends of lines and open vectors (4x the stroke weight, a guess, still counted in C4), and the Stroke caps select offers them for lines and open vectors. 25d1684 adds an Arc card for ellipses: Start (degrees, wraps), Sweep (percent of a turn) and Ratio (inner radius percent), one undo step per edit. Both built by swarm workers.
- Tests: `an_arrow_line_cap_draws_ink_past_the_end_of_the_line` fails with the render source changes backed out (parent re-ran it) and passes; `choosing_an_arrow_cap_on_a_line_stores_it_on_the_line`, `an_ellipse_arc_card_sets_start_sweep_and_ratio_and_undoes` and `the_arc_card_shows_only_for_ellipses` failed before per the workers (missing controls). The open-vector marker test was not run against the old code.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0, on 25d1684 (both commits; c406fe8 alone was not gated separately).
- Not verified: marker proportions against Figma or by eye, hit testing on markers (still butt ends), Outline stroke with markers (still butt), per-vertex caps in vector networks, the Arc card layout in a narrow panel; a 0% sweep draws a full ellipse (existing engine rule).

### 2026-12-15T065757Z truncation-pdf-noise
- What changed and how it was checked: d9e7d6d draws fallback text truncated with an ellipsis at maxLines or the fixed height, and adds Truncate text and Max lines (clamped to 1) to the Text card; non-wrapping and no-glyph cases stay counted (C6). 8cf6cc7 adds Export selection as JPG (1x, 2x) and page and selection PDF (vector, from the SVG export via svg2pdf 0.13); PDF is desktop-only and shown disabled in the browser so the web build does not carry usvg. 3cc58fe draws NOISE and GRAIN (Figma's Texture) as seeded overlays and adds them to the Effects menu with their parameters; GLASS is written by the engine but stays counted as skipped; the GPU tile test now accepts that noise_and_grain falls back to the CPU like image paints. All built by swarm workers; truncation and noise re-checked by the parent.
- Tests: truncation render tests fail with the src changes backed out (worker) and `truncate_switch_and_max_lines_store_the_text_truncation` failed before (no control); the four noise render tests fail with the renderer change backed out (parent re-ran) and the glass test passes both ways; the PDF tests could not compile before the change (no Pdf variant); the selection JPG size test passed before (the render path already took any root).
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0, on 3cc58fe (first run failed in the GPU tile test on noise_and_grain; fixed as above).
- Not verified: the ellipsis, noise and PDF output by eye or against Figma, carets on truncated lines (still ignore truncation), PDF fonts and images in a viewer, the web build compiled with the nightly flags (CI web-deploy will).

### 2026-12-15T080237Z prototype-annotations-components
- What changed and how it was checked: 9653d49 runs several prototype actions in order, a Set variable action and a conditional (EQUALS, then/else) in playback; conditionals are read-only in the editor and imported ones are preserved byte for byte. ad19da5 keeps reading reactions written with the single `action` field, so existing MCP clients still work (`ReactionSpec.actions`). 8a5cdd5 and fd66248 add annotation, category and measurement edit ops, an Annotations card and an Annotate menu entry; deleting a layer drops measurements that point at it. 16e8fdb sets preferred values on instance-swap properties (refused for keyless components) and adds the SLOT definition where the schema has it.
- Tests: fails before (compile errors or missing controls, per the swarm workers): `edit_annotations`, `edit_component_prop_types`, the prototype action tests and the UI tests for the Annotations card and the preferred picker. `a_reaction_written_with_the_old_single_action_field_still_reads` fails without ad19da5 (parent re-ran it).
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed` on ad19da5 (monitor run #38).
- Not verified: Figma import of a local-to-local measurement (no fixture shows one), the annotation overlay by eye, a keyed local component in a Figma-saved file (preferred values assume the key), COLOR and NUMBER component property types (not added), conditional authoring (playback only), the MCP parity test for the new reaction shape.

### 2026-12-15T085313Z autolayout-min-max-spans
- What changed and how it was checked: a972a6e sets min and max width and height on auto-layout children (null clears a bound; min above max is refused; an unbounded max is stored as f32::MAX, a shortcut noted in code) and column and row spans on grid children, with the Layout card's Min/Max and span fields. A fill child in a hugging frame stops at its max width; a child spanning two columns covers both. Built by a swarm worker; the parent re-ran the gate.
- Tests: four fig tests in `edit_autolayout_min_max_and_spans` each fail with their fix removed (worker); the UI test failed before (no Max width field). Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not done: grid track sizing (fixed, flexible or hug per column and row, and per-track fields). Figma keys tracks by a GUID the engine has no model for; the decision (anchor child GUID or a synthetic key) is open. Not verified: the layout by eye, Figma reopen.

### 2026-12-15T093312Z opentype-and-variable-axes
- What changed and how it was checked: 4aa9900 sets OpenType feature switches (toggled on and off, on the node and on character runs) and variable-font axis values, validated and round-tripped. The renderer applies axis values through ttf-parser; axes the face lacks and features the fallback layout cannot apply are counted (text_axes_unsupported, text_features_unapplied; docs/APPROXIMATIONS.md). The Text card gains a details section with feature switches and one slider per axis. A whole-node feature clears the same feature on runs. Built by a swarm worker; the cherry-pick onto the truncation and auto-layout commits had three additive conflicts (kept both sides) and one call site of glyph_for that needed an axes argument.
- Tests: `edit_font_settings` (5), render `axes_tests`, the whole-node run test (fails with the clear call disabled, per worker), and the UI tests; the worker's base-side runs did not compile the new tests, so their failing-before evidence is compile-time.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0, on the stacked head.
- Not verified: a thumb sheet with a variable-font text node, feature switches by hand in the app, Figma opening the edited file, the features a font actually substitutes (the fallback layout does no GSUB/GPOS shaping, so most features are counted, not drawn).

### 2026-12-16T023335Z smart-animate-variables-slice-number
- What changed and how it was checked: 0710ab0 adds Smart Animate matching and interpolation in the renderer (layers matched by name and type within matching parents; position, size, turn, opacity, solid fill and radius morph; gradient, image, text and vector pairs cross-fade and count in `smart_animate_approximated`); 28801ec carries that counter into the diff stats and screenshot notes. 52ff218 sets variable scopes and per-platform code syntax and refuses binds to fields a variable's scopes exclude; the Assets Variables section gets a scopes checklist and code-syntax fields. 79e4d5a adds slice layers: created with no paint, paint ops refused, export draws the content under the slice box at the scale, Slice tool on key X with an editor-only dashed overlay. cf4f357 adds NUMBER component properties (add, default, per-instance override). Built by swarm workers; the first gate failed because the new Stats field was not copied in crates/diff, fixed in 28801ec.
- Tests: `prototype_smart_animate` (5), `edit_variable_scopes` (3), `edit_slice` (4), `slice_export` (3), `edit_component_prop_types` (6), UI tests for the slice tool, the scope-filtered bind list and the Number property. Failing-before evidence is mostly compile-time (missing types and ops), as the workers report; the slice engine and export tests failed on assertions before the change.
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not done or not verified: the app preview still cross-fades Smart Animate (the renderer path is not wired into playback); no top-bar Variables popover and no per-field bind buttons; the fill-scope mapping and the visible-scope rule are inferred, not checked against a Figma file; no public fixture has a Figma-authored slice, so node fields follow the engine's create path; rotated slices export unrotated; NUMBER has no layer binding and COLOR component properties are not added (no colour field in the value message); screenshots, light mode, web build, Windows, Linux and Figma reopen.

### 2026-12-16T030401Z styles-ui
- What changed and how it was checked: ccbd0c5 adds a style button to the Fill, Stroke, Text, Effects and Layout grid cards. It lists the document's styles of that kind, binds one to the selected layers, detaches it, and creates, renames, updates and deletes styles. Stroke styles copy solid and gradient stroke paints as explicit specs, since the engine only copies fills from a layer. The Text card's button is hidden for range edits.
- Tests: `ui_design_style_tests` (6) in apps/figstudio: five of six failed before the controls existed; the mixed-selection test was strengthened afterwards. Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not covered: the display of an engine error on an incompatible bind, and whether Create style is one undo step. Not verified: visual check, light mode, web build, Windows, Linux.

### 2026-12-16T032824Z single-drop-shadow-from-layer
- What changed and how it was checked: 4ff5eed casts a single drop shadow from the whole drawn layer (fills, strokes, children) instead of the fill silhouette, so it is no longer counted approximate. A visible blur on the node declines the layer cast. Spread, negative spread, several drop shadows on a node with fill and children, opacity below 1 with children, and inner shadows on silhouette nodes stay counted (C1/C2 in APPROXIMATIONS.md).
- Tests: `shadows` (20) in crates/render/tests; four tests failed before the fix (translucent whole-layer case, child shadow, stroke-outside shadow, two shadows on a child). Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: the large private file was not re-measured, no speed measurement, no visual sheet.

### 2026-12-16T040208Z smart-animate-preview-linear-burn-inside-stroke
- What changed and how it was checked: 4b13208 plays Smart Animate in the prototype Preview: a SMART_ANIMATE transition paints the composite from smart_animate::render on a worker, bounded so fast transitions drop frames; other transitions keep the tile path. 7ac4223 draws LINEAR_BURN exactly for a node that is one opaque solid fill (four fills: a white DestOver, two Differences and a Plus of the inverted colour); translucent, gradient, image and nested cases stay counted in approximated_blends, and unknown mode names are still counted. 1771469 clips INSIDE/OUTSIDE strokes of any VECTOR with a fill region (open networks included) to that region, in both drawing and hit testing; a vector with no fill region is still drawn unclipped and counted.
- Tests: linear-burn test `blend::linear_burn_subtracts_one_from_the_sum` failed before (191 instead of 64) and passes; the translucent and unknown-mode cases pass both ways; the inside-stroke and smart-animate preview tests were checked by the workers (preview tests in ui_preview_tests).
- Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0, on 1771469.
- Not verified: a visual check of the Smart Animate composite on real screens and large canvases (composites capped at 2048 px), the inside-stroke clip on a shape by eye, the cost of the four-fill LINEAR_BURN on large layers, any Figma comparison. Open: open paths with no fill area still draw inside strokes unclipped (no Figma evidence about that case).

### 2026-12-16T053712Z instance-ink-and-variable-bind-controls
- What changed and how it was checked: 7d20b38 scales corner radii and dash lengths with an inherited uniform instance scale (resolve::scale_inherited), so they no longer count as instance ink; stored fill and stroke outlines, drop shadows and text with stale glyphs stay counted (C3 in APPROXIMATIONS.md). 289f35b makes the MCP design context report radii as scaled, to match the renderer. 10b8133 adds per-field variable binding on Width, Height, Corner radius, the auto-layout gap and the four paddings; each list offers only number variables whose scopes allow that field, and a bound field has an unbind action that keeps its value.
- Tests: `scaled_instance_scales_corner_radius_and_dashes_like_unscaled_geometry` failed before (325 differing pixels) and passes; `a_corner_radius_offers_only_the_variables_its_scopes_allow_and_binds_one` failed before (no bind control) and passes; instance_scale (3) and mcp-core pass after the radius fix. Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0, on 289f35b.
- Not done or not verified: colour paint binding is not filtered by scope (the paint UI has no binding control yet); the top-bar Variables popover; the re-measure of the large private file; a visual check of bound fields; detaching a scaled instance bakes scaled radii (no direct test).

### 2026-12-16T065943Z colour-variable-bind
- What changed and how it was checked: d759cfc binds colour variables to solid Fill and Stroke paints from a control on the colour row, listing only COLOR variables whose scopes allow the paint (fill or stroke scope); unbind keeps the last colour. A Variables button in the top bar opens the Assets Variables section. Built by a swarm worker.
- Tests: `a_fill_colour_offers_only_the_colour_variables_its_scopes_allow`, `a_fill_colour_binds_a_variable_and_unbind_keeps_the_colour`, `the_variables_button_opens_the_assets_variables_section` (ui_components_tests / ui_tests); the first two and the button test failed before (no control). Gate: `FIGSTUDIO_TOOLCHAIN=1.99.0 scripts/check.sh` ended `== all checks passed`, exit 0.
- Not verified: a screenshot of the new controls, gradient and image paints (not covered), editing hex of a bound paint.

### 2026-12-16T084002Z grid-track-sizing
- [x] Add Fixed, Fill and Hug controls for columns and rows with an anchor child. The engine checks the anchor and sizing, updates one track and relays out the children. The first child starting in a track supplies its key.
- [x] Reserve content minima before distributing flexible space. In a 300 px frame with 3:1 weights the second 100 px child used to start at 225 and lose 25 px. It now starts at 200. A zero-weight neighbour keeps its content width.
- All six engine track tests, the grid pixel test and the Layout card test passed. Both full runs of `scripts/check.sh` ended with `== all checks passed` and exit 0. Inspected the ten-fixture thumbnail sheet and a separate grid render before and after saving and reopening. The right child now covers pixels 200–299.
- No public fixture confirms the anchor mapping in Figma. Empty tracks without anchors, explicit track lists and separate minimum and maximum sizing remain open. The panel has no manual visual check yet.

### 2026-12-16T092047Z motion-conditions-carets
- [x] The Keyframes card edits numeric values, time and cubic easing on existing tracks. Add inserts in the widest interval. Moving keeps the key ID and rejects occupied times. Removing the last key is refused. Verified undo, save and reopen, and the motion reader on the public probe.
- [x] Conditional actions compare a variable against a typed literal using equality or inequality. Then and Else reuse the action editor, including removal. Unrepresentable imported conditions stay read-only. The nested UI test failed on the missing Then control before the fix. All 15 prototype UI tests passed afterward.
- [x] Drawing and caret layout share the line limit and ellipsis. The fixed-height test initially returned no truncation index. Fixed-height and max-line tests now pass. A boolean without stored geometry can combine visible rectangle and ellipse operands without saving generated geometry. The subtraction test previously drew grey operand pixels.
- The full gate passed with Rust 1.99.0, including GPU and Wasm checks. A separate combined build initially used stale artifacts. Rebuilding the packages together passed. No external Figma import, native UI screenshots or timing comparison. New tracks, other keyframe value types and unsupported boolean operands remain open.

### 2026-12-16T094612Z export-rows-and-brushes
- [x] Edit a single export row by index. Suffix, format and scale or explicit dimensions survive deletion of another row. The app sends one output to the save dialog and collects multiple outputs in a ZIP with distinct filenames. The existing zip crate handles the archive. Dimensions use the layer box and the renderer still crops to ink.
- [x] Bind and clear existing stroke brushes, edit scatter settings and brush type, and draw stretched or scattered outlines along a straight line. Placement remains approximate. Unsupported paths use counted fallback strokes.
- The pre-change tests failed on a missing suffix field, unknown edit operation, missing brush picker and untapered tip. Verified JPEG dimensions, archive entries, row flags after undo and reopen, and brush selection after reopen. Inspected the stretched tip and separated stamps in a synthetic render. Full gate passed with exit 0. In the native dark app, adding a motion key between 0 and 1000 ms showed 500 ms and removing it restored the original two rows.
- Remaining checks include Figma import, export bounds with effects, browser downloads and curved brush paths. PDF stays desktop-only.

### 2026-12-16T114113Z shape-builder-and-layout
- [x] Shape Builder merges selected regions of up to eight sibling outlines into one editable vector. Tests cover picking, cancellation, transforms, undo, invalid selections and reopening.
- [x] Guide controls edit margins and offsets. The overlay clips bands at the frame edges. Explicit grid tracks use stored identifiers and position order, including empty tracks. Incomplete axes, invalid anchors, overlap and out-of-bounds spans are rejected.
- Rust 1.99.0 passed the full check script, including GPU and Wasm checks, with exit 0. Figma import and comparison with Figma-authored explicit grids remain open. Disconnected areas with identical outline membership share a selection.

### 2026-12-16T115138Z paragraphs-links-and-instance-scaling
- [x] Edit paragraph spacing and indent, list style and HTTP(S) links. Clearing an inherited link on a range keeps the surrounding links. A soft break continues the current item. Both regressions failed before the fixes. All 67 focused text tests passed, along with Clippy. An additional split and merge check after an emoji preserved list styles through reopen and restored the original bytes on undo.
- [x] Scale inherited stored paths for drawing and picking, and scale effect lengths during resolution. Picking initially missed a visible point in a mirrored vector. The first bounds change broke a public fixture. Keeping the layout box separate from the painted outline fixed both. All 69 focused checks and Clippy passed. The separate `child_layout_matches_path_inspection_on_every_instance` test passed in 95.93 seconds. It checked every instance across all ten public fixtures, comparing resolved child data, visibility, transforms and layout bounds with path inspection.
- Inspected all ten public fixture comparisons at 0.4 scale. The missing images and effect differences remain visible. Synthetic 2× outlines and shadows matched directly sized examples pixel for pixel. PNG and SVG exports of a reopened list had matching text bounds and line positions.
- The combined Rust 1.99.0 gate finished with exit 0 and `== all checks passed`, including GPU and Wasm. The release CLI reproduced the inspected public thumbnail sheet byte for byte.
- Figma import, nested numbering, custom starting numbers and the private-file performance benchmark remain unverified.

### 2026-12-16T121000Z paragraph-sizing
- [x] Auto-sized text and Hug parents resize on paragraph spacing, indentation, line height and list edits. Soft breaks start a line within the current paragraph. Fixed-width text keeps its width as list margins change.
- Both new tests failed before the fix. All 46 focused tests and workspace Clippy passed. Undo restored the original document bytes. The full Rust 1.99.0 gate passed with exit 0. The release CLI reproduced the ten-fixture thumbnail sheet byte for byte. The reopened list retained its 269 × 159 box, and all four lines fit within the marked edges in the CLI render. The editor still estimates character widths and wrapping.

### 2026-12-16T123347Z letter-spacing
- [x] Estimate auto-sized widths using layer and run letter spacing. Wrapping considers the last glyph without charging a trailing gap. Tests cover a style after an emoji, percentage spacing, undo, reopening and a line that fits exactly two glyphs.
- Both regressions failed before the fix. All 55 focused tests and workspace Clippy passed. A reopened list with 8 px spacing grew from 269 to 357 px wide and kept its 159 px height. The Rust 1.99.0 gate passed with exit 0. The release CLI reproduced the ten-fixture sheet at 0.4 scale byte for byte and rendered all four lines inside the reopened box. Exact glyph advances and Figma import remain unverified.

### 2026-12-16T125954Z grid-child-alignment
- [x] Edit horizontal and vertical alignment independently for a grid child. The solver positions the child within its spanned tracks and includes interior gaps. Auto and Min use the leading edge. Unknown alignment values are rejected.
- Seven public fixture schemas declare Auto, Min, Center and Max. Before the change the operation left the child at the origin, the solver rejected an aligned span, and the inspector lacked the controls. All 42 focused checks passed, including invalid input, undo and reopen. In a reopened synthetic grid the blue rectangle occupied x 70–119 and y 40–59, and the red rectangle occupied x 160–259 and y 80–99.
- The full Rust 1.99.0 gate passed with exit 0. The release CLI matched all 30,000 pixels of the saved synthetic grid and reproduced the previous ten-fixture comparison sheet at 0.4 scale byte for byte.
- Figma import, inherited Auto defaults and overflow for children larger than their cells remain unverified.

### 2026-12-16T132533Z explicit-grid-placement
- [x] A single visible child in an explicit grid can move to a numbered column or row. The operation resolves the number to a stored track ID in position order and preserves the omitted axis. The inspector omits these fields for implicit grids.
- Before the change a row edit left the layer in the first row and the inspector lacked the fields. All 44 focused checks and workspace Clippy passed. Tests cover reversed row records, save and reopen, independent inspector edits, undo, rejected collisions and out-of-range positions. In a saved synthetic example the moved rectangle fills x 20–99 and y 200–239 while its neighbor stays at the origin.
- The Rust 1.99.0 gate passed with exit 0. The release CLI matched all 72,000 pixels of the saved grid and reproduced the prior ten-fixture sheet at 0.4 scale byte for byte.
- Figma import, moving children in implicit grids and swapping occupied cells remain open.

### 2026-12-16T135726Z grid-geometry-and-bounds
- [x] Keep independent track bounds read-only and preserve them when moving the frame. A regression test first showed a single-size edit overwriting both bounds. The inspector now explains why track sizes are unavailable. All 356 sizing records examined in the public fixtures had matching lower and upper functions. Independent sizing still needs reference data.
- [x] Offset mirrored children to keep their visible boxes in the cell. On a Hug axis, size flexible tracks by the largest content requirement per unit of weight. On a fixed axis with explicit tracks, an empty Hug track next to Fill tracks receives one flexible share. This last rule is inferred from two public grids and remains unverified for other weights.
- The three geometry tests failed before the fixes. The final 44 focused engine and render checks passed, along with the five earlier inspector checks and workspace Clippy. In a separate comparison, solving each supported grid from a fresh document copy reduced the number of visible in-flow children displaced by more than half a pixel from 141 to zero. All 674 measured translations matched across 37 grids. Thirteen automatic grids and one grid with an unsupported enclosing layout were excluded. The full Rust 1.99.0 gate passed with exit 0. The release build repeated the 674-child comparison with zero positional delta, and its public thumbnail sheet matched the preceding sheet byte for byte. This checks local geometry, not import into Figma.

### 2026-12-16T143351Z effect-order
- [x] Add accessible effect reorder controls with disabled endpoints. The inspector test failed before the change and now covers multi-selection, a single undo step and save/reopen. Three focused app tests and Clippy passed. The full Rust 1.99.0 gate finished with exit 0 and `== all checks passed`, including the GPU and Wasm checks.
- Figma import and native visual verification remain open.

### 2026-12-16T143947Z effect-blends
- [x] Edit blend modes on shadows, noise and texture. Apply supported modes to separately filtered drop and inner shadows. The whole-layer fallback and unsupported shadow modes still count as approximations.
- The inspector initially lacked the controls, and the overlap of a blue Multiply shadow and a red shadow rendered blue. All 50 focused tests and workspace Clippy passed after the fix, including undo and reopen. The overlap rendered black, and rasterizing the synthetic SVG gave the same pixels as the PNG.
- The full Rust 1.99.0 gate passed with exit 0. Release PNG and rasterized SVG matched at all 102,400 pixels, and the release CLI reproduced the previous ten-fixture sheet at 0.4 scale byte for byte.
- Figma import, native visual checks and full-layer shadow blending remain open.

### 2026-12-16T151901Z whole-layer-shadow-blends
- [x] Blend a whole-layer drop shadow independently of its source. Capture drawing commands during one document walk. Nested or oversized captures keep the merged filter and count the unapplied blend.
- Before the fix the blue Multiply shadow stayed blue over a red backdrop and the SVG lacked a Multiply group. All 42 focused checks and 25 shadow tests without default features passed. Verified clipping, tile replay, parallel strips, nested and oversized fallback paths, and Clippy with and without parallel rendering. PNG and rasterized SVG matched pixel for pixel for opaque and half-opacity groups.
- The full Rust 1.99.0 gate passed with exit 0. A ThinLTO release comparison matched all 102,400 pixels in each of the two PNG and SVG pairs. The ten-fixture release thumbnail sheet at 0.4 scale matched the prior sheet byte for byte.
- Figma import and comparison against a Figma-authored shadow reference remain open.

### 2026-12-16T154234Z paint-order-and-blends
- [x] Reorder fills and stroke paints in the inspector and edit the blend mode on each paint. The inspector translates the visible top-first order to stored indices. Reordering closes index-based canvas controls.
- The two new tests failed on the missing controls before the change. All 28 Design panel tests and workspace Clippy passed. Tests cover the middle of a three-fill list, disabled endpoints, a single undo across two layers, and a stroke that keeps its blend setting after moving and reopening.
- The full Rust 1.99.0 gate passed with exit 0, including GPU and Wasm checks.
- Figma import and a native visual review of the new controls remain open.

### 2026-12-16T160218Z shader-fill-color
- [x] Edit RGB and opacity separately on an existing literal shader fill assignment. Match the referenced custom fill and definition, preserve the surrounding paint and reject ambiguous or indirect values. The Design panel caches the resolved color controls with the layer details.
- The public fixture scan found six color definitions on code components and three direct assignments on custom fills. Before implementation, the operation was unknown and the inspector had no field. All 42 focused checks and workspace Clippy passed. A separate GPU-required test rendered red rings from a reopened edit with unchanged alpha. Rejected alias and duplicate edits left the document bytes unchanged.
- The full Rust 1.99.0 gate passed with exit 0, including workspace, GPU and Wasm checks. A separate GPU-required run verified the rendered result.
- Ordinary symbol color properties, new assignments, code-component defaults and external Figma import remain unverified.

### 2026-12-17T010605Z shader-fill-number
- [x] Edit an existing literal slider number on a custom fill with `set_shader_fill_number` and a named Design panel field. Colors and numbers share one resolver: a single custom fill owner, a definition used once and one literal assignment. A number also needs a slider definition whose literal minimum is below its literal maximum. The operation rejects a value outside that range. The Design panel field stops at the ends of the range.
- The public fixture has eleven such slider assignments, each a literal float with literal float bounds. The engine regression failed on the unknown operation before the change. Tests cover save and reopen, undo and redo, and unchanged bytes after each rejected edit: out of range, not a finite 32-bit float, an alias, a duplicate assignment, a missing maximum, an alias maximum and a reversed range. A maximum that is not finite cannot be saved, so that case is checked in memory. Four mutations each failed a test: bounds not required to be finite, no range check, a reversed range accepted by the resolver, and no clamp in the Design panel.
- Formatting, workspace Clippy and all 1753 tests of the fig, MCP, shader and app crates passed on Rust 1.99.0 with the fast profile. A GPU-required test confirmed an edited and reopened slider changes the shader output. An out-of-range value is rejected before narrowing to f32. The full gate passed with exit 0, including GPU and Wasm checks.
- Not verified: the slider step, select controls, definition defaults, new assignments and import into Figma.

### 2026-12-17T020348Z shader-fill-select
- [x] Pick an option of an existing literal numeric select on a custom fill with `set_shader_fill_select` and a named Design panel select (`Fill shader select 1`). It shares the single-owner, single-use-definition, literal-assignment resolver. A select also needs a `NUMBER` definition with a `SELECT` control, at least one option, every option a nonempty distinct label with a distinct finite literal `FLOAT`, and a current value that equals one option. The operation accepts only an option's exact stored number and writes nothing else.
- The public fixture has one such assignment (three options, on a fill that also assigns sliders, a color and a point). The engine tests failed on the unknown operation and the inspector test on the missing control before the change. Tests cover save and reopen, one undo and redo, the other assignments and fills unchanged, and unchanged bytes after each rejected edit: not a finite 32-bit float, between options, past the last option, off by a rounding error, an alias or duplicate or legacy assignment, a current value outside the options, no options, an empty, blank, missing or duplicate label, a duplicate value, an alias, non-float or non-number option, a duplicate definition, a definition that is not a select, a slider or color operation aimed at the select, a select operation aimed at a slider, and a batch whose second edit is bad. An option that is not finite cannot be saved, so that case is checked in memory. Mutations each failed a test: no distinct options, blank labels allowed, current value not required to be an option, nearest-match instead of exact, and the Design panel sending the wrong option.
- A GPU-required test confirmed that changing an assigned select and reopening the file changes the public shader output. The full Rust 1.99.0 gate passed with exit 0, including GPU and Wasm checks.
- Not verified: select options that are strings, select definitions without a current assignment, new assignments and import into Figma.

### 2026-12-17T025354Z shader-bool-default
- [x] Toggle an existing literal boolean default of a custom fill's shader with `set_shader_bool_default { component, prop, value }` and a named Design panel toggle (`Fill shader boolean default 1 <parameter>`). The edit writes only `varValue.value.boolValue` on the `BOOL` definition of the single `CUSTOM_FILL` code component, so it changes every fill that uses that shader. It creates no `componentPropAssignments`, because the public fixture stores no boolean paint assignments (57 `BOOL` definitions, all literal defaults). Duplicate definition IDs, non-literal or non-boolean defaults and shared or ambiguous owners are refused or not shown.
- The engine test failed on the unknown operation and the inspector test on the missing control before the change. Both pass: the engine test checks the flipped default, save and reopen, no new assignment, and a byte-for-byte undo; the inspector test checks the toggle, reopen and undo.
- Not verified: a GPU pixel check that the edited default reaches the shader output after reopening, per-paint boolean overrides (Figma may store them differently), string-typed parameters, and import into Figma.

### 2026-12-17T033335Z motion-vector-keys
- [x] Edit the point of an existing `VECTOR` motion keyframe with `set_keyframe_vector { track, time_us, x, y }` and X and Y fields in the Keyframes card (`<property> key N x`). It writes only `keyframeValue.value.vectorValue` and keeps the key's id, easing and other fields; it refuses a time with no key, a `FLOAT` track and non-finite values, and never inserts. `motion.fig` stores 20 such keys on translation and scale XY tracks.
- The engine test failed to compile before the change (missing operation) and the panel test failed on the missing Keyframes card. Both pass, with save and reopen and undo; the numeric keyframe panel test still passes.
- Probed and not implemented, with evidence in the parity inventory: nested list numbering and list start offsets, shader circle-point, colour-point and transform parameters, and child moves in implicit grids.
- Not verified: moving, adding or removing vector keys, colour, string and boolean keys (absent from public fixtures), and import into Figma.

### 2026-12-17T040017Z grid-reflow
- [x] Solve explicit `GRID` frames with `gridReflowEnabled` by sibling order, row by row, ignoring stale child anchors. Evidence: a frame built in Figma (2 columns, 7 explicit rows, automatic positioning) saved before and after moving one child from the 7th to the 4th sibling; only sibling order changed, `gridReflowEnabled` stayed true, and the children's stored positions follow sibling order. figstudio's solver reproduced all 7 stored positions in both states. A reflow grid whose children need more rows than it stores is refused, and `grid_cell_tracks` returns none for it so no anchor is written.
- The new test `a_reflowing_explicit_grid_places_children_by_sibling_order` failed on "gridReflowEnabled is not supported" before the change and passes after; the public-fixture grid recheck is unchanged (674 children within 0.5 px, 13 grids with automatic tracks still skipped). The Figma files are not committed: they carry the whole draft and the saving account, so the test rebuilds the grid from the measurements.
- Not verified: moving a child on the canvas (still fails closed, Figma reorders siblings), reflow without explicit tracks, rows added by Figma when a grid overflows, and how Figma sizes empty rows.

### 2026-12-17T043316Z shader-circle-point
- [x] Edit an existing literal circle point of a custom fill with `set_shader_fill_circle_point { target, index, prop, center_x, center_y, radius, angle }` and four named Design panel fields (`Fill shader point N x|y|radius|angle`). It shares the single-owner, single-use-definition, literal-assignment resolver, needs a `CIRCLE_POINT` definition and finite literal numbers, and stops a radius at the definition's literal `minRadius`/`maxRadius` (the panel clamps; the operation refuses). It writes only `varValue.value.circlePointValue`.
- Decision corrected by evidence: the plan was to write both the legacy `value` and `varValue`, on the report that they hold the same point. Both public assignments (2 of 2) instead hold a zeroed legacy placeholder (center 0,0, radius 0, angle 0) beside a real `varValue` (for example radius 144 and radius 76.3), so Figma itself leaves the legacy copy stale and the shader runtime reads `varValue` first. Writing both copies would put a value there Figma never does, so the legacy copy is left untouched and the test asserts that.
- The engine test failed on the unknown operation and the inspector test on the missing control before the change; both pass, with save and reopen, a byte-for-byte undo and refusals (radius below, above, NaN, infinite, beyond f32). A GPU-required test shows an edited, reopened point changes the shader's pixels.
- Not verified: that Figma itself reads `varValue` and not the legacy copy (inferred from its own files), editing the center in percent or raw units beyond the stored number, `COLOR_POINT` (no assignments exist) and import into Figma.

### 2026-12-17T050638Z nested-list-numbering
- [x] Ordered list markers count per level, as Figma draws them. Evidence: a text layer built in Figma with the lines alpha (level 1), beta (level 2), ga (level 1), delta and eps (level 3), zeta (level 1) draws `1. alpha`, `a. beta`, `2. ga`, `i. delta`, `ii. eps`, `3. zeta`, and its saved lines carry `indentationLevel` 1, 2, 1 (level 1 is the top level) with `isFirstLineOfList` true on the first line of each run. `list_markers` (shared by the renderer and the editor's auto-size) now keeps one counter per level, restarts a deeper level after a shallower line, picks the style by level (decimal, lowercase letters, lowercase roman numerals), and still ends the list on a bullet or plain line. Indent per level stays 1.5 em, which matches the Figma measurement.
- The new tests (`edit_list_markers.rs`) failed before the change (`1. 2. 3. 4. 5. 6.` for that list) and pass after.
- Earlier gaps in custom starts, nested styles and pixel comparison are revisited below.

### 2026-12-17T080507Z motion-exports-gradient-handles-and-list-checks
- [x] Route MP4 and GIF settings through the motion encoder. The batch failed on unsupported formats before the change. Both files in the test ZIP decoded to 45 frames over 1.5 seconds with multiple distinct frames. The inspector test first failed on the missing GIF choice and now verifies format, suffix, stored frame rate, reopen and undo. The GIF row was constructed using a supported schema.
- [x] Edit radial and angular centres and both rims in layer coordinates. A centre move keeps both axes, including when it lands on an old rim. The first implementation rejected that move. The rotated radial and angular canvas tests check independent axes and undo. The two-endpoint patch remains available for whole-transform replacements.
- [x] Compare list rendering with a Figma PNG at 1x. Both stored-outline renders measured 124 by 180 pixels. The mean absolute alpha difference was 0.47 on a 0–255 scale. Rebuilt text uses estimated advances. The custom-start test originally showed 1 and 2, and now shows 7 and 8 with the same offset of six on both lines. Figma also confirmed numbering at levels four and five, a nested restart, a same-level bullet restart and the first letter after z.
- Grid follow-up to the previous entry on reflow. Reordering a child changed its sibling position, transforms and some anchor metadata. The solver matched all seven positions before and after. The Move operation uses the nearest child origin as an approximation of the drop target.
- Remaining checks include Figma reimport, motion quality options, exact fallback font metrics and browser playback. No draft data or exported images are included.

### 2026-12-17T085400Z shader-boolean-gpu
- [x] Verify a literal shader boolean default edit after save and reopen with a required GPU. The public fixture resolves one editable default; flipping it changed the shader pixels. A run with the edit omitted failed, then the restored edit passed. Figma import remains unverified.


### 2026-12-17T090500Z vector-keyframe-time
- [x] Move and remove vector keyframes in the motion panel. Moving checks the track's bound type and every key's type, keeps ids, values and easing, and refuses time collisions. A fixture test covers move, delete, reopen and undo; it failed against the FLOAT-only check and passes now. A panel test moves and removes a key. Figma reimport and playback remain unverified.
