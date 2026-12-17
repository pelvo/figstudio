# Local Figma Design Editing Parity Inventory

**Scope:** editing content in local Figma Design `.fig` files with figstudio's desktop or browser app, including its engine, controls, renderer, save/reopen behavior, and interoperability with Figma.

**Comparison date:** 2026-12-14. Figma changes frequently; confirm each product capability against the linked Figma Learn pages and an imported public file as the corresponding implementation phase begins.

**Out of scope:** Figma account services and adjacent products: multiplayer/cursors/presence, cloud version history, file permissions, publishing or consuming team libraries, plugins/widgets, Dev Mode backend, comments and collaboration threads, FigJam, Slides, Sites, Buzz, Make and hosted Figma Motion services. The Figma help page for Save a local copy explicitly says comments and version history are omitted from a local `.fig`. Do not treat recreating these cloud services as a local editor parity item.

## How to read the inventory

| State | Meaning |
|---|---|
| **Core** | A common local operation and its basic data path are implemented. This is not a claim of full parity or exact rendering. |
| **Partial** | Some operations work, but named Figma behaviors or controls are incomplete. |
| **Missing** | No usable local engine/UI path was found. |
| **Boundary** | The item needs an account service or data that a local `.fig` does not contain. |
| **Worktree follow-up** | A local change may exist, but is not confirmed in the pushed commit until gate and CI pass. |

The baseline was recorded at `c24e2c3`. The branch plan records subsequent checks and limitations. Rows marked as worktree follow-ups describe the baseline. Updated rows reflect local checks through 2026-12-16.

**Every feature's done condition:** (1) user-visible operation; (2) engine mutation and file remains writable; (3) test that fails before a bug fix; (4) save/reopen test; (5) Figma import/interoperability test where the file supports it; (6) renderer screenshot or measurement for visible output. Unsupported data is retained, surfaced and counted. A feature is not “parity” merely because a field was observed in a `.fig` schema census.

## P0 — parity matrix

### P1 — everyday design editing

