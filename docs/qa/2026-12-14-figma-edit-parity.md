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
| Base shapes and text creation | **Core:** frame, section, rectangle, ellipse, line, text, pen, star, polygon, Pencil and Slice. Ellipses have arc controls, and stars and polygons have editable point counts. | Native brush strokes and other Figma Draw tools. | Every tool produces the correct node kind and fields. Check selection, edit, save/reopen and screenshot. |
| Solid fills | **Core:** multiple solid fills/strokes, colour, alpha/opacity, visibility and variables/styles on supported paths. The inspector lists paints top first and offers per-paint blend and reorder controls. | Verify mixed paint types, linked styles and Figma blend fidelity. | One test per operation and public-file save/reopen; screenshots for alpha/blend. |
| Gradients | **Partial.** Linear and diamond use two endpoints. Radial and angular have a centre and two independent rim controls. Moving the centre translates both axes. Moving a rim preserves the opposite axis. Supported files can bind colour variables to individual stops. Bindings follow their stops through insert, remove and reorder. | Compare interpolation, duplicate stops, nested transforms, multiple paints and reimport with Figma. | Round-trip a rotated ellipse, drag angular handles, undo and reject degenerate edits. |
| Image fills | **Core:** native and browser image replacement, fill/fit/crop/tile, rotation, tile scale, adjustment filters and on-canvas crop pan and uniform corner scaling. | Verify multi-source image behavior, animated GIF/video semantics and crop gestures against Figma. | Corrupt/oversized file recovery, replacement preserves crop/filter settings, undo/redo and save/reopen, screenshots of each scale/filter state, Figma import. |
| Pattern/custom/video paints | **Partial.** Rectangular START-aligned patterns render their source through the normal nested-component walker, including assigned slots. Figma exports verified spacing against the scaled tile size. Shader literal assignments remain editable. | Pattern authoring, other tile types and alignments, negative spacing, video playback, aliases and shader definitions remain open. Pattern sampling and SVG output count as approximated. | Public constructed and imported fixtures, no silent data loss, frame-accurate visual tests where playable. |
| Stroke editing | **Core:** paint ordering and blend modes, weight, alignment, caps including arrowheads, joins, dashes and independent side weights. | Advanced brush and variable-width strokes, per-side paint semantics and exact scale behavior. | Round-trip, undo, transform/scale test and screenshots. |
| Effects | **Partial.** Drop and inner shadows, foreground/background blur, noise and texture can be added, removed and reordered. Shadows, noise and texture have individual blend selectors. Whole-layer drop shadows support separate blending and positive and negative spread within a bounded raster capture. | Glass, nested or oversized blended shadows and richer parameters. | Per-effect operation and render tests, plus a performance budget for large or complex layers. |
| Auto layout | **Partial.** Child bounds and row/column spans, plus Fixed, Fill and Hug tracks keyed by the first child starting in a track. Weighted sharing respects content minima. Explicit rows and columns support anchored cells and sizing empty tracks by ID. Children can align independently on both axes across their entire span. A single anchored child can move to a free row and column in an explicit grid. Recalculation preserves the positions of 674 visible in-flow children in 37 public grids. Independent track bounds remain read-only. | Verify implicit track keys, empty Hug sizing, Auto defaults and oversized cells with Figma. Independent minimum/maximum editing remains open. A Figma-authored grid with reflow enabled places children in sibling order even when anchors are stale. Moving a child uses the nearest flow child's origin to choose a sibling position. The solver matched all seven positions in each of two saved states. Extra rows and direct anchor edits in reflow grids are unsupported. Verify pointer placement, spans and empty rows against Figma. | Constructed tree fixtures spanning wrap/grid/min-max; screenshots of each flow; resize children and save/reopen in Figma. |
| Layout guides | **Core/partial:** square, rows and columns; size, count, gap, alignment, visibility, color, margin and offset controls. Selected frames show clipped guide bands. | Verify multiple guides and rotated frames against Figma. Current Figma terminology is “layout guides”; do not conflate with auto-layout grid. | Schema round-trip plus screenshots on multiple frames; compare values with Figma. |
| Typography | **Core/partial:** canvas editing and IME, font family and style, size, line height, letter spacing, alignment, case, decorations, range styling, resizing, feature and axis settings, paragraph indent and spacing, numbered and bulleted lists, HTTP(S) links, truncation and line limits. Auto-sizing accounts for paragraph spacing, indentation, soft breaks, list margins and letter spacing across UTF-16 style ranges. Imported list starts use the stored offset. Figma checks covered five levels, the transition from z to aa and a same-level bullet restart. | Verify estimated advances and wrapping with actual fonts, wide list markers, link targets, per-font ranges, shaping, wrap style, hanging punctuation and text-style propagation. | Tests for each top-level and range setting; fontdb-backed tests; style-table/variable parity; screenshots; save/reopen with Figma. |
| Vector editing | **Partial.** Pen, lasso, vertex and curve editing, split, boolean, mask, flatten, stroke outline, arcs and Shape Builder are supported. Disconnected regions with the same membership are selectable separately. | Vector-network regions and joins, Figma Draw primitives, variable-width/brush strokes, and per-segment fill/stroke editing. | Geometry tests and screenshots; exported SVG and Figma reopen. |
| Export | **Partial.** Export rows support PNG, JPG, SVG, PDF, MP4 and GIF where the schema permits. PNG, JPG and SVG text exports can use Figma's text bounding box instead of ink bounds. Figma's PNG output keeps the frame's own fill and stays transparent beyond that fill. `backgroundType` is preserved when stored, but Figma exposes no matching export-row toggle; local export does not apply SOLID/GRID modes and reports them as unsupported. | Absolute-bounds flags on non-text or unsupported formats, and PDF scaling need verification or implementation. Browser MP4 and PDF rows need desktop support. | Decode both animated formats, measure PNG pixels, and check editable settings after save and reopen. |

