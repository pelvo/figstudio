# Approximation counters: what each one means and how to clear it

The app (the warning chip on the canvas) and the CLI report counters for things that are drawn approximately or not
drawn at all (AGENTS.md rule 6, "unsupported means counted, not hidden"). This file keeps a
record of what each counter is made of, so the work to clear it can be tracked.

The numbers come from a large private real-world file (42 pages, ~170k layers). They were
measured with a temporary debug build that printed the reason at each counter site; the
build was thrown away. Re-measure after each fix and update the table and the log below.

## Font fallback

`text_system_fonts` counts text laid out from font bytes rather than stored glyph
outlines. Native uses installed fonts; the browser uses its existing UI, CJK and
symbol faces. Both use the same approximate layout. `text_missing` still counts
text for which neither stored outlines nor usable fallback fonts are available.
Browser font arrival discards cached tiles and recordings and refreshes Recents.

## Prototype playback easing

Code: `prototype::ease_with` (`crates/render/src/prototype.rs`). Not a counter. Figma's spring
and custom-bezier transitions are played from their stored parameters, but these constants are
estimates, not checked against Figma's playback:

- Spring presets (stiffness, damping, mass 1): GENTLE_SPRING 100/15, SPRING_PRESET_ONE 300/20,
  SPRING_PRESET_TWO 600/15, SPRING_PRESET_THREE 80/20. Taken from the motion probe's stored
  springs (the keyframe springs, not prototype actions).
- SPRING and CUSTOM_SPRING: no public file stores their constants on a prototype action, so
  they play the GENTLE stand-in (100/15).
- A spring's length is its settling time (envelope under 0.1% of the travel); the transition's
  duration stretches it, and progress is normalised to end at 1.
- CUSTOM_CUBIC uses its stored `easingFunction` control points (x clamped to 0..1); with no
  stored handles it plays CSS `ease`.

No public fixture has prototype actions, so none of these is checked against Figma playback.

## Prototype Smart Animate

Code: `smart_animate` (`crates/render/src/smart_animate.rs`). Counter: `Stats::smart_animate_approximated`
("smart animate layers approximated"). An estimate of Figma's playback, not checked against it:

- Matching (estimate): children of the same parent match when they have the same name and type,
  first with first; a matched layer's children match the same way. Hidden layers are skipped.
  Figma's exact rule is not published; this is the name-and-type form of "match by name, then by
  position".
- A matched pair moves (x, y), resizes (width, height), turns (the shorter way), fades (opacity)
  and blends its single solid fill (colour and alpha), and its corner radius, with the
  transition's eased progress. A layer without a size keeps the other layer's size.
- Cross-fades instead (counted): a pair with a gradient or image fill, a fill that is not solid
  or is more than one, a text layer whose characters differ, and a vector or boolean operation
  (its geometry is not interpolated).
- Layers only on the old screen fade out and layers only on the new one fade in, with their
  screen's own dissolve.
- Counted and drawn at once: an unmatched layer nested inside a moved layer swaps at once with
  its parent, instead of fading.
- Not drawn: a moved layer's own paint beyond one solid fill (strokes and effects keep the
  stored values at the pose).
- Preview plays a `SMART_ANIMATE` link with the composite frame (`smart_animate_preview.rs`), drawn
  on a worker at the transition's progress, and counts its estimated layers in the status bar
  while it runs. Until the first composite is back the screens' tiles play the transition. Other
  transition types are unchanged (`Transition::placement`). The worker reads a lazily opened
  document's images only for a few rounds, so a composite may lack an image that a slower read
  would show.

## Measurement (2026-10-11, branch `fix/known-gaps` at `4e36127`)

Totals over all 42 pages, `figstudio-cli render --page N --scale 0.1`:

| Counter (warning chip text) | Total | Pages |
|---|---:|---:|
| effects approximated (was "shadow effects approximated") | 5324 | 24 |
| effects skipped | 483 | 22 |
| instance ink approximated | 436 | 10 |
| stroke alignments approximated | 245 | 9 |
| paints skipped | 189 | 2 |
| text truncation ignored | 42 | 3 |

## Pattern fills