| Capability | Current figstudio coverage | Remaining local gap | Acceptance evidence |
|---|---|---|---|
| Page/file and layer model | **Core:** pages, frames, groups, sections, component sets, instances, selection, layer tree, save and local undo. | Audit page-level editing, frame/section nesting, selection edge cases and every visible layer kind. | Public fixtures plus constructed docs: create/select/reparent/reorder/rename/delete, undo/redo, save/reopen and open in Figma. |
| Select and arrange | **Core:** single/multi-select, marquee, move, resize, rotate, alt-duplicate, snapping/guides, align, distribute, z-order, flip, group, ungroup, frame selection. | Audit lock, hidden layers, nested transforms, unequal scale, rotated parents and keyboard-only routes. | Gesture and keyboard UI tests, property assertions, screenshot at rotated/nested and narrow canvas sizes. |
| Base shapes and text creation | **Core:** frame, section, rectangle, ellipse, line, text, pen; **worktree follow-up:** star and polygon plus shortcuts and editable count/inner radius. | Arc controls, arrowheads, pencil/freehand brush, slice creation, and other current toolbar shape modes. | Every tool produces the correct node kind/fields; selection, edit, save/reopen and screenshot. |
| Solid fills | **Core:** multiple solid fills/strokes, colour, alpha/opacity, visibility and variables/styles on supported paths. The inspector lists paints top first and offers per-paint blend and reorder controls. | Verify mixed paint types, linked styles and Figma blend fidelity. | One test per operation and public-file save/reopen; screenshots for alpha/blend. |
| Gradients | **Core:** linear/radial/angular/diamond, stop colors/opacity/positions, add/remove, scale and transform; **worktree follow-up:** draggable endpoints. | No handles for gradients beyond two endpoints; angular/diamond-specific controls; inspect interpolation, duplicate stops, transformed/nested layers, multi-paint handling, and Figma save/import. | Before/after failure proof, stop and handle tests, screenshot and Figma imported-file check for each kind. |
| Image fills | **Core:** picker/replacement, fill/fit/crop-mode/tile, rotation; one atomic image import/replacement operation. **Worktree follow-up:** native and browser picker path. | Interactive crop/reposition handles, crop-region editing, adjustment filters (exposure, contrast, saturation, temperature, tint, highlights, shadows), tile-scale control, multiple source behavior, animated GIF/video semantics. A new image source picker is not an image editor. | Corrupt/oversized file recovery, replacement preserves crop/filter settings, undo/redo and save/reopen, screenshots of each scale/filter state, Figma import. |
| Pattern/custom/video paints | **Missing/partial:** `PaintSpec` supports solid, gradients and image. Existing literal color, opacity, slider number, numeric select and circle-point assignments, and literal boolean defaults of the shader definition (shared by every fill that uses it), on custom fills are editable in the file. Displaying the result requires shader source and runtime support. | Pattern fill authoring, video playback, aliases and shader definitions remain open. Probe of `shaders.fig`: 16 `COLOR_POINT` definitions have no paint assignment (editing would mean creating one); no transform parameter exists. The 2 `CIRCLE_POINT` assignments are editable (center, radius within the definition's bounds, angle): each carries a legacy `value` that is a zeroed placeholder beside the real `varValue`, so Figma itself leaves the legacy copy stale and the edit writes only `varValue`. | Public constructed and imported fixtures, no silent data loss, frame-accurate visual tests where playable. |
| Stroke editing | **Core:** paint ordering and blend modes, weight, alignment, caps, joins, dashes and independent side weights. | Arrowheads, advanced brush/variable-width strokes, per-side paint semantics and exact scale behavior. | round-trip, undo, transform/scale test and screenshots. |
| Effects | **Core/partial:** drop and inner shadows, foreground/background blur, noise and texture; effects can be added, removed and reordered. Shadows, noise and texture have individual blend selectors. Whole-layer drop shadows support separate blending with bounded source capture. | Glass, nested or oversized blended shadows, spread on whole layers and richer parameters. Figma currently exposes multiple shadow layers and newer effect kinds. | Per-effect operation + render tests; performance budget for large/complex layers. |
| Auto layout | **Partial.** Child bounds and row/column spans, plus Fixed, Fill and Hug tracks keyed by the first child starting in a track. Weighted sharing respects content minima. Explicit rows and columns support anchored cells and sizing empty tracks by ID. Children can align independently on both axes across their entire span. A single anchored child can move to a free row and column in an explicit grid. Recalculation preserves the positions of 674 visible in-flow children in 37 public grids. Independent track bounds remain read-only. | Verify implicit track keys, empty Hug sizing, Auto defaults and oversized cells with Figma. Independent minimum/maximum editing remains open. A Figma-authored 2 x 7 grid (frame saved before and after moving one child from the 7th to the 4th sibling) stores explicit tracks with `gridReflowEnabled`, and a move changes only sibling order: children then sit row by row in sibling order and their stored anchors go stale. Such grids are now solved by sibling order (all 7 positions match the Figma file in both states); a grid whose children need more rows than it stores is refused, cell edits are unavailable while it reflows, and moving a child on the canvas still fails closed instead of reordering siblings. | Constructed tree fixtures spanning wrap/grid/min-max; screenshots of each flow; resize children and save/reopen in Figma. |
| Layout guides | **Core/partial:** square, rows and columns; size, count, gap, alignment, visibility, color, margin and offset controls. Selected frames show clipped guide bands. | Verify multiple guides and rotated frames against Figma. Current Figma terminology is “layout guides”; do not conflate with auto-layout grid. | Schema round-trip plus screenshots on multiple frames; compare values with Figma. |
| Typography | **Core/partial:** canvas editing and IME, font family and style, size, line height, letter spacing, alignment, case, decorations, range styling, resizing, feature and axis settings, paragraph indent and spacing, numbered and bulleted lists, HTTP(S) links, truncation and line limits. Auto-sizing accounts for paragraph spacing, indentation, soft breaks, list margins and letter spacing across UTF-16 style ranges. | Verify estimated advances and wrapping with actual fonts, imported list metadata, list start offsets (public fixtures store one `listStartOffset` of 1 and no drawn number, and Figma has no control for it, so the meaning is unknown), numbering past level 3 and bullets between ordered lines (nested ordered numbering is done for levels 1 to 3: 1., a., i., counted per level, as drawn by Figma), link targets, per-font ranges, shaping, wrap style, hanging punctuation and text-style propagation. | Tests for each top-level and range setting; fontdb-backed tests; style-table/variable parity; screenshots; save/reopen with Figma. |
| Vector editing | **Core/partial:** pen path, vertex drag, curve handles, add/remove vertex and segment, split, boolean, mask, flatten, outline stroke, ellipse arcs and Shape Builder for up to eight sibling layers. | Separate disconnected regions with identical layer membership, vector network regions/joins, lasso/vector sub-selection, drawing primitives in Figma Draw, variable-width/brush strokes, and robust per-segment fill/stroke editing. | Geometry-level tests and screenshot for each operation; exact exported SVG and Figma reopen. |
| Export | **Core/partial:** export settings and PNG/SVG/bitmap paths. | Audit JPG/PDF, background, suffix, explicit dimensions, scale, multiple formats and batch export behavior. | Image dimension/bytes and visual comparison plus `.fig` export setting save/reopen. |

### P2 — design systems and prototyping

| Capability | Current figstudio coverage | Remaining local gap | Acceptance evidence |
|---|---|---|---|
| Components/instances | **Core/partial:** create, detach, swap main component, variants, boolean, text, number and instance-swap properties, slot definitions, preferred values, nested overrides and reset paths. | Slot content, additional property types and full nested override propagation. Public color assignments belong to custom fills. Ordinary symbol color binding remains unverified. Library publish/consume is server-side and excluded. | Variant/override construction, nested save/reopen, property controls and screenshots. |
| Styles | **Partial:** common fill/text styles and bindings. | Effect and grid styles, complete text style properties (including OpenType/lists), detach/apply/mixed state and bulk update semantics. | Create, apply, edit and reopen styles; styled instances update as Figma does. |
| Variables | **Partial.** Collection and mode editing, aliases, scopes and platform syntax. The Variables button opens Assets. Scope-filtered bindings cover selected number fields and solid fill and stroke colours. | Confirm scope mappings, mode inheritance, gradient stops, multi-selection and consumer coverage. | Matrix tests of type × mode × alias × binding, resolved screenshot, save/reopen and circular-alias validation. |
| Prototype authoring | **Partial.** Supports multiple actions, Set variable and typed equality or inequality conditions with editable Then and Else branches. Complex imported conditions stay read-only. | Variable mode actions, more expression types, legacy action coverage, independent transitions per action and Figma interoperability remain open. | Every action and trigger gets a UI + engine test, invalid reactions preserved; Figma imports and plays saved files. |
| Prototype playback | **Partial.** Preview plays named transitions, custom curves, estimated spring presets, Smart Animate and simple variable comparisons. | Verify layer matching, custom spring parameters, nested and unmatched layers, scrolling and overlay combinations against Figma. | Timed screenshots/videos against Figma for each transition and progress state; no black/missing frame. |
| Motion/keyframes | **Partial.** The Motion panel plays and exports timelines. The Keyframes card inserts, edits, moves and deletes numeric keys on existing tracks and offers linear and cubic presets. | The x and y of existing `VECTOR` keys (translation and scale XY, 20 in `motion.fig`) are editable in the panel and engine; moving or adding them is not. Colour, string and boolean keys appear in no public fixture, so they stay unsupported. Create tracks, bind properties and verify edited timelines and presets in Figma. | Controlled public `.fig` probes, engine round-trip and timeline screenshots/video; import edited file into Figma Motion. |

### P3 — local content and workflow

| Capability | Current figstudio coverage | Remaining local gap | Boundary / acceptance |
|---|---|---|---|
| Comments and threads | **Boundary.** Figma's local-copy documentation explicitly excludes comments/version history. | Do not claim local `.fig` comment parity. A separate figstudio-owned notes feature would require an explicit product decision and storage model; account-backed threads require a backend. | Document as excluded. If local notes are later requested, distinguish them from Figma comments and verify persistence separately. |
| Annotations/measurements | **Partial.** Annotation, category and measurement operations, a layer menu entry, and an editor overlay for selected layers. | Verify category persistence, local measurement references, geometry tracking and the overlay against Figma. | Construct, edit, move with target, delete, save/reopen and Figma import; measurements must track geometry. |
| Brush and slice layers | **Missing/partial.** Schema census observes `BRUSH` and `SLICE`; no complete creation/edit operations/UI found. | Discover native file data (brush strokes, raster/vector backing, slice bounds and export behavior) before choosing an engine model. | Public Figma-generated probes, edit tests, export and round-trip. Do not infer from node type names. |
| Advanced text interactions | **Missing/partial.** Text core exists; OpenType and variable-axis editing, list and hyperlink authoring are not complete. | Add features according to font metadata and `.fig` format. | Font feature availability is font-specific; tests must include supported and unsupported axes/tags. |
| Other drawing and annotation tools | **Partial.** Core pen/vector tools and canvas shapes exist. Figma toolbar also has additional drawing, slice, measurement and commenting tools. | Inventory product-specific tools and classify what yields local `.fig` content vs cloud workflow. | Every retained local tool creates inspectable, writable data; unsupported tools visibly disabled rather than silently emulated. |

### Rendering fidelity (cross-cutting P1/P2)

`docs/APPROXIMATIONS.md` is the source of truth for individual counters and fixes. Its numeric baseline was measured on a private large document in 2026-10; those figures are historical and must not be used as public or current prevalence statistics. Re-measure with public fixtures or synthetic documents.

| Renderer gap | Current behavior | Required work |
|---|---|---|
| Complex shadows | Some cast from an approximate fill silhouette; some secondary/inner shadows skipped | Render the whole layer to offscreen alpha, spread/erode and composite; preserve effects and performance budgets. |
| Instance ink under inherited scale | Corner radii and dashes now scale with uniform inherited scale. | Stored outlines, effects and stale glyphs still require comparison and correction. |
| Open-vector inside strokes | Some INSIDE alignment approximated | Clip to an exact fill region; validate open/compound vectors. |
| Rebuilt vector paint styles | Some per-vertex/segment styled fills skipped | Preserve style IDs during network rebuild and resolve overrides. |
| Gradients | Diamond gradient drawn exactly (L1 distance, per-pixel; SVG embeds it as an image); endpoint transforms/interpolation and color spaces not compared with Figma | Exact diamond and Figma interpolation/opacity behavior; compare public gradient strips. |
| Image fills | Image rendering exists; crop transforms and filters may be incomplete | Match crop/reposition, filters, tile/rotation, alpha and export against Figma. |
| Text | Fallback truncation, decorations, shaping/skip-ink, variable/OpenType paths differ | Implement format-supported shaping/ellipsis/decoration; count limits visibly; compare screenshots. |
| Emoji | Some sequences/colour formats approximate or skip; browser depends on installed fonts | Native full cluster/color font support and honest browser counts; tests with public font fixtures. |
| Boolean operations | Missing results are computed for supported rectangle and ellipse operands. Unsupported combinations still draw operands and are counted. | Verify other operands, result hit testing, masks and export. |
| Blend modes | `LINEAR_BURN` and unknown modes approximate as NORMAL; some clip/filter interactions differ | Exact compositing where practical; counters for the remainder. |
| Prototype transitions | Smart Animate plays in Preview. Custom cubic controls and estimated spring presets are supported. | Compare timed output and overlay stacking with Figma, including custom springs. |

## P0 — sources and verification baseline

### Project evidence

- `docs/EDITING-PLAN.md`: original E0–E3 engine and U1–U8 controls plan.
- `docs/EDIT-COVERAGE.md`: 10-file schema census, 666 schema definitions, 622 `NodeChange` fields and 216 observed active fields. This is a schema/fixture census, **not** Figma product parity.
- `docs/APPROXIMATIONS.md`: per-counter implementation and the existing proposed renderer fixes.
- Source inspection: `crates/fig/src/edit/ops/mod.rs`, `crates/fig/src/edit/specs.rs`, `crates/render/src`, `apps/figstudio/src/editor`, `apps/figstudio/src/canvas.rs`, and the public fixture tests.
- Current branch baseline when this matrix was created: PR #91 at `c24e2c3`; worktree follow-ups (canvas gradient drag, image picker, S/Y shortcuts and shape point controls) are separate until their gate and CI finish.

### Figma Learn sources

These official Figma Help Center pages were returned by live web search on 2026-12-14. They describe the product surface to audit, not proof of implementation parity.

- [Access design tools from the toolbar](https://help.figma.com/hc/en-us/articles/360041064174-Access-design-tools-from-the-toolbar); [Shape tools](https://help.figma.com/hc/en-us/articles/360040450133-Shape-tools); [Edit vector layers](https://help.figma.com/hc/en-us/articles/360039957634-Edit-vector-layers).
- [Adjust the properties of an image](https://help.figma.com/hc/en-us/articles/360041098433-Adjust-the-properties-of-an-image); [Apply effects to layers](https://help.figma.com/hc/en-us/articles/360041488473-Apply-effects-to-layers).
- [Guide to auto layout](https://help.figma.com/hc/en-us/articles/360040451373-Guide-to-auto-layout-in-Figma); [Create layout guides](https://help.figma.com/hc/en-us/articles/360040450513-Create-layout-guides).
- [Explore text properties](https://help.figma.com/hc/en-us/articles/360039956634-Explore-text-properties); [Use OpenType features](https://help.figma.com/hc/en-us/articles/4913951097367-Use-OpenType-features); [Use variable fonts](https://help.figma.com/hc/en-us/articles/5579502031511-Use-variable-fonts).
- [Explore component properties](https://help.figma.com/hc/en-us/articles/5579474826519-Explore-component-properties); [Create and use slots](https://help.figma.com/hc/en-us/articles/38231200344599-Create-and-use-slots-in-Figma-Design).
- [Overview of variables, collections and modes](https://help.figma.com/hc/en-us/articles/14506821864087-Overview-of-variables-collections-and-modes); [Create and edit styles](https://help.figma.com/hc/en-us/articles/360038746534-Create-and-edit-styles).
- [Prototype actions](https://help.figma.com/hc/en-us/articles/360040035874-Prototype-actions); [Multiple actions and conditionals](https://help.figma.com/hc/en-us/articles/15253220891799-Multiple-actions-and-conditionals).
- [Explore Figma Motion](https://help.figma.com/hc/en-us/articles/41274629073303-Explore-Figma-Motion); [Create animated components](https://help.figma.com/hc/en-us/articles/41307940738967-Create-and-use-animated-components).
- [Comment on prototypes](https://help.figma.com/hc/en-us/articles/360039824594-Comment-on-prototypes); [Save a local copy](https://help.figma.com/hc/en-us/articles/8403626871063-Save-a-local-copy-of-files) (comments and version history are omitted from local copies).

## P0 — delivery plan and done conditions

Each feature must record one of four verdicts: **implemented**, **partial**, **not implemented**, or **external boundary**. Partial means the remaining behavior is named. Unknown format behavior is a probe task, not a guessed feature implementation.

1. **P0 Inventory:** this matrix and its cited product/format boundaries. Update the status from working-tree to committed/CI once verified.
2. **P1 Everyday editing:** add image crop/adjustments; complete fills/strokes/effects; finish auto-layout/grid; typography and text; vector/drawing. For each: operation, UI, undo, save/reopen, renderer/export, Figma import and public test.
3. **P2 Systems/prototype:** component slots/properties, styles, variable scopes/modes, multi-action/conditional prototype actions and accurate playback.
4. **P3 Local content/workflows:** annotation/measurement, brush/slice and motion/keyframes only after probing the local format and a Figma-created public fixture. Comments remain a cloud boundary.
5. **Rendering fidelity:** work counter-by-counter from `APPROXIMATIONS.md`; build public synthetic cases, measure counters and rendering cost, and keep unsupported cases counted.
6. **Final verification:** full platform gate, wasm build, Windows/Linux checks, dark/light native screenshots, public-fixture save/reopen in Figma, evidence receipt, privacy review, reviewable commits, push and CI.

**Completion criterion:** every row is either implemented and verified, or has a source-backed external/format boundary and a shipped local alternative where one is meaningful. A green test suite alone does not establish visual parity.