### P2 — design systems and prototyping

| Capability | Current figstudio coverage | Remaining local gap | Acceptance evidence |
|---|---|---|---|
| Components/instances | **Partial.** Component properties, variants, nested overrides and assigned slot children resolve through the shared instance walker. Slot children are also available to inspection and hit testing. | Slot assignment authoring, additional property types and complete nested override propagation. Ordinary symbol color binding remains unverified. Library publish/consume is server-side. | Variant/override construction, nested save/reopen, property controls and screenshots. |
| Styles | **Partial.** Paint, text, effect and grid styles have local editing and binding. Text style propagation covers 24 fields, and mixed style selections show Mixed. | Verify text-style overrides, range-level mixed state and bulk update semantics against Figma. | Create, apply, edit and reopen styles. Check that a bound text layer keeps its local overrides. |
| Variables | **Partial.** Collection and mode editing, aliases, scopes and platform syntax. The Variables button opens Assets. Scope-filtered bindings cover selected number fields and solid fill and stroke colours. | Confirm scope mappings, mode inheritance, gradient stops, multi-selection and consumer coverage. | Matrix tests of type × mode × alias × binding, resolved screenshot, save/reopen and circular-alias validation. |
| Prototype authoring | **Partial.** Supports multiple actions, Set variable, Set variable mode, per-action transition overrides, typed comparisons and nested AND/OR/NOT conditions. Two Figma-authored AND actions read back when isolated. | Figma reimport and OR/NOT samples, unsupported expressions and legacy actions, and transition controls for actions inside conditional branches. | Each supported action has engine and UI coverage. Figma imports and plays saved files. |
| Prototype playback | **Partial.** Preview plays named transitions, custom curves, estimated spring presets, Smart Animate, Set variable mode and supported compound conditions. | Verify layer matching, custom spring parameters, nested and unmatched layers, scrolling and overlay combinations against Figma. | Timed screenshots/videos against Figma for each transition and progress state. |
| Motion/keyframes | **Partial.** The Motion panel plays and exports timelines. Numeric and VECTOR keys can be inserted, edited, moved and deleted. Files with an existing track accept new opacity, width, translation and scale tracks. | Create timelines in files without tracks, support remaining property and value types, and verify edited timelines and presets in Figma. | Controlled public `.fig` probes, engine round-trip and timeline screenshots/video. Import an edited file into Figma Motion. |

### P3 — local content and workflow

| Capability | Current figstudio coverage | Remaining local gap | Boundary / acceptance |
|---|---|---|---|
| Comments and threads | **Boundary.** Figma's local-copy documentation explicitly excludes comments/version history. | Do not claim local `.fig` comment parity. A separate figstudio-owned notes feature would require an explicit product decision and storage model; account-backed threads require a backend. | Document as excluded. If local notes are later requested, distinguish them from Figma comments and verify persistence separately. |
| Annotations/measurements | **Partial.** Annotation, category and measurement operations, a layer menu entry, and an editor overlay for selected layers. | Verify category persistence, local measurement references, geometry tracking and the overlay against Figma. | Construct, edit, move with target, delete, save/reopen and Figma import; measurements must track geometry. |
| Brush and slice layers | **Partial.** Slice layers can be drawn and exported as a region. Pencil creates stroked vectors. | Discover Figma's native `BRUSH` backing data and variable-width stroke semantics. | Public Figma-generated probes, edit tests, export and round-trip. |
| Advanced text interactions | **Partial.** OpenType features, variable axes, lists and hyperlinks have editing controls. Hanging punctuation and lists have whole-layer controls and fallback rendering. | Compare typography, hanging rules and font-specific features with Figma output. | Test supported and unsupported axes and tags for each font. |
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