`PATTERN` paints with a rectangular tile and START alignment render the source through the
ordinary node and instance walk, then repeat an offscreen tile. A gap is a fraction of the
scaled tile size: Figma PNG measurements confirmed 50% and 100% gaps, including a 200%-scaled
tile. Assigned slot content in a source instance uses the same component-property scope as an
ordinary instance. PNG sampling near tile edges can differ from Figma's filtering, and SVG embeds a raster tile, so
supported pattern paints increment `Stats::approximated_paints`.

Unsupported tile arrangements, negative spacing, other alignments, missing sources, cycles,
excessive source nesting and cells exceeding the image/work budget are skipped and counted in
`Stats::unsupported_paints`. The actual pattern source is still drawn normally at its own location;
slot-content helper frames at page level are not independently drawn or hit-tested. Invalid or
cyclic slot assignments draw the default and increment `Stats::approximated_paints`. Video paints
remain unsupported. See the public synthetic tests in `crates/render/tests/pattern.rs`.

## What is behind each counter

### C1. effects approximated (5324, measured before noise and texture joined this counter)

Code: `effects::is_approximate`, `effects::approximate_silhouette` (`crates/render/src/effects.rs`).

| Reason | Count |
|---|---:|
| Shadow cast from the fill shape, but the node has children, strokes, style-override fills or translucent/gradient/image fills | 4873 |
| Positive spread on the fallback path (node without a fill) | 376 |
| Negative spread | 100 |
| Blend mode, compound inner shape, anisotropic blur | 0 |

Silhouette reasons seen on shadow-casting nodes (a node can have several): children ~96k,
strokes ~107k, style-override fills ~44k, translucent or non-solid fills ~5k.

**Status (2026-12-16, not re-measured on the large file):** a drop shadow now casts from the
whole drawn layer (fills, strokes, children) when it is the node's only visible drop shadow, has
no spread, the node's opacity is 1, the node has no visible blur, and the node is not `TEXT`
(`effects::casts_from_layer`, used by the drop-shadow arm in `Ctx::draw_node`). For a normal blend
and an isotropic transform this avoids the silhouette approximation. It uses vello_cpu's
filter over the layer with the existing reach, so there is no
new size cap and no alpha dilate/erode. Cost is not measured.

Spread on a single drop shadow of a node with children, strokes or other silhouette reasons, and
negative spread on any single drop shadow, now cast from the node's alpha silhouette
(`effects::spreads_silhouette`, `Ctx::draw_spread_shadow`, `morphology::spread_alpha`). The node is
drawn alone into an offscreen grid (its box grown by the effect's reach, at most the shader's
2048 px side), its alpha is dilated (positive) or eroded (negative) by an ellipse of semi-axes
|spread| device px per axis (lattice points with (x/rx)² + (y/ry)² ≤ 1: a disc when the axes match,
so rounded corners keep their curve; one van Herk/Gil-Werman pass per row offset), then the mask is
blurred, offset and tinted like any drop shadow. Not counted when drawn this way. Still counted
(see below): `TEXT`, grids over 2048 px, and content cut at the grid edge.

Still approximated (counted in "effects approximated"). Each line gives a test recipe; where a
named test exists it is in `crates/render/tests/shadows.rs` unless noted, otherwise the recipe is a
test still to be written:
- Spread on a `TEXT` node's drop shadow keeps the previous path (no new test; the count it gives is
  unchanged from before this change).
- Spread whose offscreen grid would exceed 2048 px a side, or that is cut at the grid edge by
  content that reaches past it (an unclipped frame's child): `spread_past_the_shadow_grid_is_counted_as_approximate`
  (a frame with an overflowing child and `spread: 8` gives `approximated_effects == 1`).
- `one_effect_with_multiple_limitations_is_counted_once` still counts the inner form with negative spread.
- Two or more drop shadows on a node with a fill and children or strokes: `two_shadows_on_a_child_layer_both_draw_and_stay_counted` (count 2 -> 2, both draw).
- Node opacity below 1 with children: a frame with a child, `opacity: 0.5`, one drop shadow gives 1.
- A visible blur on the node: a translucent rectangle with `[DROP_SHADOW, LAYER_BLUR]` gives 1 (the blur still applies, `a_blur_listed_after_a_drop_shadow_still_blurs_the_layer`).
- Inner shadow on a node with children or another silhouette reason: a frame with a child and `INNER_SHADOW` gives 1. Inner shadows are still drawn from the fill shape, not from the layer's inverted alpha.
- `TEXT` with run or decoration paint overrides, or emoji: `run_only_fill_paints_render_without_decoration_geometry` (`text_decoration.rs`) gives 1.
- Unsupported shadow blends, captures that exceed their limits, anisotropic transforms and compound inner shapes are covered by `oversized_shadow_keeps_the_first_and_last_child_and_counts_the_fallback`, `unapplied_blend_mode_is_counted`, `fallback_counts_unsupported_properties_and_each_skipped_shadow`, `anisotropic_blur_is_counted_for_fill_and_fallback_shadows` and `overlapping_nonzero_inner_mask_is_reported_as_approximate`.

Now exact and not counted: a single drop shadow of a stroke-only node (the fallback path already
followed the stroke alpha: `stroke_only_shadow_follows_the_stroke_alpha`); a single drop shadow of
a node with a child or a translucent fill (`child_shadow_follows_the_whole_layer`,
`complex_fill_shadows_follow_the_whole_layer`); a centred stroke outside the fill
(`stroke_outside_the_fill_casts_the_shadow`).

Not done: inner shadows from the inverted layer alpha.

### C2. effects skipped (483)

Code: the effects loop in `Ctx::draw_node` (`crates/render/src/lib.rs`).

| Reason | Count |
|---|---:|
| Second and later drop shadows on a node without fills (container frames/instances use one whole-node filter layer) | 471 |
| Inner shadow on a node without a fill shape | 12 |
| Per-node cap (8) or work budget | 0 |
| Progressive or other blurs | 0 |
| Glass (`GLASS`, needs the backdrop; not drawn) | not measured |

**Status:** the single-shadow part of the C1 fix is in; the remaining skipped cases are the
second drop shadow and the inner shadow on a node without a fill shape, which still take the
fallback path with one whole-node filter. Recipe: `fallback_counts_unsupported_properties_and_each_skipped_shadow`
(two skipped, one counted). Glass is in the section below.

### Noise, texture and glass (`NOISE`, `GRAIN`, `GLASS`)

Code: `Ctx::draw_noise` and `speck_tile` (`crates/render/src/effects.rs`); the effects loop
in `Ctx::draw_node` (`crates/render/src/lib.rs`).

Figma's **Noise** is stored as `NOISE`; its **Texture** is stored as `GRAIN`. Both are drawn
as a seeded speck tile over the fill, clipped to the fill shape, in the effect's blend mode.
Each one is counted once in "effects approximated" because:

- Figma's noise algorithm is not published. The specks come from a hash of `seed` on a
  32 by 32 tile, so the pixels differ from Figma's even with the same colours, density and
  size. `noiseSize` is the size of one speck in local units.
- `radius`, `offset`, `spread` and `clipToShape` are not drawn: the speck pattern is always
  clipped to the shape.
- `GRAIN` (Texture) does not roughen the edge of the shape; it draws the speck overlay only.
- A noise or texture on a node with no fill shape (a frame without fills) is not drawn and is
  counted in "effects skipped".

**Exact fix:** match Figma's noise output from reference renders, and for Texture draw the
shape outline displaced by the seeded roughness.

**Glass** (`GLASS`) refracts the backdrop, and the renderer has no backdrop capture, so it is
not drawn and is counted in "effects skipped". Background blur (`BACKGROUND_BLUR`) is in the
same state. **Exact fix:** capture the content below the node into a layer and sample it through
the glass displacement; both need the same backdrop pass.

### C3. instance ink approximated (pre-fix 436 nodes)

Code: `layout::approximate_ink` (`crates/render/src/layout.rs`). A node can have several
reasons.

The pre-fix sample included these reasons:

| Reason | Count |
|---|---:|
| Corner radius not scaled by an outer uniform instance scale (fixed earlier) | 1619 |
| Text with stored glyphs under an outer scale | 236 |
| Stored stroke outlines under an outer scale (fixed below) | 158 |
| Dash pattern under an outer scale (ellipses; fixed earlier) | 58 |

**Status (2026-12-16)** Inherited fill and stroke outlines are scaled for drawing and picking,
without modifying source blobs. Inherited effect offsets, blur radii and spreads are scaled by
`resolve::scale_inherited`. Tests compare 2x stored paths and drop shadows to directly sized
references, including an override that already provides scaled geometry. Malformed stored paths
remain counted under unsupported paints. These results are synthetic; the large-file totals have
not been re-measured.

Still approximated (counted in "instance ink approximated"):
- A `TEXT` child inside a 2x instance whose `derivedTextData` has no glyphs (or whose text was
  overridden, so its glyphs are stale) gives 1: glyphs are scaled when present but not re-shaped.
- A dash pattern that would emit more than 10,000 dashes draws solid and is counted under C4
  (`approximated_strokes`), not here.

### C4. stroke alignments approximated (245)

Code: `Ctx::draw_strokes` (`crates/render/src/lib.rs`) and `hits_vector` (`crates/render/src/hit.rs`).
The 245 measured before the fix below were INSIDE strokes on open VECTORs (gap A14).

**Done:** an INSIDE or OUTSIDE stroke on any VECTOR with a fill region (stored fill geometry, or
the regions of its network, open paths and compound shapes included) is clipped to that region,
so no ink lands outside the implied fill area. Only a VECTOR with no fill region at all still
draws its doubled stroke unclipped and counts it here: a purely open path, which Figma stores
no area for. Figma's drawing of that case is not known from evidence, so it stays as it was.
The count above is from before this change; re-measure before using it.

**Still open:** regions with different winding rules in one fill are clipped with the first
path's rule, so a mixed compound shape may clip wrongly. A VECTOR with no stored fill geometry
and no visible fill has no region here, so its inside stroke stays unclipped and counted.

Strokes with a `strokeBrushGuid` are counted as approximations. Straight lines use the
brush definition's fill paths stretched to the line or repeated at the scatter spacing.
The stroke paint supplies the colour. Curved strokes, missing definitions and stamp runs
over the work budget use the regular outline. Stored stroke outlines take precedence.
Spacing, rotation and the brush's scale relative to stroke width need comparison with Figma.

This counter also takes each stroke whose `strokeCap` is a line-end marker and that has an
open end: `ARROW_LINES`, `ARROW_EQUILATERAL`, `TRIANGLE_FILLED`, `CIRCLE_FILLED`,
`DIAMOND_FILLED`. Figma's proportions are not published, so the markers are guesses: each is
4 stroke weights across (`MARKER_SIZE` in `stroke.rs`), an arrow's tip sits on the end, a
dot or diamond is centred on it. Markers go on the ends of open LINEs and of open VECTOR
networks (vertices that one segment meets; joints and closed loops get none). The 245 above
are the earlier measurement and do not include markers. Unknown cap values still draw as
butt caps and count here.

### C5. paints skipped (189, 2 pages)

Code: `network::fills` (`crates/render/src/network.rs`). Seven vectors with no stored fill
geometry whose networks use per-vertex and per-segment styles (10–18 of each).

**Exact fix:** carry vertex/segment style ids into the rebuilt paths and resolve them through
`styleOverrideTable`.

### Shader fills and effects (`CUSTOM` paints and effects)

Code: `paint::resolve` (`crates/render/src/paint.rs`) and `Ctx::draw_shader_effects`
(`crates/render/src/lib.rs`), drawn by `figstudio-shader` when the shader's source is in
`FILE.fig.shaders/` and a GPU adapter exists; otherwise one skipped paint or effect each. An
effect's input is the layer's own box, so content outside it is cut (the `shortcut:` there).

In the browser a shader runs asynchronously on the page's WebGPU (`web_shaders.rs`): a tile
drawn before it finishes counts it as an image loading and is drawn again; browsers without
WebGPU skip it (one skipped paint or effect).

### Diamond gradients (drawn as pixels)

Code: `paint::diamond` (`crates/render/src/paint.rs`). Vello has no diamond gradient, so the node
is drawn as a pixmap of one pixel per output unit (`shader::pixel_size`, as a `CUSTOM` paint is).
Each pixel takes the stop colour at `t = 2 (|u - ½| + |v - ½|)`, where `(u, v)` is the point in
the paint's unit space (`t = 1` on the diamond's edge). Stops are interpolated in premultiplied
sRGB, as Vello does for its own gradients, and padded beyond both ends. The paint's opacity is in
the stops, so the image is drawn at full alpha.

Not counted in `Stats::approximated_paints`: colours are exact at pixel centres.
Shortcut: the pixmap is resampled between pixel centres, so when zoomed in past one output pixel per unit, a hard stop edge blurs by up to a unit. Upgrade when Vello gains a diamond kind.
A singular paint transform draws nothing and counts one `unsupported_paints`.

SVG export embeds the pixmap as an `<image>` pattern, not a vector gradient; `Svg::approximated`
does not count it. Visual comparison with Figma's diamond interpolation remains open.

**Exact fix:** a diamond gradient kind in Vello (and a vector form in SVG), so no pixel grid.

### Boolean operations approximated (not measured in the historical sample)

Code: `Ctx::draw_with_data` and `Ctx::draw_children` (`crates/render/src/lib.rs`),
`Stats::approximated_booleans`.

A boolean with no usable stored fill or stroke geometry computes its result for visible rectangle
and ellipse operands using the existing path boolean engine. Unsupported operand types, invalid
operations, and booleans used as masks still draw operands and count once. A mask with missing or
partly decoded result geometry also counts. Stored strokes are kept as before. Computed results
are not written back to the source document. With stored geometry, only the
result is painted with the boolean's own fills, strokes and effects; operands remain
available for selection inside the boolean's box and for bounds. The CLI, warning chip and MCP screenshots report the
fallback, and tile summaries preserve it.


### Image adjustments

Code: `paint::resolve` (`crates/render/src/paint.rs`), `image_adjust.rs`,
`Stats::approximated_paints`. Exposure, contrast, saturation (`vibrance`), temperature, tint,
highlights and shadows are applied to the decoded pixels with estimated equations: Figma does not
publish its own, so each adjusted paint is counted once as approximated. An adjusted paint is
exported to SVG as its adjusted pixels, not the original file. Visual comparison with Figma
remains open.

### C6. text truncation ignored (42)

Code: the truncation step in the system-font layout fallback (`crates/render/src/text.rs`)
and the counter in `Ctx::draw_node` (`crates/render/src/lib.rs`). Text with
`textTruncation: ENDING` and no usable stored glyphs.

**Drawn now:** when the laid-out lines exceed `maxLines` (clamped to at least 1) or, for
fixed-height text, the lines that fit the height, the kept lines end with the last one cut
and an ellipsis ("…") inside the width. Text drawn from stored glyphs is cut at
`truncationStartIndex` as before and is not counted here.

**Still counted:** `maxLines` on text that does not wrap (one line, or `WIDTH_AND_HEIGHT`),
and fallback text whose font has no ellipsis glyph or no room for it. Each draw of such text
increments the counter.

Caret layout uses the same ellipsis and line limit as drawing for both fixed-height and
`maxLines` text. Hidden characters stay in the document and have no selection rectangles.

### Text decorations approximated

Code: `text::stored`, `SystemFonts::layout` (`crates/render/src/text.rs`), and
`Ctx::draw_with_data` (`crates/render/src/lib.rs`), `Stats::approximated_text_decorations`.

Stored `derivedTextData.decorations` rectangles from Figma exports render as stored (with
uniform instance scaling in `resolve::scale_inherited`, per-run paint inheritance including
`textDecorationFillPaints`, and single opacity-layer isolation when translucent solid glyphs
and decorations share a paint). After edits clear `derivedTextData`, fallback shaping in
`SystemFonts::layout` draws horizontal strikethrough and underline bars from the requested
face's OpenType `OS/2` and `post` metrics (and is already counted under `text_system_fonts`).

`approximated_text_decorations` counts once per drawn `TEXT` node when:
- stored glyph outlines are drawn without usable stored `derivedTextData.decorations`, yet
  the node or a character run requests a non-`NONE` `textDecoration` (no heuristic bar
  synthesis on stored glyphs);
- a decorated node or run specifies `textDecorationStyle` other than `SOLID` (such as
  `DOTTED` or `WAVY`), which draws solid rectangles or bars instead; or
- an unknown non-`NONE` `textDecoration` enum value is encountered.

Fallback layout and the editor use the same estimated list margins. Auto-sized boxes use
estimated character advances, so the saved width and wrapping can differ from font shaping.
Pixel and percentage letter spacing apply between adjacent characters on each line. The
estimate does not shape ligatures or measure individual glyphs.
Numbering advances at paragraph breaks and continues across soft breaks. List markers sit
inside a 1.5 em indent per level. Figma checks covered five levels and a custom start.
Wide markers can extend past the indent. The system-font counter covers these estimates.
A missing marker glyph also increments the text decoration counter for the layer.

Additional limits documented without separate counters:
- Fallback shaping does not compute descender skip-ink cutouts (`textDecorationSkipInk`);
  stored `derivedTextData.decorations` already carry Figma's skip-ink cutouts.
- Translucent gradient or image text fills with decorations draw per path without an extra
  opacity layer; only translucent solid fills with normal blend mode isolate glyph/bar
  crossings.
- Variable or fill-style resolution inside `textData.styleOverrideTable` and node
  `textDecorationFillPaints` is not performed; direct paint arrays on the node and override
  entries are used.
- Shadows on decorated text with per-run fill or decoration paint overrides are counted in
  `approximated_effects` (`effects::has_decorated_text_paint_overrides`).
- Inherited `textDecorationThickness` and `textUnderlineOffset` under `uniformScaleFactor`
  on fallback text are counted in `approximated_instance_ink` (`layout::approximate_ink`).

### OpenType features and variable-font axes (`text_axes_unsupported`, `text_features_unapplied`)

Code: `apply_axes`, `glyph_for` and `layout_placed` (`crates/render/src/text.rs`). Only the
fallback layout (installed fonts) sets axes or looks at features; stored outlines are not counted.

- `text_axes_unsupported` counts text nodes or runs with a `fontVariations` axis that the face
  drawing the glyph does not have, or any axis on a static face. Those glyphs use the face's
  default for that axis. Axes the face has are set with `ttf-parser`'s `set_variation`, so the
  outline follows the font's variation data.
- `text_features_unapplied` counts text nodes or runs that carry OpenType feature settings
  (`toggledOnOTFeatures`, `toggledOffOTFeatures`, `fontVariant*`). The renderer has no shaper (no
  GSUB or GPOS substitution), so `liga`, `calt`, `tnum`, `smcp`, `ss01`-`ss05`, `frac` and `zero`
  do not change the glyphs drawn.
- To clear `text_features_unapplied`, add a shaper (for example `rustybuzz`) to the fallback layout
  and draw its glyph IDs and advances in place of the one-to-one `cmap` lookup. That changes all
  fallback text, so it needs its own change and a screenshot check.
- To clear `text_axes_unsupported`, install the font that has the axis; the renderer cannot supply it.
- Editing these settings drops the stale `derivedTextData` (`TEXT_LAYOUT_INPUTS`), so the next draw
  uses the fallback layout and these counters until the layer is laid out again.

### C7. emoji approximated / emoji skipped

Code: `text::stored_glyphs`, `Ctx::emojis`, `Ctx::draw_placed_emojis`, and
`emoji_font::resolve` (`crates/render/src`).
Counts are per visible stored emoji glyph, not per text node; not included in the older totals above.
`emojiCodePoints` marks an editor placeholder, so its stored square is never painted.

- `emoji_approximated`: an outline-only face (including flattened COLR layers) drawn with the
  text paint, a multi-code-point sequence drawn using its first base scalar, or an injected
  raster whose source cannot attest complete-cluster shaping. Limitations count once per
  glyph. COLR palette, clips and compositing are not reproduced. Browser counts are
  conservative: Canvas cannot identify the font/glyphs used, so even correctly drawn emoji
  remain counted rather than silently accepting tofu or partial cluster fallback.
- `emoji_skipped`: no usable installed face, invalid marker, unsupported or malformed strike,
  or a build without `system-fonts` and without an injected `EmojiSource`. Empty or
  transparent platform rasters are skipped. Skipped glyphs leave no box; truncated-away
  markers do not count. The browser's lazy monochrome font is UI-only.
- Native colour PNG strikes use `ttf-parser` for sbix/outline lookup, Fontations
  `read-fonts` for a single walk of CBDT/CBLC, bdat/bloc and EBDT/EBLC size records,
  and `image` for PNG decoding, bounded to
  1024 pixels per side and 8 MiB decoder allocation; encoded strikes are capped at 4 MiB.
  Native caches retain only font/strike metadata and lazily decoded images, not copied PNG
  payloads. Character hits refresh LRU recency; decoded strikes have bounded retention too,
  so an over-budget font cannot force whole-character reallocation on every frame.
  Placement uses strike pixel origin and ppem at the stored font size and baseline. sbix
  adds the contour's `(xMin, yMin)` in design units; contourless sbix and CBDT do not.
  Draws retain node transforms, parent clips and paint/node opacity. Emoji shadows use a
  counted rectangular ink bound rather than the bitmap's alpha silhouette.
  Recordings replay the same image paint; GPU-unsupported image tiles fall back to CPU and
  increment the existing `gpu_fallback_tiles` counter.
- The browser app injects a platform-free `EmojiSource` (`emoji_source.rs`) through its
  renderer factory, used by the canvas worker and PNG exports. `emoji_canvas.rs` creates
  OffscreenCanvas and its 2D context on the calling worker; JS handles never cross threads.
  It draws full stored clusters (ZWJ/variation selectors included), using measured baseline
  ink bounds and advance. Oversized boxes are remeasured at a smaller ppem and scaled at draw
  time; absent ink metrics use font bounds or an em square. Successful rasters are drawn,
  but counted unless the source explicitly attests verified shaping (`with_verified_shaping`).
  Browser Canvas provides no such attestation; pixel/tofu comparisons cannot prove support.
  Straight-alpha RGBA is premultiplied once. Renderer-local LRU caches bound results to 256
  entries and 16 MiB of pixels. Sources declare a canonical request size so capped rasters
  serve all larger zooms. Misses get one immediate retry, then one retry per 64 later cache
  calls; negative entries share the same LRU bound. Oversized results draw uncached without
  evicting hot entries.
  Keys and raster dimensions are bounded too. Recordings retain owned pixels and need no
  browser API on replay.

The warning chip, copied-image warning, CLI render/doctor counts, CLI info emoji summary,
MCP screenshot notes and diff JSON carry these counters. `Stats::max_with` retains them
across tiles. As with other render counters, work-budget truncation makes totals lower bounds.

**Remaining work:** shape complete sequences natively and support native colour-outline
formats. Browser shaping and colours depend on the browser's installed emoji fonts;
unsupported clusters can still produce the platform's fallback glyph. UI-only monochrome
fallback does not clear canvas counters. Browser UI names now get four lazy monochrome outline subsets,
validated before installation and kept after CJK fallbacks; their combined size is 1,705,404
bytes for the checked source fonts. Cross-platform colour faces and real COLR fonts remain
to be checked.

### Blend modes approximated

Code: `paint::blend_mode` (`crates/render/src/paint.rs`), used by `Ctx::draw_with_data` for
the layer mode and by `Ctx::paint_paths` for each fill and stroke paint.

A layer blend mode pushes a blend layer around the whole node (effects and opacity
included). A paint blend mode blends that paint with what is already drawn. `NORMAL` and
`PASS_THROUGH` are exact and not counted. A frame that clips its content clips with a
non-isolating clip path, so its children still blend with what is below the frame. Vello's
clip paths do not clip what a filter spreads, so a shadow or blur inside such a frame or
under a mask is drawn in a clip layer of the innermost clip (`Ctx::push_filter_layer`). Each layer
or drawn paint with an unknown mode counts once and is drawn as normal.
For separate drop and inner shadows the blend layer wraps the filtered result, including
the inner clip. A supported non-normal drop shadow cast from a whole layer records that
layer's drawing commands once. It blends the filtered shadow with the backdrop, then draws
the source in an isolated group. This keeps translucent fills, children and strokes in the
shadow mask without tinting the original content.

Shadow capture allows 2 MiB of estimated commands per shadow and 16 MiB per drawing
context. Nested captures and captures over the limit use the original merged filter,
which preserves the source and counts the unapplied blend in C1. Unsupported modes
and spread on this path also remain counted.

`LINEAR_BURN` (`max(0, backdrop + source - 1)` per channel) is exact when its source is one
opaque solid colour: a node whose only drawing is one opaque solid fill (no children, effects,
strokes or node opacity; `Ctx::lone_solid`), or a fill paint with an opaque solid colour. Both
are drawn by `Ctx::burn_paths` as four fills, since vello_cpu 0.3 has no such mix. Any other
`LINEAR_BURN` (translucent, gradient or image paint, a node with children or effects) counts
once and is drawn as normal. The exact cases need no layer, so they are not counted.

**Exact fix for the rest:** a source that is not one opaque colour needs the backdrop read
back at composite time, which the single-context render pipeline does not expose.

Background blur (`BACKGROUND_BLUR`) stays in C2 ("effects skipped"): it blurs what is drawn
below the node, and vello_cpu 0.3 has no backdrop filter.

## Plan

One fix at a time (they all touch `crates/render/src/lib.rs`), each with a synthetic test
seen failing first, a review by a different model family, and a re-measurement here.

| # | Fix | Clears | Size | Status |
|---|---|---|---|---|
| 1 | Shadows from an offscreen layer of the whole node | C1, C2 (~5800) | large, measure speed | partly done: single drop shadow, spread on a silhouette or no-fill node (elliptical kernel), no blur/opacity; inner, multiple and TEXT spread cases open (see C1, C2) |
| 2 | Scale inherited radius, dash, outlines and glyphs | C3 (436) | medium | partly done: radius and dash lengths; stored outlines, effects and stale or missing glyphs open (see C3) |
| 3 | Clip inside/outside strokes on open vectors (A14) | C4 (245) | medium | done for vectors with a fill region; no-area open paths stay counted |
| 4 | Vertex/segment styles in rebuilt network fills | C5 (189) | small | open |
| 5 | Ellipsis for truncated fallback text (drawn; the non-wrapping and no-glyph cases stay counted) | C6 (42) | small | partly done |

Limits that may stay counted: blur under a non-uniform scale (vello_cpu blurs with one
sigma), and anything whose exact form costs too much time on large pages.

## Log

- 2026-10-11 — First measurement and breakdown recorded (this file).
- 2026-11-04 — Blend modes drawn (all but `LINEAR_BURN`); `PASS_THROUGH` and `NORMAL` no
  longer counted. Not re-measured on the large file.
- 2026-12-16 — Single drop shadows cast from the whole drawn layer (`effects::casts_from_layer`)
  and no longer count as approximate. Spread, inner shadows from the inverted alpha, and
  several shadows on one node stay open. Synthetic tests only; not re-measured.
- 2026-12-18 — Drop-shadow spread on a node with children, strokes or no fill, and negative spread,
  cast from the alpha silhouette (dilate/erode, offscreen grid) and no longer count as approximate
  (`positive_spread_*`, `negative_spread_shrinks_a_drop_shadow_by_its_spread` and
  `spread_past_the_shadow_grid_is_counted_as_approximate` in `crates/render/tests/shadows.rs`, and
  `morphology` unit tests). The kernel is an ellipse (a disc for equal axes), so corners of rounded shapes are exact on the pixel grid. Cost is one row pass per row offset, O((2·ry+1)·px) per shadow; not re-measured on the large file.
- 2026-12-16 — Corner radii and dash lengths scale with an outer uniform instance and no longer
  count as instance ink (`resolve::scale_inherited`, `layout::approximate_ink`). Synthetic test
  `scaled_instance_scales_corner_radius_and_dashes_like_unscaled_geometry` only; not re-measured.
