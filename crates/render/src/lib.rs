//! Renders decoded `.fig` documents with Vello CPU.
//!
//! The same code path serves the desktop app, the headless CLI and the browser build.

mod child_layout;
mod paint_order;
pub use child_layout::{ChildLayout, InspectionWork};
pub use paint_order::children_topmost_first;
mod connector;
mod effects;
mod emoji;
mod emoji_source;
pub use emoji_source::{EmojiRaster, EmojiSource};
#[cfg(feature = "system-fonts")]
mod emoji_bitmap;
#[cfg(feature = "system-fonts")]
mod emoji_font;
#[cfg(all(test, feature = "system-fonts"))]
mod emoji_review_tests;
#[cfg(all(test, feature = "system-fonts"))]
mod emoji_tests;
#[cfg(all(test, feature = "system-fonts"))]
mod emoji_zoom_tests;
pub mod encoding;
mod focus;
pub mod geom;
mod hit;
pub use hit::{
    HitClip, HitOptions, hit_chain, hit_chain_with_options, hit_skippable, hit_test, hits_layer,
    hits_node, is_hollow_layer,
};
#[cfg(feature = "gpu")]
mod gpu;
#[cfg(feature = "gpu")]
mod gpu_bytes;
#[cfg(feature = "gpu")]
mod gpu_scan;
mod image_adjust;
pub mod images;
mod ink;
mod layout;
mod morphology;
pub mod motion;
mod network;
pub mod paint;
mod pattern;
pub mod prototype;
mod record;
#[cfg(feature = "parallel")]
mod replay;
pub mod shader;
pub mod smart_animate;
mod stroke;
pub mod svg;
mod text;
#[cfg(all(test, feature = "system-fonts"))]
mod text_test_font;
mod variables;

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use figstudio_fig::resolve::{self, InstancePath, Overrides};
use figstudio_fig::{Document, Guid, Node, Val};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::filter_effects::{EdgeMode, Filter, FilterPrimitive};
use vello_cpu::kurbo::{Affine, BezPath, Rect, Shape, Size, Vec2};
use vello_cpu::peniko::{BlendMode, Compose, Mix};
use vello_cpu::{ImageSource, PaintType, Pixmap, RenderContext, RenderSettings, Resources};

use crate::effects::casts_shadow;
use crate::geom::{
    GeomPath, affine, base_shape, clips_content, geometry, geometry_scaled, is_container, size,
    transformed_bounds,
};
use crate::images::{ImageRequest, Images};
use crate::record::Canvas;

#[cfg(feature = "gpu")]
pub use gpu::{GPU_LAYER_TEXTURE, GpuUnsupported, MAX_LAYERS};
#[cfg(feature = "parallel")]
pub use replay::Recording;
pub use vello_cpu::{color, kurbo};

/// Total attempted-work units per render. The real large-file page render used 12,418 work
/// units, so this cap leaves over 160x headroom before any truncation is possible.
pub const MAX_RENDER_WORK: usize = 2_000_000;
/// Largest output side in pixels (Vello CPU uses 16-bit dimensions).
pub const MAX_SIDE: u32 = 16_384;
/// Fit previews have a zoom floor. A still export may need a smaller scale to hit its size.
const MIN_FIT_SCALE: f64 = 0.01;

/// What was drawn, approximated or skipped. Shown in the app and the CLI so gaps are visible.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub nodes: usize,
    pub instances: usize,
    pub text_stored_glyphs: usize,
    pub text_system_fonts: usize,
    pub text_missing: usize,
    /// Truncation (`textTruncation` with `maxLines`) the fallback layout could not draw: text
    /// that does not wrap, or no font with an ellipsis glyph. Truncated fallback text is drawn.
    pub text_truncation_ignored: usize,
    /// Text nodes whose requested decoration was missing from stored `derivedTextData.decorations`,
    /// used an unsupported style (`DOTTED`/`WAVY`), or carried an unknown `textDecoration` value.
    pub approximated_text_decorations: usize,
    /// Text nodes (or runs) whose variable-font axis (`fontVariations`) the face that drew their
    /// glyphs lacks, so those glyphs use the face's default for it. Counted on the fallback layout,
    /// the only path where the renderer sets axes; stored outlines already carry Figma's result.
    pub text_axes_unsupported: usize,
    /// Text nodes that set OpenType features (`toggledOnOTFeatures`, `fontVariant*`) on the fallback
    /// layout, which applies no GSUB/GPOS substitution, so the features are not drawn.
    pub text_features_unapplied: usize,
    /// Stored emoji drawn monochromatically or as the first base of a sequence.
    pub emoji_approximated: usize,
    /// Stored emoji not drawn because no usable font glyph was available.
    pub emoji_skipped: usize,
    pub missing_images: usize,
    /// Image paints drawn with a placeholder or a blurrier copy while the image is read
    /// (lazily opened documents; see [`Frame::wanted`]).
    pub images_loading: usize,
    pub missing_symbols: usize,
    pub masks: usize,
    pub shadows: usize,
    pub inner_shadows: usize,
    /// Drawn effects that are approximate: shadows with approximate geometry, paint alpha,
    /// spread, blend or blur, and noise or texture drawn as a seeded speck pattern.
    /// Each effect is counted once even when it has several limitations.
    pub approximated_effects: usize,
    pub blurs: usize,
    pub skipped_effects: usize,
    pub unsupported_paints: usize,
    pub approximated_blends: usize,
    pub approximated_paints: usize,
    /// Inside or outside strokes drawn without clipping to their shape (vector-like nodes).
    pub approximated_strokes: usize,
    /// Boolean operations drawn from operands because no usable computed geometry is stored.
    pub approximated_booleans: usize,
    /// Text or other ink that cannot be recomputed for a uniform instance scale.
    pub approximated_instance_ink: usize,
    /// Layers skipped because they are outside the viewport or smaller than a pixel.
    pub culled: usize,
    /// Nodes or instance expansions skipped after exhausting the shared work budget.
    pub budget_exhausted: usize,
    pub depth_skipped: usize,
    /// Layers skipped because the composed transform contains NaN or infinity.
    pub invalid_transforms: usize,
    pub preparation_skipped: usize,
    pub attempted_work: usize,
    /// Tiles drawn by walking the page again because their page's recording was over its
    /// size limit or work budget (set by the app; renders here never set it).
    pub unrecorded_tiles: usize,
    /// Tiles drawn on the CPU because `vello_gpu` cannot draw something in them (feature
    /// `gpu`, `GpuUnsupported`; set by the app).
    pub gpu_fallback_tiles: usize,
    /// Smart Animate layers drawn as an estimate on a transition frame (see
    /// [`smart_animate`]): matched layers that cross-fade, and unmatched layers nested in a
    /// moved layer that swap at once. Set on the frame the app draws mid-transition.
    pub smart_animate_approximated: usize,
}

impl Stats {
    /// Keeps the larger count of every field: a summary of several tiles of one view. Each
    /// count is a lower bound for the view (the largest of any one tile; layers in different
    /// tiles are not added up), and any gap on any tile stays non-zero.
    pub fn max_with(&mut self, other: &Stats) {
        let Stats {
            nodes,
            instances,
            text_stored_glyphs,
            text_system_fonts,
            text_missing,
            text_truncation_ignored,
            approximated_text_decorations,
            text_axes_unsupported,
            text_features_unapplied,
            emoji_approximated,
            emoji_skipped,
            missing_images,
            images_loading,
            missing_symbols,
            masks,
            shadows,
            inner_shadows,
            approximated_effects,
            blurs,
            skipped_effects,
            unsupported_paints,
            approximated_blends,
            approximated_paints,
            approximated_strokes,
            approximated_booleans,
            approximated_instance_ink,
            culled,
            budget_exhausted,
            depth_skipped,
            invalid_transforms,
            preparation_skipped,
            attempted_work,
            unrecorded_tiles,
            gpu_fallback_tiles,
            smart_animate_approximated,
        } = other;
        self.nodes = self.nodes.max(*nodes);
        self.instances = self.instances.max(*instances);
        self.text_stored_glyphs = self.text_stored_glyphs.max(*text_stored_glyphs);
        self.text_system_fonts = self.text_system_fonts.max(*text_system_fonts);
        self.text_missing = self.text_missing.max(*text_missing);
        self.text_truncation_ignored = self.text_truncation_ignored.max(*text_truncation_ignored);
        self.approximated_text_decorations = self
            .approximated_text_decorations
            .max(*approximated_text_decorations);
        self.text_axes_unsupported = self.text_axes_unsupported.max(*text_axes_unsupported);
        self.text_features_unapplied = self.text_features_unapplied.max(*text_features_unapplied);
        self.emoji_approximated = self.emoji_approximated.max(*emoji_approximated);
        self.emoji_skipped = self.emoji_skipped.max(*emoji_skipped);
        self.missing_images = self.missing_images.max(*missing_images);
        self.images_loading = self.images_loading.max(*images_loading);
        self.missing_symbols = self.missing_symbols.max(*missing_symbols);
        self.masks = self.masks.max(*masks);
        self.shadows = self.shadows.max(*shadows);
        self.inner_shadows = self.inner_shadows.max(*inner_shadows);
        self.approximated_effects = self.approximated_effects.max(*approximated_effects);
        self.blurs = self.blurs.max(*blurs);
        self.skipped_effects = self.skipped_effects.max(*skipped_effects);
        self.unsupported_paints = self.unsupported_paints.max(*unsupported_paints);
        self.approximated_blends = self.approximated_blends.max(*approximated_blends);
        self.approximated_paints = self.approximated_paints.max(*approximated_paints);
        self.approximated_strokes = self.approximated_strokes.max(*approximated_strokes);
        self.approximated_booleans = self.approximated_booleans.max(*approximated_booleans);
        self.approximated_instance_ink = self
            .approximated_instance_ink
            .max(*approximated_instance_ink);
        self.culled = self.culled.max(*culled);
        self.budget_exhausted = self.budget_exhausted.max(*budget_exhausted);
        self.depth_skipped = self.depth_skipped.max(*depth_skipped);
        self.invalid_transforms = self.invalid_transforms.max(*invalid_transforms);
        self.preparation_skipped = self.preparation_skipped.max(*preparation_skipped);
        self.attempted_work = self.attempted_work.max(*attempted_work);
        self.unrecorded_tiles = self.unrecorded_tiles.max(*unrecorded_tiles);
        self.gpu_fallback_tiles = self.gpu_fallback_tiles.max(*gpu_fallback_tiles);
        self.smart_animate_approximated = self
            .smart_animate_approximated
            .max(*smart_animate_approximated);
    }
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} nodes, {} instances", self.nodes, self.instances)?;
        let mut note = |n: usize, what: &str| {
            if n > 0 {
                write!(f, ", {n} {what}")
            } else {
                Ok(())
            }
        };
        note(self.text_stored_glyphs, "text (stored outlines)")?;
        note(self.text_system_fonts, "text (system fonts)")?;
        note(self.text_missing, "text not drawn")?;
        note(self.text_truncation_ignored, "text truncation ignored")?;
        note(
            self.approximated_text_decorations,
            "text decorations approximated",
        )?;
        note(self.text_axes_unsupported, "text axes unsupported")?;
        note(
            self.text_features_unapplied,
            "text OpenType features not drawn",
        )?;
        note(self.emoji_approximated, "emoji approximated")?;
        note(self.emoji_skipped, "emoji skipped")?;
        note(self.masks, "masks")?;
        note(self.shadows, "drop shadows")?;
        note(self.inner_shadows, "inner shadows")?;
        note(self.approximated_effects, "effects approximated")?;
        note(self.blurs, "blurs")?;
        note(self.skipped_effects, "effects skipped")?;
        note(self.missing_images, "images missing")?;
        note(self.images_loading, "images loading")?;
        note(self.missing_symbols, "components missing")?;
        note(self.unsupported_paints, "paints skipped")?;
        note(self.approximated_blends, "blend modes approximated")?;
        note(self.approximated_paints, "paints approximated")?;
        note(self.approximated_strokes, "stroke alignments approximated")?;
        note(
            self.approximated_booleans,
            "boolean operations approximated",
        )?;
        note(self.approximated_instance_ink, "instance ink approximated")?;
        note(self.culled, "off screen")?;
        note(self.budget_exhausted, "layers skipped (work budget)")?;
        note(self.depth_skipped, "layers skipped (depth)")?;
        note(
            self.invalid_transforms,
            "layers skipped (invalid transform)",
        )?;
        note(self.preparation_skipped, "bounds omitted (budget)")?;
        note(self.unrecorded_tiles, "tiles not recorded")?;
        note(
            self.gpu_fallback_tiles,
            "tiles drawn on the CPU (GPU unsupported)",
        )?;
        note(
            self.smart_animate_approximated,
            "smart animate layers approximated",
        )
    }
}

/// Where to draw: output size and the document-to-pixel transform.
#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub width: u16,
    pub height: u16,
    pub transform: Affine,
    /// Fill behind everything; `None` keeps the output transparent.
    pub background: Option<AlphaColor<Srgb>>,
}

pub struct Frame {
    pub pixmap: Pixmap,
    pub stats: Stats,
    /// Images of a lazily opened document this frame needs and nobody has asked for yet.
    /// Read each entry and pass the bytes to [`Images::insert_encoded`] (or call
    /// [`Images::fail`]), then render again. See [`Renderer::render_complete`].
    pub wanted: Vec<ImageRequest>,
}

/// Output of one draw that may still want images (see [`Renderer::render_complete`]).
trait Drawn {
    fn wanted(&self) -> &[ImageRequest];
}

impl Drawn for Frame {
    fn wanted(&self) -> &[ImageRequest] {
        &self.wanted
    }
}

impl Drawn for svg::Svg {
    fn wanted(&self) -> &[ImageRequest] {
        &self.wanted
    }
}

/// What a frame draws: a document node (or page), or one node inside an instance.
#[derive(Clone, Copy)]
enum Target<'p> {
    Node(Guid),
    Path(&'p InstancePath),
}

/// Holds caches (decoded images, system fonts) between renders of the same document.
pub struct Renderer {
    inspection_work: InspectionWork,
    images: Images,
    fonts: text::SystemFonts,
    emoji_source: emoji_source::Cache,
    /// Lay out text with installed fonts when the file has no stored glyph outlines.
    pub system_fonts: bool,
    /// Draw layers as their motion has them at this moment; `None` draws them at rest.
    pub playhead: Option<motion::Playhead>,
    /// Draws shader fills; `None` skips them (counted as skipped paints).
    pub shaders: Option<Arc<dyn shader::ShaderFills>>,
    /// Property and style indexes of the last document drawn, by [`Document::instance`]:
    /// built once per document, not per frame (they scan every node of every page).
    indexes: Option<(u64, Arc<resolve::Definitions>, Arc<variables::Variables>)>,
    /// Prototype state drawn on top of the document: instances showing another variant.
    pub prototype: Arc<prototype::State>,
}

impl fmt::Debug for Renderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Renderer")
            .field("images", &self.images)
            .field("system_fonts", &self.system_fonts)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("size", &(self.pixmap.width(), self.pixmap.height()))
            .field("stats", &self.stats)
            .field("wanted", &self.wanted.len())
            .finish_non_exhaustive()
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Renderer {
            images: Images::default(),
            fonts: text::SystemFonts::default(),
            emoji_source: emoji_source::Cache::default(),
            system_fonts: true,
            playhead: None,
            shaders: None,
            indexes: None,
            prototype: Arc::default(),
            inspection_work: InspectionWork::default(),
        }
    }
}

struct Ctx<'a> {
    doc: &'a Document,
    rc: record::Drawing<'a>,
    stats: Stats,
    images: &'a Images,
    wanted: Vec<ImageRequest>,
    fonts: Option<&'a mut text::SystemFonts>,
    emoji_source: &'a mut emoji_source::Cache,
    /// Override scopes of the instances being drawn (the merge shared with `fig::resolve`).
    overrides: Overrides,
    variables: Arc<variables::Variables>,
    definitions: Arc<resolve::Definitions>,
    inspection_work: &'a mut InspectionWork,
    work_left: usize,
    depth: usize,
    patterns: pattern::PatternState,
    exhausted: bool,
    /// Output area in pixels, for culling.
    screen: Rect,
    /// How far (output pixels) the open filter layers of enclosing nodes spread what is drawn
    /// now: culling grows each node by it, so a blur still reaching the output keeps it.
    inherited_reach: f64,
    /// The innermost clip path (a clipping frame or a mask) and its transform (see
    /// [`Ctx::push_filter_layer`]).
    clip: Option<(BezPath, Affine)>,
    playhead: Option<motion::Playhead>,
    shaders: Option<Arc<dyn shader::ShaderFills>>,
    /// The motion delay of each instance being drawn (µs).
    delays: Vec<f64>,
    /// Metadata walk: issue no drawing commands or culling, only collect what it names.
    inspect: Option<Inspect>,
    /// The document instance enclosing the node being walked (inspect walks only).
    outer: Option<Guid>,
    /// Layers with prototype interactions an [`Inspect::Links`] walk found, back to front.
    found: Vec<prototype::Found>,
    /// Instances showing another variant ([`Renderer::prototype`]).
    prototype: Arc<prototype::State>,
    /// A swapped instance about to be drawn: its id and its new variant's layer keys mapped
    /// to the old variant's, so overrides made on the old one still apply.
    next_remap: Option<(Guid, std::collections::HashMap<Guid, Guid>)>,
    /// The layer key maps of swapped instances being drawn, by override depth.
    remaps: Vec<(usize, std::collections::HashMap<Guid, Guid>)>,
    /// The scroll offset `draw_children` applies to the children it is about to draw (a
    /// scrolled frame of the prototype state), taken by it.
    child_scroll: Option<(f64, f64)>,
    /// Scrolling frames an [`Inspect::Links`] walk passed, back to front.
    scrollers: Vec<prototype::Scroller>,
    /// Which children `draw_children` draws next (scroll layer passes), taken by it.
    child_filter: Option<prototype::ChildFilter>,
    /// How many scrolling frames around the node an [`Inspect::Links`] walk is in.
    scroll_depth: usize,
    /// The variant each instance an [`Inspect::Links`] walk passed shows, by layer key.
    variants: std::collections::HashMap<Vec<Guid>, Guid>,
    /// The clipping frames around the node an [`Inspect::Links`] walk is at.
    clips: Vec<prototype::Area>,
    /// Active variable mode per `VARIABLE_SET` inherited from enclosing containers.
    active_modes: std::collections::HashMap<Guid, Guid>,
}

/// What a metadata walk collects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inspect {
    /// Visible stored emoji, into `Stats`.
    Emoji,
    /// Layers with prototype interactions, into `Ctx::found`.
    Links,
    /// Nothing until the frame of a scroll layer pass ([`prototype::Pass`]), whose children
    /// are then drawn.
    Layer,
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// A renderer drawing from (and adding to) `images`, which other renderers and threads
    /// may share.
    pub fn with_images(images: Images) -> Self {
        Renderer {
            images,
            ..Self::default()
        }
    }

    /// Register an app-supplied fallback face, sharing its bytes without copying.
    /// `index` selects a face in a collection; an invalid index registers no face.
    /// Discard existing recordings and rendered tiles after adding fonts.
    pub fn add_font_data(&mut self, bytes: Arc<Vec<u8>>, index: u32) {
        self.fonts.add_font_data(bytes, index);
    }

    /// Install a platform emoji source and clear cached rasters. Set before recording;
    /// callers replacing a source must also discard their existing page recordings.
    pub fn set_emoji_source(&mut self, source: Option<Arc<dyn EmojiSource>>) {
        self.emoji_source = emoji_source::Cache::new(source);
    }

    /// The image cache (a shared handle).
    pub fn images(&self) -> Images {
        self.images.clone()
    }

    /// Renders until every image is drawn at the resolution the view needs, reading the
    /// images a lazily opened document is missing with `read` (`None`: unreadable). For
    /// exports and the CLI; the app renders progressively instead.
    pub fn render_complete(
        &mut self,
        doc: &Document,
        root: Guid,
        viewport: &Viewport,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Frame {
        self.complete_with(read, |this| this.render(doc, root, viewport))
    }

    /// [`Renderer::render_complete`] for a node inside an instance (see [`Renderer::render_path`]).
    pub fn render_path_complete(
        &mut self,
        doc: &Document,
        path: &InstancePath,
        viewport: &Viewport,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Frame {
        self.complete_with(read, |this| this.render_path(doc, path, viewport))
    }

    /// Runs `draw` until no image is wanted, reading each wanted image with `read`.
    fn complete_with<T: Drawn>(
        &mut self,
        mut read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
        draw: impl Fn(&mut Self) -> T,
    ) -> T {
        self.emoji_source.take_retry_due();
        // Thumbnail first, then the image, then perhaps a finer level: a few rounds at most.
        for _ in 0..6 {
            let frame = draw(self);
            if frame.wanted().is_empty() && self.images.in_flight() == 0 {
                return self.retry_emoji(frame, &draw);
            }
            for want in frame.wanted() {
                match read(want) {
                    Some(bytes) => {
                        self.images.insert_encoded(&want.key, &bytes, want.level);
                    }
                    None => self.images.fail(&want.key, want.level),
                }
            }
        }
        let frame = draw(self);
        self.retry_emoji(frame, &draw)
    }

    /// A complete frame is often kept (a Recents thumbnail, an export), so a platform emoji
    /// that missed for the first time (a font still loading) gets its one retry in this call.
    fn retry_emoji<T>(&mut self, frame: T, draw: &impl Fn(&mut Self) -> T) -> T {
        if self.emoji_source.take_retry_due() {
            draw(self)
        } else {
            frame
        }
    }

    /// [`Renderer::render_complete`] written as SVG instead of pixels (see [`svg`]). The
    /// markup is dropped (and [`svg::Svg::over_limit`] set) past about `limit` bytes.
    pub fn render_svg_complete(
        &mut self,
        doc: &Document,
        root: Guid,
        viewport: &Viewport,
        limit: usize,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> svg::Svg {
        self.complete_svg(doc, read, |this, originals| {
            this.render_svg_view(doc, Target::Node(root), viewport, limit, None, originals)
        })
    }

    /// [`Renderer::render_svg_complete`] for a node inside an instance (see
    /// [`Renderer::render_path`]).
    pub fn render_path_svg_complete(
        &mut self,
        doc: &Document,
        path: &InstancePath,
        viewport: &Viewport,
        limit: usize,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> svg::Svg {
        self.complete_svg(doc, read, |this, originals| {
            this.render_svg_view(doc, Target::Path(path), viewport, limit, None, originals)
        })
    }

    /// [`Renderer::complete_with`] for an SVG: `draw` also gets the bytes of an image file by
    /// hash (from the document, else read like any image), so the SVG can embed the file as
    /// Figma's export does instead of re-encoding decoded pixels.
    fn complete_svg(
        &mut self,
        doc: &Document,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
        draw: impl Fn(&mut Self, &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> svg::Svg,
    ) -> svg::Svg {
        // `read` is used between draws and, for the originals, during one: never both at once.
        let read = std::cell::RefCell::new(read);
        self.complete_with(
            |want| (*read.borrow_mut())(want),
            |this| {
                let mut original = |hash: &str| {
                    if let Some(bytes) = doc.images.get(hash) {
                        return Some(bytes.clone());
                    }
                    let entry = doc.lazy_images.get(hash)?;
                    let want = ImageRequest {
                        hash: hash.to_owned(),
                        key: images::cache_key(doc, hash),
                        level: 0,
                        entry: entry.clone(),
                    };
                    (*read.borrow_mut())(&want)
                };
                draw(this, &mut original)
            },
        )
    }

    /// The SVG of `root` in `viewport`, showing only `crop` (output units) when given.
    /// `originals` gives an image file's bytes by hash.
    fn render_svg_view(
        &mut self,
        doc: &Document,
        root: Target<'_>,
        viewport: &Viewport,
        limit: usize,
        crop: Option<Rect>,
        originals: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> svg::Svg {
        let (w, h) = (
            f64::from(viewport.width.max(1)),
            f64::from(viewport.height.max(1)),
        );
        let mut canvas = svg::SvgCanvas::new(w, h, limit).with_originals(originals);
        if let Some(bg) = viewport.background {
            canvas.background(bg);
        }
        let (stats, wanted) = self.walk(
            doc,
            root,
            viewport.transform,
            Rect::new(0.0, 0.0, w, h),
            &mut canvas,
            MAX_RENDER_WORK,
            0,
        );
        let view = crop.unwrap_or(Rect::new(0.0, 0.0, w, h));
        let (markup, approximated, over_limit) = match crop {
            None => canvas.finish(),
            Some(view) => canvas.finish_view(view),
        };
        svg::Svg {
            markup,
            stats,
            wanted,
            approximated,
            over_limit,
            width: view.width(),
            height: view.height(),
        }
    }

    /// Bytes of decoded pixels held by the image cache.
    pub fn image_cache_bytes(&self) -> usize {
        self.images.bytes()
    }

    /// Draws `root` (a page or any node) into `viewport`.
    pub fn render(&mut self, doc: &Document, root: Guid, viewport: &Viewport) -> Frame {
        self.render_budgeted(doc, Target::Node(root), viewport, MAX_RENDER_WORK, 0)
    }

    /// Draws only the node at `path` inside an instance (with its descendants), laid out as it
    /// is when the whole instance is drawn: overrides, uniform scale and constraints applied.
    /// Its siblings and ancestors are not drawn, so ancestor clips and masks are not applied.
    /// An unknown or hidden path gives an empty frame.
    pub fn render_path(
        &mut self,
        doc: &Document,
        path: &InstancePath,
        viewport: &Viewport,
    ) -> Frame {
        self.render_budgeted(doc, Target::Path(path), viewport, MAX_RENDER_WORK, 0)
    }

    /// The page-space box of the node at `path` as [`Renderer::render_path`] draws it; `None`
    /// when the path does not resolve or the node or an ancestor is hidden.
    pub fn path_bounds(&mut self, doc: &Document, path: &InstancePath) -> Option<Rect> {
        self.inspect_path(doc, path, |transform, data, _| {
            let (w, h) = size(data);
            transformed_bounds(transform, Rect::new(0.0, 0.0, w, h))
        })
    }

    /// Glyph records like `derivedTextData.glyphs` (`firstCharacter`, `position`, `fontSize`,
    /// `advance` per unit of font size), laid out with installed fonts: carets and hit tests
    /// for text whose stored glyphs an edit dropped. `None` without a usable font.
    pub fn text_glyphs(&mut self, data: &Val) -> Option<Val> {
        self.text_glyph_layout(data)?.get("glyphs").cloned()
    }

    /// Fallback glyph records and truncation metadata for editing text whose stored glyphs
    /// were dropped. The ellipsis has no source character.
    pub fn text_glyph_layout(&mut self, data: &Val) -> Option<Val> {
        if !self.system_fonts {
            return None;
        }
        let carets = self.fonts.carets(data)?;
        let truncated = data.text("textTruncation") == Some("ENDING")
            && carets
                .last()
                .is_some_and(|c| c.ordinal == text::characters(data).chars().count());
        let mut layout = figstudio_fig::Obj::new();
        let count = carets.len();
        if truncated {
            layout.insert("truncationStartIndex", Val::Int(count as i64));
        }
        let glyphs = carets
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let mut fields = figstudio_fig::Obj::from([
                    (
                        "position",
                        Val::Obj(figstudio_fig::Obj::from([
                            ("x", Val::Float(c.x)),
                            ("y", Val::Float(c.baseline)),
                        ])),
                    ),
                    ("fontSize", Val::Float(c.font_size)),
                    ("advance", Val::Float(c.advance / c.font_size.max(1e-9))),
                ]);
                if !truncated || i + 1 < count {
                    fields.insert("firstCharacter", Val::Int(c.ordinal as i64));
                }
                Val::Obj(fields)
            })
            .collect();
        layout.insert("glyphs", Val::Arr(glyphs));
        Some(Val::Obj(layout))
    }

    /// Node-local to page transform and transient resolved data, including constraints and
    /// uniform scale. Stale stored glyphs are removed, as they cannot locate the shown text.
    /// Hidden or unresolvable paths return `None`; the writable document is never changed.
    pub fn path_layout(&mut self, doc: &Document, path: &InstancePath) -> Option<(Affine, Val)> {
        self.inspect_path(doc, path, |transform, data, stale| {
            let mut data = data.clone();
            if stale && let Val::Obj(fields) = &mut data {
                fields.remove("derivedTextData");
            }
            (transform, data)
        })
    }

    fn inspect_path<T>(
        &mut self,
        doc: &Document,
        path: &InstancePath,
        capture: impl FnOnce(Affine, &Val, bool) -> T,
    ) -> Option<T> {
        let mut canvas = RenderContext::new_with(1, 1, RenderSettings::default());
        let screen = Rect::new(0.0, 0.0, 1.0, 1.0);
        let mut ctx = self.context(doc, &mut canvas, screen, MAX_RENDER_WORK, 0);
        ctx.focus(path, Affine::IDENTITY, false, capture)
    }

    // Span duration is the elapsed time (no `Instant`: this crate also builds for wasm).
    #[tracing::instrument(
        level = "debug",
        skip_all,
        fields(width = viewport.width, height = viewport.height)
    )]
    fn render_budgeted(
        &mut self,
        doc: &Document,
        root: Target<'_>,
        viewport: &Viewport,
        work: usize,
        preparation_skipped: usize,
    ) -> Frame {
        let (w, h) = (viewport.width.max(1), viewport.height.max(1));
        let mut rc = RenderContext::new_with(w, h, RenderSettings::default());
        let full = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        if let Some(bg) = viewport.background {
            rc.set_paint(bg);
            rc.fill_rect(&full);
        }
        let (stats, wanted) = self.walk(
            doc,
            root,
            viewport.transform,
            full,
            &mut rc,
            work,
            preparation_skipped,
        );
        rc.flush();
        let mut pixmap = Pixmap::new(w, h);
        rc.render(&mut pixmap, &mut Resources::new());
        Frame {
            pixmap,
            stats,
            wanted,
        }
    }

    /// Like [`Renderer::render`], with rasterizing split across the current Rayon thread pool.
    ///
    /// The document is walked once into a recording; each horizontal strip of the output then
    /// replays the commands that can reach it (blurs and shadows included) on its own thread.
    /// Same `Stats` as `render`; pixels may differ by rounding (a channel by 1 or 2) because
    /// each strip has its own origin. Uses `render` when the pool has one thread or the output
    /// is too short to split.
    #[cfg(feature = "parallel")]
    pub fn render_parallel(&mut self, doc: &Document, root: Guid, viewport: &Viewport) -> Frame {
        use rayon::prelude::*;

        /// Shorter strips cost more in per-strip setup than they save.
        const MIN_ROWS: u32 = 32;
        let (w, h) = (viewport.width.max(1), viewport.height.max(1));
        let height = u32::from(h);
        let threads = rayon::current_num_threads();
        // More strips than threads evens out content that is not spread evenly.
        let wanted = u32::try_from(threads.saturating_mul(2)).unwrap_or(u32::MAX);
        let count = wanted.min(height / MIN_ROWS);
        if threads < 2 || count < 2 {
            return self.render(doc, root, viewport);
        }
        let full = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        let mut rec = record::Recorder::new();
        if let Some(bg) = viewport.background {
            rec.set_paint(bg.into());
            rec.fill_rect(&full);
        }
        let (stats, wanted) = self.walk(
            doc,
            Target::Node(root),
            viewport.transform,
            full,
            &mut rec,
            MAX_RENDER_WORK,
            0,
        );
        let rows: Vec<(u32, u32)> = (0..count)
            .map(|i| (height * i / count, height * (i + 1) / count))
            .collect();
        let parts: Vec<Pixmap> = rows
            .par_iter()
            .map(|&(y0, y1)| {
                // At most the output height, which is a u16.
                let sh = u16::try_from(y1 - y0).unwrap_or(u16::MAX);
                let mut rc = RenderContext::new_with(w, sh, RenderSettings::default());
                let rows = Rect::new(0.0, f64::from(y0), f64::from(w), f64::from(y1));
                rec.replay(&mut rc, rows, Affine::translate((0.0, -f64::from(y0))));
                rc.flush();
                let mut part = Pixmap::new(w, sh);
                rc.render(&mut part, &mut Resources::new());
                part
            })
            .collect();
        let mut pixmap = Pixmap::new(w, h);
        let stride = usize::from(w) * 4;
        let out = pixmap.data_as_u8_slice_mut();
        for (part, &(y0, _)) in parts.iter().zip(&rows) {
            let src = part.data_as_u8_slice();
            out[y0 as usize * stride..][..src.len()].copy_from_slice(src);
        }
        Frame {
            pixmap,
            stats,
            wanted,
        }
    }

    /// Walks `root` and issues its drawing to `canvas`. `screen` is the output area for culling;
    /// `work` the work budget (see [`MAX_RENDER_WORK`]).
    #[expect(
        clippy::too_many_arguments,
        reason = "one private entry point shared by every render mode"
    )]
    fn walk(
        &mut self,
        doc: &Document,
        root: Target<'_>,
        transform: Affine,
        screen: Rect,
        canvas: &mut dyn Canvas,
        work: usize,
        preparation_skipped: usize,
    ) -> (Stats, Vec<ImageRequest>) {
        let mut ctx = self.context(doc, canvas, screen, work, preparation_skipped);
        let root = match root {
            Target::Node(id) => id,
            Target::Path(path) => {
                ctx.focus(path, transform, true, |_, _, _| ());
                ctx.stats.attempted_work = work.saturating_sub(ctx.work_left);
                return (ctx.stats, ctx.wanted);
            }
        };
        if let Some(node) = doc.node(root) {
            ctx.enter_ancestor_modes(node.parent);
            if node.kind == "CANVAS" || node.kind == "DOCUMENT" {
                ctx.push_modes(&node.data);
                ctx.draw_children(node, &node.data, transform, None);
            } else {
                let parent = node.parent.map_or(Some(Affine::IDENTITY), |p| {
                    absolute_transform_with_budget(doc, p, &mut ctx.work_left)
                });
                if let Some(parent) = parent {
                    if ctx.charge_work() {
                        ctx.draw(node, transform * parent, None);
                    }
                } else {
                    ctx.exhausted = true;
                    ctx.stats.budget_exhausted += 1;
                }
            }
        }
        ctx.stats.attempted_work = work.saturating_sub(ctx.work_left);
        (ctx.stats, ctx.wanted)
    }
    /// A drawing context for one frame over `canvas`; `screen` is the output area for culling.
    fn context<'a>(
        &'a mut self,
        doc: &'a Document,
        canvas: &'a mut dyn Canvas,
        screen: Rect,
        work: usize,
        preparation_skipped: usize,
    ) -> Ctx<'a> {
        self.images.begin_frame();
        let (definitions, variables) = self.document_indexes(doc);
        Ctx {
            doc,
            rc: record::Drawing::new(canvas),
            stats: Stats {
                preparation_skipped,
                ..Stats::default()
            },
            images: &self.images,
            emoji_source: &mut self.emoji_source,
            wanted: Vec::new(),
            fonts: if self.system_fonts {
                Some(&mut self.fonts)
            } else {
                None
            },
            overrides: Overrides::new(definitions.clone()),
            definitions,
            variables,
            inspection_work: &mut self.inspection_work,
            work_left: work,
            depth: 0,
            patterns: pattern::PatternState::default(),
            exhausted: false,
            screen,
            inherited_reach: 0.0,
            // A scroll layer pass draws nothing until its frame.
            inspect: self
                .prototype
                .pass
                .starts_hidden()
                .then_some(Inspect::Layer),
            outer: None,
            found: Vec::new(),
            prototype: self.prototype.clone(),
            next_remap: None,
            remaps: Vec::new(),
            variants: std::collections::HashMap::new(),
            child_scroll: None,
            scrollers: Vec::new(),
            child_filter: None,
            scroll_depth: 0,
            clips: Vec::new(),
            clip: None,
            playhead: self.playhead.clone(),
            shaders: self
                .shaders
                .clone()
                .or_else(|| self.images.shaders(doc.lineage)),
            delays: Vec::new(),
            // The session's own modes come first; a frame's explicit mode does not replace them.
            active_modes: self.prototype.modes.clone(),
        }
    }
    /// Counts visible stored emoji on every page using the draw walk's overrides, truncation
    /// and font lookup, without scene geometry, layout or viewport culling. Platform emoji
    /// sources may rasterize on cache misses. Counts
    /// are lower bounds when `budget_exhausted` or `depth_skipped` is nonzero. Clipping and
    /// masks do not remove glyphs from this metadata inventory.
    pub fn emoji_counts(&mut self, doc: &Document) -> Stats {
        // No Vello drawing in metadata mode; the platform source can still rasterize.
        let mut canvas = RenderContext::new(1, 1);
        let mut ctx = self.context(doc, &mut canvas, Rect::ZERO, MAX_RENDER_WORK, 0);
        ctx.inspect = Some(Inspect::Emoji);
        for page in &doc.pages {
            if let Some(node) = doc.node(*page) {
                ctx.draw_children(node, &node.data, Affine::IDENTITY, None);
            }
            if ctx.exhausted {
                break;
            }
        }
        ctx.stats.attempted_work = MAX_RENDER_WORK.saturating_sub(ctx.work_left);
        ctx.stats
    }

    pub fn render_fit(
        &mut self,
        doc: &Document,
        root: Guid,
        scale: f64,
        padding: f64,
        background: Option<AlphaColor<Srgb>>,
    ) -> Option<Frame> {
        let (viewport, omitted, prep_work) =
            fit_viewport(doc, root, scale.max(MIN_FIT_SCALE), padding, background)?;
        let mut frame = self.render_budgeted(
            doc,
            Target::Node(root),
            &viewport,
            MAX_RENDER_WORK.saturating_sub(prep_work),
            omitted,
        );
        frame.stats.attempted_work += prep_work;
        Some(frame)
    }

    /// [`Renderer::render_fit`] with every image read at full sharpness
    /// ([`Renderer::render_complete`]).
    pub fn render_fit_complete(
        &mut self,
        doc: &Document,
        root: Guid,
        scale: f64,
        padding: f64,
        background: Option<AlphaColor<Srgb>>,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Option<Frame> {
        let (viewport, _, _) =
            fit_viewport(doc, root, scale.max(MIN_FIT_SCALE), padding, background)?;
        Some(self.render_complete(doc, root, &viewport, read))
    }

    /// What an export of `root` draws, cropped like Figma's export (its render bounds): the
    /// pixels actually drawn, and never less than the box of a frame, component or instance
    /// (a page has no box). Text and shapes shrink to their ink, a shadow or an overflowing
    /// child widens the crop. `background` is painted under the crop afterwards. `None` when
    /// nothing is drawn.
    pub fn render_export_complete(
        &mut self,
        doc: &Document,
        root: Guid,
        scale: f64,
        background: Option<AlphaColor<Srgb>>,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Option<Frame> {
        self.render_export_with_bounds(doc, root, scale, background, false, read)
    }

    /// [`Renderer::render_export_complete`] with the text layer box kept when requested.
    pub fn render_export_with_bounds(
        &mut self,
        doc: &Document,
        root: Guid,
        scale: f64,
        background: Option<AlphaColor<Srgb>>,
        absolute_text_bounds: bool,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Option<Frame> {
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        if let Some((content, viewport)) = slice_export(doc, root, scale, None) {
            let mut frame = self.render_complete(doc, content, &viewport, read);
            let full = Rect::new(
                0.0,
                0.0,
                f64::from(viewport.width),
                f64::from(viewport.height),
            );
            frame.pixmap = crop_pixmap(&frame.pixmap, full, background);
            return Some(frame);
        }
        let (mut viewport, _, _) = fit_viewport(doc, root, scale, 0.0, None)?;
        let crop = self.export_crop(doc, root, &viewport, absolute_text_bounds)?;
        // The crop starts between pixels: move the drawing so its corner falls on one, and
        // leave room for the rounded-up size.
        let shift = Vec2::new(crop.x0 - crop.x0.floor(), crop.y0 - crop.y0.floor());
        viewport.transform = Affine::translate(-shift) * viewport.transform;
        viewport.width = viewport.width.saturating_add(1);
        viewport.height = viewport.height.saturating_add(1);
        let crop = crop - shift;
        let mut frame = self.render_complete(doc, root, &viewport, read);
        frame.pixmap = crop_pixmap(&frame.pixmap, crop, background);
        Some(frame)
    }

    /// [`Renderer::render_export_complete`] as SVG: the `viewBox` is the crop (the ink of the
    /// drawn fills, at least a frame-like layer's box). `None` when nothing is drawn.
    pub fn render_export_svg_complete(
        &mut self,
        doc: &Document,
        root: Guid,
        scale: f64,
        background: Option<AlphaColor<Srgb>>,
        limit: usize,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Option<svg::Svg> {
        self.render_export_svg_with_bounds(doc, root, scale, background, limit, false, read)
    }

    /// [`Renderer::render_export_svg_complete`] with the text layer box kept when requested.
    #[expect(clippy::too_many_arguments, reason = "export SVG plus text bounds")]
    pub fn render_export_svg_with_bounds(
        &mut self,
        doc: &Document,
        root: Guid,
        scale: f64,
        background: Option<AlphaColor<Srgb>>,
        limit: usize,
        absolute_text_bounds: bool,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Option<svg::Svg> {
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        if let Some((content, viewport)) = slice_export(doc, root, scale, background) {
            let full = Rect::new(
                0.0,
                0.0,
                f64::from(viewport.width),
                f64::from(viewport.height),
            );
            return Some(self.complete_svg(doc, read, |this, originals| {
                this.render_svg_view(
                    doc,
                    Target::Node(content),
                    &viewport,
                    limit,
                    Some(full),
                    originals,
                )
            }));
        }
        let (viewport, _, _) = fit_viewport(doc, root, scale, 0.0, background)?;
        let crop = self.export_crop(doc, root, &viewport, absolute_text_bounds)?;
        Some(self.complete_svg(doc, read, |this, originals| {
            this.render_svg_view(
                doc,
                Target::Node(root),
                &viewport,
                limit,
                Some(crop),
                originals,
            )
        }))
    }

    /// The export crop of `root` in `viewport` (output pixels): the area its drawing covers
    /// ([`ink::InkCanvas`]), never less than a frame-like layer's box. `None` when it draws
    /// nothing.
    fn export_crop(
        &mut self,
        doc: &Document,
        root: Guid,
        viewport: &Viewport,
        absolute_text_bounds: bool,
    ) -> Option<Rect> {
        let full = Rect::new(
            0.0,
            0.0,
            f64::from(viewport.width.max(1)),
            f64::from(viewport.height.max(1)),
        );
        let mut canvas = ink::InkCanvas::new();
        let (_, wanted) = self.walk(
            doc,
            Target::Node(root),
            viewport.transform,
            full,
            &mut canvas,
            MAX_RENDER_WORK,
            0,
        );
        // Images this walk asked for are read by the render after it, which must be able
        // to ask again.
        for want in &wanted {
            self.images.abandon(&want.key, want.level);
        }
        if absolute_text_bounds && doc.node(root).is_some_and(|node| node.kind == "TEXT") {
            let bounds = viewport
                .transform
                .transform_rect_bbox(node_bounds(doc, root)?);
            return crop_rect(None, Some(bounds), viewport);
        }
        crop_rect(canvas.ink(), export_keep(doc, root, viewport), viewport)
    }

    /// [`Renderer::render_fit_complete`] written as SVG (see [`svg`]); `None` when nothing is
    /// visible. The markup is dropped (and [`svg::Svg::over_limit`] set) past about `limit`
    /// bytes.
    #[expect(
        clippy::too_many_arguments,
        reason = "render_fit_complete plus the size limit"
    )]
    pub fn render_fit_svg_complete(
        &mut self,
        doc: &Document,
        root: Guid,
        scale: f64,
        padding: f64,
        background: Option<AlphaColor<Srgb>>,
        limit: usize,
        read: impl FnMut(&ImageRequest) -> Option<Vec<u8>>,
    ) -> Option<svg::Svg> {
        let (viewport, _, _) =
            fit_viewport(doc, root, scale.max(MIN_FIT_SCALE), padding, background)?;
        Some(self.render_svg_complete(doc, root, &viewport, limit, read))
    }
}

/// The box an export of `root` keeps even where nothing is drawn: a frame-like layer's own
/// box (output pixels), as Figma's export does. `None` for pages and other layers.
fn export_keep(doc: &Document, root: Guid, viewport: &Viewport) -> Option<Rect> {
    let node = doc.node(root)?;
    if !is_container(&node.kind) {
        return None;
    }
    Some(
        viewport
            .transform
            .transform_rect_bbox(node_bounds(doc, root)?),
    )
}

/// The export crop: `ink` and `keep` together, kept inside the viewport. Like Figma's
/// export it starts exactly where the drawing does; only its size is rounded up to whole
/// pixels. `None` when both are empty.
fn crop_rect(ink: Option<Rect>, keep: Option<Rect>, viewport: &Viewport) -> Option<Rect> {
    let area = match (ink, keep) {
        (Some(a), Some(b)) => a.union(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return None,
    };
    let full = Rect::new(
        0.0,
        0.0,
        f64::from(viewport.width.max(1)),
        f64::from(viewport.height.max(1)),
    );
    let area = area.intersect(full);
    if !area.is_finite() || area.is_zero_area() {
        return None;
    }
    // Ignore float noise near whole pixels without losing a subpixel short side.
    let pixels = |side: f64| (side - 2e-3).ceil().max(1.0);
    let size = Size::new(pixels(area.width()), pixels(area.height()));
    Some(Rect::from_origin_size(area.origin(), size))
}

/// The pixels of `pixmap` inside `area` (whole pixels), over `background` when one is given.
fn crop_pixmap(pixmap: &Pixmap, area: Rect, background: Option<AlphaColor<Srgb>>) -> Pixmap {
    let src_w = usize::from(pixmap.width());
    let src_h = usize::from(pixmap.height());
    // Whole pixels (the shifted crop may be off by float noise), inside the source.
    let (x0, y0) = (
        (area.x0.round().max(0.0) as usize).min(src_w),
        (area.y0.round().max(0.0) as usize).min(src_h),
    );
    // At most the source size, which fits a u16.
    let w = u16::try_from((area.width().round() as usize).min(src_w - x0)).unwrap_or(u16::MAX);
    let h = u16::try_from((area.height().round() as usize).min(src_h - y0)).unwrap_or(u16::MAX);
    let mut out = Pixmap::new(w, h);
    let src = pixmap.data_as_u8_slice();
    let bg = background.map(|c| c.premultiply().to_rgba8().to_u8_array());
    let dst = out.data_as_u8_slice_mut();
    let row = usize::from(w) * 4;
    for y in 0..usize::from(h) {
        let from = ((y0 + y) * src_w + x0) * 4;
        let line = &mut dst[y * row..(y + 1) * row];
        line.copy_from_slice(&src[from..from + row]);
        if let Some(bg) = bg {
            // Source over background, both premultiplied.
            for px in line.as_chunks_mut::<4>().0 {
                let keep = 255 - u16::from(px[3]);
                for c in 0..4 {
                    px[c] = px[c].saturating_add(((u16::from(bg[c]) * keep + 127) / 255) as u8);
                }
            }
        }
    }
    out
}

/// The viewport showing `root`'s content at `scale` (shrunk to fit [`MAX_SIDE`]) with `padding`,
/// with the number of bounds omitted and the work spent finding them (see [`MAX_RENDER_WORK`]).
fn fit_viewport(
    doc: &Document,
    root: Guid,
    mut scale: f64,
    padding: f64,
    background: Option<AlphaColor<Srgb>>,
) -> Option<(Viewport, usize, usize)> {
    {
        let (bounds, omitted, prep_work) = content_bounds_with_budget(doc, root, MAX_RENDER_WORK);
        let bounds = bounds?;
        let longest = bounds.width().max(bounds.height()) * scale + padding * 2.0;
        if longest > f64::from(MAX_SIDE) {
            scale *= (f64::from(MAX_SIDE) - padding * 2.0) / (longest - padding * 2.0);
        }
        let width = (bounds.width() * scale + padding * 2.0).ceil().max(1.0) as u16;
        let height = (bounds.height() * scale + padding * 2.0).ceil().max(1.0) as u16;
        let transform = Affine::translate((padding, padding))
            * Affine::scale(scale)
            * Affine::translate((-bounds.x0, -bounds.y0));
        Some((
            Viewport {
                width,
                height,
                transform,
                background,
            },
            omitted,
            prep_work,
        ))
    }
}

/// The export of `root` when it is a slice: its parent, drawn through a viewport that maps the
/// slice's box to the output at `scale`, so the content under the slice shows. `None` for any
/// other node.
fn slice_export(
    doc: &Document,
    root: Guid,
    mut scale: f64,
    background: Option<AlphaColor<Srgb>>,
) -> Option<(Guid, Viewport)> {
    let node = doc.node(root)?;
    if node.kind != "SLICE" {
        return None;
    }
    let (w, h) = size(&node.data);
    let origin = absolute_transform(doc, root).translation();
    let longest = w.max(h) * scale;
    if longest > f64::from(MAX_SIDE) {
        scale *= f64::from(MAX_SIDE) / longest;
    }
    let viewport = Viewport {
        width: (w * scale).ceil().max(1.0) as u16,
        height: (h * scale).ceil().max(1.0) as u16,
        transform: Affine::scale(scale) * Affine::translate(-origin),
        background,
    };
    Some((node.parent?, viewport))
}

/// Whether a node is an open path, the only kind that takes line-end caps: a `LINE`, or a
/// `VECTOR` whose network is not closed.
pub fn is_open_path(kind: &str, data: &Val, blobs: &[Vec<u8>]) -> bool {
    kind == "LINE" || (kind == "VECTOR" && !network::closed(data, blobs))
}

/// The page background colour Figma shows behind a canvas.
pub fn page_background(doc: &Document, page: Guid) -> AlphaColor<Srgb> {
    doc.node(page)
        .and_then(|p| paint::color(p.data.get("backgroundColor"), 1.0))
        .unwrap_or(AlphaColor::new([0.96, 0.96, 0.96, 1.0]))
}

/// Node-to-page transform (product of ancestor transforms; pages contribute nothing).
pub fn absolute_transform(doc: &Document, id: Guid) -> Affine {
    let mut remaining = usize::MAX;
    absolute_transform_with_budget(doc, id, &mut remaining).unwrap_or(Affine::IDENTITY)
}
fn absolute_transform_with_budget(
    doc: &Document,
    id: Guid,
    remaining: &mut usize,
) -> Option<Affine> {
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut cur = Some(id);
    while let Some(c) = cur {
        if *remaining == 0 {
            return None;
        }
        *remaining -= 1;
        if !seen.insert(c) {
            break;
        }
        let Some(node) = doc.node(c) else {
            break;
        };
        if node.kind == "CANVAS" || node.kind == "DOCUMENT" {
            break;
        }
        chain.push(affine(node.data.get("transform")));
        cur = node.parent;
    }
    Some(chain.iter().rev().fold(Affine::IDENTITY, |acc, t| acc * *t))
}
pub fn node_bounds(doc: &Document, id: Guid) -> Option<Rect> {
    let mut remaining = usize::MAX;
    node_bounds_with_budget(doc, id, &mut remaining)
}
fn node_bounds_with_budget(doc: &Document, id: Guid, remaining: &mut usize) -> Option<Rect> {
    let node = doc.node(id)?;
    let (w, h) = size(&node.data);
    Some(transformed_bounds(
        absolute_transform_with_budget(doc, id, remaining)?,
        Rect::new(0.0, 0.0, w, h),
    ))
}
fn visible(data: &Val) -> bool {
    data.flag("visible") != Some(false)
}
pub fn content_bounds(doc: &Document, root: Guid) -> Option<Rect> {
    content_bounds_with_budget(doc, root, MAX_RENDER_WORK).0
}
fn content_bounds_with_budget(
    doc: &Document,
    root: Guid,
    mut remaining: usize,
) -> (Option<Rect>, usize, usize) {
    let Some(node) = doc.node(root) else {
        return (None, 0, 0);
    };
    let initial = remaining;
    let root_parent = if node.kind == "CANVAS" || node.kind == "DOCUMENT" {
        Affine::IDENTITY
    } else {
        node.parent
            .and_then(|parent| absolute_transform_with_budget(doc, parent, &mut remaining))
            .unwrap_or(Affine::IDENTITY)
    };
    let mut out: Option<Rect> = None;
    let mut omitted = 0;
    let mut seen = std::collections::HashSet::new();
    let mut stack = Vec::new();
    if node.kind == "CANVAS" || node.kind == "DOCUMENT" {
        stack.extend(doc.children(root).iter().rev().map(|id| (*id, root_parent)));
    } else {
        stack.push((root, root_parent));
    }
    while let Some((id, parent)) = stack.pop() {
        if remaining == 0 {
            omitted += 1 + stack.len();
            break;
        }
        remaining -= 1;
        if !seen.insert(id) {
            continue;
        }
        let Some(child) = doc.node(id) else { continue };
        if !visible(&child.data)
            || (id != root
                && child.kind == "FRAME"
                && child.data.flag("isSlotContent") == Some(true)
                && child
                    .parent
                    .and_then(|id| doc.node(id))
                    .is_some_and(|p| p.kind == "CANVAS"))
        {
            continue;
        }
        let world = parent * affine(child.data.get("transform"));
        let (w, h) = size(&child.data);
        let margin = overhang(&child.kind, &child.data, w, h);
        let mut bounds =
            transformed_bounds(world, Rect::new(-margin, -margin, w + margin, h + margin));
        // A clipping frame cuts its own stroke and effects too; a boolean's stored result
        // keeps them, and only its operands stay out.
        if clips_content(&child.kind, &child.data) {
            bounds = bounds.intersect(transformed_bounds(world, Rect::new(0.0, 0.0, w, h)));
        }
        out = Some(out.map_or(bounds, |current| current.union(bounds)));
        if !clips_hits(&child.kind, &child.data, &doc.blobs) {
            stack.extend(doc.children(id).iter().rev().map(|id| (*id, world)));
        }
    }
    (
        out.map(|b| b.inflate(1.0, 1.0)),
        omitted,
        initial - remaining,
    )
}

/// Whether nothing of a node's content outside its box is drawn, so a point there cannot hit
/// its children: a frame that clips its content, or a boolean that draws its stored result
/// (one that falls back paints its operands whole).
pub fn clips_hits(kind: &str, data: &Val, blobs: &[Vec<u8>]) -> bool {
    clips_content(kind, data)
        || (kind == "BOOLEAN_OPERATION" && {
            let mut ignored = 0;
            draws_stored_result(
                data,
                geometry(data, "fillGeometry", blobs, &mut ignored).len(),
                geometry(data, "strokeGeometry", blobs, &mut ignored).len(),
            )
        })
}

fn computed_boolean_paths(doc: &Document, id: Guid, data: &Val) -> Option<BezPath> {
    use figstudio_fig::edit::{outline::combine, vector_net::BooleanOp};

    let operation = BooleanOp::from_figma_name(data.text("booleanOperation")?)?;
    let mut operands = Vec::new();
    for child_id in children_topmost_first(doc.children(id), data).rev() {
        let child = doc.node(child_id)?;
        if !visible(&child.data) || !matches!(child.kind.as_str(), "RECTANGLE" | "ELLIPSE") {
            return None;
        }
        let shape = base_shape(&child.kind, &child.data)?;
        operands.push(affine(child.data.get("transform")) * shape);
    }
    (operands.len() >= 2).then_some(())?;
    combine(operation, &operands).ok()
}

/// Whether a boolean draws its stored result instead of its operands, given how many of its
/// stored fill and stroke paths decoded: some geometry is whole, and each kind of paint that
/// shows has whole geometry. Empty decoded geometry is authoritative; missing or partially
/// decoded is not.
fn draws_stored_result(data: &Val, fills: usize, strokes: usize) -> bool {
    let whole = |key, decoded: usize| matches!(data.get(key), Some(Val::Arr(paths)) if paths.len() == decoded);
    let (has_fill, has_stroke) = (
        whole("fillGeometry", fills),
        whole("strokeGeometry", strokes),
    );
    let visible = |key| {
        data.get(key)
            .is_some_and(|paints| paints.items().iter().any(effects::paint_has_alpha))
    };
    (has_fill || has_stroke)
        && (!visible("fillPaints") || has_fill)
        && (!visible("strokePaints") || has_stroke)
}

/// How far (in local units) a node can draw outside its frame: strokes, effects, and text
/// that overflows its box. Deliberately generous; culling must never hide something visible.
fn overhang(kind: &str, data: &Val, w: f64, h: f64) -> f64 {
    let mut m = 1.0;
    if data
        .get("strokePaints")
        .is_some_and(|p| !p.items().is_empty())
    {
        // Outside strokes plus miter joins (Figma's miter limit is 4).
        m += stroke::max_weight(data) * 4.0;
    }
    m += effects_reach(data.get("effects"));
    if kind == "TEXT" {
        m += w.max(h) + f64::from(data.num("fontSize").unwrap_or(12.0)) * 4.0;
    }
    m
}

/// How far (in local units) a node's visible effects can draw outside it.
fn effects_reach(effects: Option<&Val>) -> f64 {
    effects
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter(|e| e.flag("visible") != Some(false))
        .map(effect_reach)
        .sum()
}

/// Clip for an inside stroke: the union of the fill shape, with the first path's rule.
/// `fill` must not be empty.
fn inside_clip(fill: &[GeomPath]) -> (BezPath, vello_cpu::peniko::Fill) {
    let mut clip = BezPath::new();
    for g in fill {
        clip.extend(g.path.iter());
    }
    (clip, fill[0].rule)
}

/// Closed box-like shapes whose fill path is the stroke-alignment boundary.
fn is_box_shape(kind: &str) -> bool {
    is_container(kind) || matches!(kind, "RECTANGLE" | "ROUNDED_RECTANGLE" | "ELLIPSE")
}

/// How far (in local units) one effect moves or spreads what it applies to.
fn effect_reach(e: &Val) -> f64 {
    let r = f64::from(e.num("radius").unwrap_or(0.0).abs());
    let spread = f64::from(e.num("spread").unwrap_or(0.0).abs());
    let (dx, dy) = e.get("offset").map_or((0.0, 0.0), |o| {
        (
            f64::from(o.num("x").unwrap_or(0.0)),
            f64::from(o.num("y").unwrap_or(0.0)),
        )
    });
    r * 3.0 + spread + dx.abs() + dy.abs()
}

impl Ctx<'_> {
    /// True when the node certainly draws nothing inside the output. Only nodes whose content
    /// stays within their frame are tested: leaves, clipping frames and instances, and boolean
    /// operations that draw their stored result. Other containers are walked so their
    /// children decide for themselves.
    fn off_screen(
        &self,
        node: &Node,
        kind: &str,
        data: &Val,
        world: Affine,
        w: f64,
        h: f64,
    ) -> bool {
        let leaf = kind != "INSTANCE" && self.overrides.children(self.doc, node).is_empty();
        let bounded = leaf || clips_content(kind, data);
        if !bounded && kind != "BOOLEAN_OPERATION" {
            return false;
        }
        let m = overhang(kind, data, w, h);
        let r = self.inherited_reach;
        let b = transformed_bounds(world, Rect::new(-m, -m, w + m, h + m)).inflate(r, r);
        if !b.overlaps(self.screen) {
            // Whether a boolean draws its stored result decides only here, so its geometry is
            // decoded only for a box that misses the output.
            return bounded || clips_hits(kind, data, &self.doc.blobs);
        }
        // A leaf smaller than a quarter pixel each way contributes nothing visible.
        leaf && kind != "TEXT" && {
            let tiny = transformed_bounds(world, Rect::new(0.0, 0.0, w, h));
            tiny.width() < 0.25 && tiny.height() < 0.25 && m <= 1.0
        }
    }

    /// Patched node data (overrides, then motion at the playhead), plus whether glyphs are
    /// stale or inherited ink remains approximate.
    fn patched<'n>(
        &self,
        node: &'n Node,
        path: Option<&[Guid]>,
        parent: Option<(&Val, &Val)>,
    ) -> (Cow<'n, Val>, bool, bool) {
        let (data, stale, ink) = self.overridden(node, path, parent);
        let Some(playhead) = &self.playhead else {
            return (data, stale, ink);
        };
        let delay = self.delays.iter().sum();
        match playhead
            .motion
            .pose(self.doc, node, &data, delay, playhead.time_us)
        {
            Some(pose) => {
                let mut data = data.into_owned();
                motion::apply(&node.kind, &mut data, &pose);
                (Cow::Owned(data), stale, ink)
            }
            None => (data, stale, ink),
        }
    }

    /// Node data with instance overrides applied (see [`Ctx::patched`]).
    fn overridden<'n>(
        &self,
        node: &'n Node,
        path: Option<&[Guid]>,
        parent: Option<(&Val, &Val)>,
    ) -> (Cow<'n, Val>, bool, bool) {
        let Some(path) = path else {
            return (Cow::Borrowed(&node.data), false, false);
        };
        let matches = self.overrides.matches(path);
        let property_patch = self.overrides.property_patch(&node.data);
        let outer_scale = |field: &str| self.overrides.outer_scale(&matches, field);
        let (move_by, grow_by) = (outer_scale("transform"), outer_scale("size"));
        let transform_stated = matches.iter().any(|p| p.data.get("transform").is_some());
        if matches.is_empty()
            && property_patch == Val::Obj(figstudio_fig::Obj::new())
            && move_by == 1.0
            && grow_by == 1.0
            && parent.is_none()
        {
            return (Cow::Borrowed(&node.data), false, false);
        }
        let mut text_changed = property_patch
            .get("textData")
            .is_some_and(|t| node.data.get("textData") != Some(t));
        let mut glyphs_fresh = false;
        let mut stale_decorations = false;
        let mut stroke_stale = false;
        const DECORATION_OVERRIDE_KEYS: [&str; 7] = [
            "textDecoration",
            "textDecorationThickness",
            "textUnderlineOffset",
            "textDecorationStyle",
            "textDecorationSkipInk",
            "styleIdForText",
            "inheritTextStyleID",
        ];
        let mut data = resolve::merge(&node.data, &property_patch, &matches, |data, p| {
            // Stored stroke outlines no longer match an overridden stroke unless a derived
            // patch stores new ones.
            if !p.derived
                && stroke::STROKE_SHAPE
                    .iter()
                    .any(|k| p.data.get(k).is_some_and(|v| data.get(k) != Some(v)))
            {
                stroke_stale = true;
            }
            if p.data.get("strokeGeometry").is_some() {
                stroke_stale = false;
            }
            if p.data.get("textData").is_some() && !p.derived {
                text_changed = true;
                glyphs_fresh = false;
            }
            let detaches_text_style = !p.derived
                && p.data.get("styleIdForText").is_none()
                && p.data.get("inheritTextStyleID").is_none()
                && (data.get("styleIdForText").is_some()
                    || data.get("inheritTextStyleID").is_some())
                && DECORATION_OVERRIDE_KEYS[..5]
                    .iter()
                    .any(|k| p.data.get(k).is_some());
            if !p.derived
                && (detaches_text_style
                    || DECORATION_OVERRIDE_KEYS
                        .iter()
                        .any(|k| p.data.get(k).is_some_and(|v| data.get(k) != Some(v))))
            {
                stale_decorations = true;
            }
            if p.data.get("derivedTextData").is_some() && p.derived {
                glyphs_fresh = true;
                stale_decorations = false;
            }
        });
        // shortcut: vector-like nodes have no base shape to redraw from, so they keep the old
        // outline (about 25 nodes in the private file); restroke the vector network if one shows.
        if stroke_stale
            && base_shape(&node.kind, &data).is_some()
            && let Val::Obj(o) = &mut data
        {
            o.remove("strokeGeometry");
        }
        // Stored decoration rectangles no longer match an overridden decoration property unless a
        // derived patch supplied fresh derivedTextData. Remove only `decorations` so exact
        // stored glyphs stay intact; `text::stored` counts unbacked non-NONE decorations.
        if stale_decorations && let Some(Val::Obj(derived)) = data.get_mut("derivedTextData") {
            derived.remove("decorations");
        }
        if !transform_stated && let Some((old, new)) = parent {
            layout::constrain(&node.data, &mut data, old, new, (move_by, grow_by));
        }
        resolve::scale_inherited(&mut data, outer_scale);
        resolve::inherit_swapped(self.doc, &node.data, &mut data);
        let stale_glyphs = text_changed && !glyphs_fresh;
        let approximate_ink = layout::approximate_ink(&data, &node.kind, stale_glyphs, outer_scale);
        (Cow::Owned(data), stale_glyphs, approximate_ink)
    }

    fn geometry_scale(&self, path: Option<&[Guid]>, field: &str) -> f64 {
        path.map(|path| {
            let matches = self.overrides.matches(path);
            self.overrides.outer_scale(&matches, field)
        })
        .unwrap_or(1.0)
    }

    fn draw(&mut self, node: &Node, parent: Affine, path: Option<&[Guid]>) {
        self.draw_with_data(node, parent, path, None);
    }

    fn draw_with_data<'n>(
        &mut self,
        node: &'n Node,
        parent: Affine,
        path: Option<&[Guid]>,
        patched: Option<(Cow<'n, Val>, bool, bool)>,
    ) {
        if self.depth >= 96 {
            self.stats.depth_skipped += 1;
            return;
        }
        if !self.charge_work() {
            return;
        }
        self.depth += 1;
        self.stats.approximated_paints += usize::from(self.overrides.invalid_slot(self.doc, node));
        let (data, stale_glyphs, approximate_ink) =
            patched.unwrap_or_else(|| self.patched(node, path, None));
        let data = match self.swapped_variant(node, path, data.as_ref()) {
            Some((swapped, remap)) => {
                self.next_remap = Some((node.id, remap));
                Cow::Owned(swapped)
            }
            None => data,
        };
        let pushed_modes = self.push_modes(&data);
        let (data, unresolved_variables) = self
            .variables
            .paints_with_modes(data.as_ref(), &self.active_modes);
        let data = data.as_ref();
        self.stats.approximated_paints += unresolved_variables;
        if !visible(data) || data.flag("mask") == Some(true) {
            self.pop_modes(pushed_modes);
            self.depth -= 1;
            return;
        }
        let kind = node.kind.as_str();
        let world = parent * affine(data.get("transform"));
        if !world.is_finite() {
            self.stats.invalid_transforms += 1;
            self.pop_modes(pushed_modes);
            self.depth -= 1;
            return;
        }
        if let Some(inspect) = self.inspect {
            // A scroll layer pass: at its frame, draw the children it keeps, unclipped and
            // unscrolled; nothing else.
            if inspect == Inspect::Layer
                && let Some(filter) = self.layer_target(node.id, path)
            {
                self.inspect = None;
                self.child_scroll = None;
                self.child_filter = Some(filter);
                if kind == "INSTANCE" {
                    self.draw_instance(node.id, data, world, path);
                } else {
                    let child_path = path.map(|p| &p[..p.len().saturating_sub(1)]);
                    self.draw_children(node, data, world, child_path);
                }
                self.child_filter = None;
                self.inspect = Some(Inspect::Layer);
                self.pop_modes(pushed_modes);
                self.depth -= 1;
                return;
            }
            let clip = inspect == Inspect::Links && kind != "TEXT" && clips_content(kind, data);
            let mut scroller = false;
            if inspect == Inspect::Links {
                self.found_link(node, path, world, data);
                scroller = self.found_scroller(node, path, world, data);
                self.scroll_depth += usize::from(scroller);
                if kind == "INSTANCE"
                    && let Some(variant) = resolve::symbol_id(data)
                {
                    let key = match path {
                        None => Some(vec![node.id]),
                        Some(keys) => self
                            .outer
                            .map(|o| std::iter::once(o).chain(keys.iter().copied()).collect()),
                    };
                    if let Some(key) = key {
                        self.variants.insert(key, variant);
                    }
                }
            }
            if clip {
                let (width, height) = size(data);
                self.clips.push(prototype::Area {
                    transform: world,
                    width,
                    height,
                });
            }
            if kind == "TEXT" {
                if inspect == Inspect::Emoji && !stale_glyphs {
                    self.emojis(data, world);
                }
            } else if kind == "INSTANCE" {
                self.draw_instance(node.id, data, world, path);
            } else if kind == "CONNECTOR" {
                self.draw_connector(node, world);
            } else {
                let child_path = path.map(|p| &p[..p.len().saturating_sub(1)]);
                self.child_scroll = self.scroll_of(node.id, path, data);
                self.draw_children(node, data, world, child_path);
            }
            if clip {
                self.clips.pop();
            }
            self.scroll_depth -= usize::from(scroller);
            self.pop_modes(pushed_modes);
            self.depth -= 1;
            return;
        }
        let (w, h) = size(data);
        if self.off_screen(node, kind, data, world, w, h) {
            self.stats.culled += 1;
            self.pop_modes(pushed_modes);
            self.depth -= 1;
            return;
        }
        if self.draw_shader_effects(node, data, world, path, (stale_glyphs, approximate_ink)) {
            self.pop_modes(pushed_modes);
            self.depth -= 1;
            return;
        }
        self.stats.nodes += 1;
        self.stats.approximated_instance_ink += usize::from(approximate_ink);
        let blend = paint::blend_mode(data.text("blendMode"));
        // The shape the node's fills and its shadows follow.
        let fill_scale = self.geometry_scale(path, "fillGeometry");
        let mut fill_paths = geometry_scaled(
            data,
            "fillGeometry",
            &self.doc.blobs,
            &mut self.stats.unsupported_paints,
            fill_scale,
        );
        if kind == "VECTOR" && fill_paths.is_empty() {
            // No stored geometry: rebuild the fill from the editable vector network. `fills`
            // owns the count of any visible fill it cannot fully draw.
            fill_paths = network::fills(data, &self.doc.blobs, &mut self.stats.unsupported_paints);
        }
        let mut text_decorations = Vec::new();
        if kind == "TEXT" {
            let paths = self.text_paths(data, stale_glyphs);
            fill_paths = paths.glyphs;
            text_decorations = paths.decorations;
            self.stats.approximated_text_decorations += usize::from(paths.decoration_approximated);
            self.stats.text_axes_unsupported += usize::from(paths.axes_unsupported);
            self.stats.text_features_unapplied += usize::from(paths.features_unapplied);
        } else if fill_paths.is_empty()
            && let Some(shape) = base_shape(kind, data)
        {
            fill_paths.push(GeomPath::plain(shape));
        }
        // A blob that does not decode counts as a skipped paint only where a stroke is
        // painted; a boolean decodes it either way, to decide whether its result is whole.
        let stroked = data
            .get("strokePaints")
            .is_some_and(|p| !p.items().is_empty());
        let stroke_scale = self.geometry_scale(path, "strokeGeometry");
        let mut stroke_paths = if stroked || kind == "BOOLEAN_OPERATION" {
            let mut unpainted = 0;
            let skipped = if stroked {
                &mut self.stats.unsupported_paints
            } else {
                &mut unpainted
            };
            geometry_scaled(
                data,
                "strokeGeometry",
                &self.doc.blobs,
                skipped,
                stroke_scale,
            )
        } else {
            Vec::new()
        };
        // Empty decoded geometry is authoritative; missing or partially decoded is not.
        let has_stroke = matches!(data.get("strokeGeometry"), Some(Val::Arr(paths))
            if paths.len() == stroke_paths.len());
        let boolean_result = kind == "BOOLEAN_OPERATION"
            && draws_stored_result(data, fill_paths.len(), stroke_paths.len());
        let computed_boolean = (kind == "BOOLEAN_OPERATION"
            && !boolean_result
            && data.get("fillGeometry").is_none()
            && data.get("strokeGeometry").is_none())
        .then(|| computed_boolean_paths(self.doc, node.id, data));
        let computed_boolean = computed_boolean.flatten();
        let boolean_result = boolean_result || computed_boolean.is_some();
        if let Some(path) = computed_boolean {
            fill_paths = vec![GeomPath::plain(path)];
        }
        if kind == "BOOLEAN_OPERATION" && !boolean_result {
            // The operands stand in for the fill; a whole stored stroke is still the
            // result's outline, and nothing else would draw it.
            fill_paths.clear();
            if !has_stroke {
                stroke_paths.clear();
            }
        }
        self.stats.approximated_booleans +=
            usize::from(kind == "BOOLEAN_OPERATION" && !boolean_result);
        let emojis = if kind == "TEXT" && !stale_glyphs {
            self.emojis(data, world)
        } else {
            Vec::new()
        };
        // Decorations and emoji rectangles cast shadows, but paint on their own passes.
        let fill_count = fill_paths.len();
        fill_paths.extend(text_decorations.iter().cloned());
        fill_paths.extend(emojis.iter().map(|g| GeomPath::plain(g.rect.to_path(0.1))));
        let shadow_paths = fill_paths;
        let fill_paths = &shadow_paths[..fill_count];
        let casts = casts_shadow(data, &shadow_paths);
        let burn = paint::is_linear_burn(data.text("blendMode"))
            .then(|| self.lone_solid(node, data, fill_paths, stroked, kind))
            .flatten();
        self.stats.approximated_blends += usize::from(blend.is_none() && burn.is_none());
        let mut shadows = Vec::new();
        let mut noise = Vec::new();
        let mut spread_shadows = Vec::new();
        let mut layers = 0;
        // Outermost, so the node's effects and opacity are blended with what is below too.
        if let Some(mode) = blend.filter(|m| *m != BlendMode::default()) {
            self.rc.set_transform(world);
            self.rc.push_blend_layer(mode);
            layers += 1;
        }
        let opacity = data.num("opacity").unwrap_or(1.0).clamp(0.0, 1.0);
        let mut shadow_layers = 0;
        let mut split_shadow = None;
        let outer_reach = self.inherited_reach;
        let silhouette = casts
            && (!emojis.is_empty()
                || (kind == "TEXT"
                    && effects::has_text_paint_overrides(data, !text_decorations.is_empty()))
                || effects::approximate_silhouette(
                    data,
                    (!boolean_result && !self.overrides.children(self.doc, node).is_empty())
                        || kind == "INSTANCE",
                ));
        // Text keeps the silhouette: its run and decoration paints and its emoji rectangles are
        // not yet part of the layer's alpha, so those shadows stay counted.
        let layer_cast = silhouette && kind != "TEXT" && effects::casts_from_layer(data, opacity);

        for effect in data.get("effects").map(Val::items).unwrap_or_default() {
            if effect.flag("visible") == Some(false) {
                continue;
            }
            if !self.admit_effect(effect, &mut shadow_layers) {
                continue;
            }
            if effect.text("type") == Some("DROP_SHADOW")
                && kind != "TEXT"
                && effects::spreads_silhouette(data, effect, casts, silhouette)
                && let Some(grid) = effects::spread_grid(effect, (w, h), world)
            {
                spread_shadows.push((effect, grid));
                continue;
            }
            let radius = effect.num("radius").unwrap_or(0.0).max(0.0);
            let primitive = match effect.text("type") {
                // Cast over the drawn layer when `layer_cast` (the fallback below); a layer with
                // a blend or filter before it keeps the fill silhouette.
                Some("DROP_SHADOW") if layers == 0 && (!casts || layer_cast) => {
                    self.stats.shadows += 1;
                    let merged = self.fallback_shadow(effect);
                    if let Some(mode) = paint::blend_mode(effect.text("blendMode"))
                        .filter(|m| *m != BlendMode::default())
                        && self.rc.begin_shadow(
                            mode,
                            world,
                            effect_reach(effect),
                            Filter::from_primitive(merged.clone()),
                            self.clip.as_ref(),
                        )
                    {
                        split_shadow = Some(effect);
                        // Reserve the same filter slot and culling reach as a merged shadow.
                        layers += 1;
                        self.inherited_reach += effect_reach(effect) * paint::linear_scale(world);
                        continue;
                    }
                    self.stats.approximated_effects +=
                        usize::from(effects::is_approximate(effect, &[], world, false, true));
                    merged
                }
                Some("DROP_SHADOW" | "INNER_SHADOW") if casts => {
                    self.stats.approximated_effects += usize::from(effects::is_approximate(
                        effect,
                        &shadow_paths,
                        world,
                        silhouette,
                        false,
                    ));
                    shadows.push(effect);
                    continue;
                }
                // Progressive blur fades in across the layer; a uniform blur looks far worse
                // than none, so it is skipped (and counted) until it is implemented.
                Some("FOREGROUND_BLUR" | "LAYER_BLUR")
                    if effect.text("blurOpType") == Some("PROGRESSIVE") =>
                {
                    self.stats.skipped_effects += 1;
                    continue;
                }
                Some("FOREGROUND_BLUR" | "LAYER_BLUR") if layers == 0 => {
                    self.stats.blurs += 1;
                    FilterPrimitive::GaussianBlur {
                        std_deviation: radius / 2.0,
                        edge_mode: EdgeMode::None,
                    }
                }
                // Noise and texture need a fill shape to clip to; without one they are skipped.
                Some("NOISE" | "GRAIN") if !fill_paths.is_empty() && self.charge_work() => {
                    noise.push(effect);
                    continue;
                }
                _ => {
                    self.stats.skipped_effects += 1;
                    continue;
                }
            };
            layers += self.push_filter_layer(
                Filter::from_primitive(primitive),
                effect_reach(effect),
                world,
            );
            self.inherited_reach += effect_reach(effect) * paint::linear_scale(world);
        }
        if opacity < 1.0 {
            self.rc.set_transform(world);
            self.rc.push_opacity_layer(opacity);
            layers += 1;
        }

        // Fills.
        for (effect, grid) in spread_shadows {
            let cut = self.draw_spread_shadow(
                node,
                data,
                effect,
                &grid,
                path,
                (stale_glyphs, approximate_ink),
            );
            self.stats.approximated_effects += usize::from(cut);
        }
        let (behind, above): (Vec<_>, Vec<_>) = shadows
            .into_iter()
            .partition(|e| e.text("type") == Some("DROP_SHADOW"));
        for effect in behind {
            self.draw_drop_shadow(effect, &shadow_paths, world);
        }
        if let Some(colour) = burn {
            self.burn_paths(fill_paths, colour, world);
        } else if !text_decorations.is_empty()
            || (kind == "TEXT" && fill_paths.iter().any(|g| g.style != 0))
        {
            self.paint_text_paths(data, fill_paths, &text_decorations, world, w, h);
        } else {
            self.paint_paths(data, "fillPaints", fill_paths, world, w, h);
        }
        self.draw_placed_emojis(data, world, w, h, emojis);
        for effect in above {
            self.draw_inner_shadow(effect, &shadow_paths, world);
        }
        for effect in noise {
            self.draw_noise(effect, fill_paths, world);
        }

        // A frame that clips its content draws its stroke above its children; others below.
        // A boolean's stored stroke outlines its result, so it stays above the operands that
        // stand in for a missing fill.
        let clips = kind != "TEXT" && clips_content(kind, data);
        let stroke_last = clips || kind == "BOOLEAN_OPERATION";
        if !stroke_last {
            self.draw_strokes(kind, data, (fill_paths, &stroke_paths), world, (w, h));
        }

        // Children.
        if kind != "TEXT" {
            let clip = clips.then(|| base_shape(kind, data)).flatten();
            let outer_clip = self.clip.clone();
            if let Some(clip) = &clip {
                self.rc.set_transform(world);
                // Not a layer: clipping does not isolate, so children still blend with
                // what is below the frame.
                self.rc.push_clip_path(clip);
                self.clip = Some((clip.clone(), world));
            }
            if self.layered_out(node.id, path) {
                // A scroll layer pass's base: the frame is drawn empty, its content is a layer.
            } else if kind == "INSTANCE" {
                self.draw_instance(node.id, data, world, path);
            } else if kind == "CONNECTOR" {
                self.draw_connector(node, world);
            } else if !boolean_result {
                // A computed boolean paints its result, never its operand children.
                // Override paths contain instance ancestors, not ordinary frame/group ancestors.
                let child_path = path.map(|p| &p[..p.len().saturating_sub(1)]);
                self.child_scroll = self.scroll_of(node.id, path, data);
                self.draw_children(node, data, world, child_path);
            }
            if clip.is_some() {
                self.rc.pop_clip();
            }
            self.clip = outer_clip;
            if stroke_last {
                self.draw_strokes(kind, data, (fill_paths, &stroke_paths), world, (w, h));
            }
        }
        for _ in usize::from(split_shadow.is_some())..layers {
            self.rc.pop_layer();
        }
        if let Some(effect) = split_shadow {
            let only = self.shadow_only_filter(effect);
            let split = self.rc.end_shadow(only);
            self.stats.approximated_effects += usize::from(
                !split
                    || effect.num("spread").unwrap_or(0.0) != 0.0
                    || effects::is_approximate(effect, &[], world, false, false),
            );
        }
        self.inherited_reach = outer_reach;
        self.pop_modes(pushed_modes);
        self.depth -= 1;
    }

    /// Makes the variable modes `data` sets explicitly the active ones; returns what to hand
    /// to [`Ctx::pop_modes`] to undo it.
    fn push_modes(&mut self, data: &Val) -> Vec<(Guid, Option<Guid>)> {
        let mut pushed = Vec::new();
        if let Some(entries) = data.path(&["variableModeBySetMap", "entries"]) {
            for entry in entries.items() {
                let set_id = entry
                    .get("variableSetID")
                    .and_then(|v| v.as_guid().or_else(|| v.get("guid").and_then(Val::as_guid)));
                let mode_id = entry.get("variableModeID").and_then(Val::as_guid);
                if let (Some(set_id), Some(mode_id)) = (set_id, mode_id)
                    && !self.prototype.modes.contains_key(&set_id)
                {
                    let prev = self.active_modes.insert(set_id, mode_id);
                    pushed.push((set_id, prev));
                }
            }
        }
        pushed
    }

    /// Enters the modes of the layers above a layer drawn on its own: `from` and each of its
    /// ancestors, outermost first so the nearest explicit mode wins, as when the page is drawn.
    fn enter_ancestor_modes(&mut self, from: Option<Guid>) {
        let doc = self.doc;
        let mut chain: Vec<Guid> =
            std::iter::successors(from, |id| doc.node(*id).and_then(|n| n.parent))
                .take(doc.nodes.len())
                .collect();
        chain.reverse();
        for id in chain {
            if let Some(node) = doc.node(id) {
                self.push_modes(&node.data);
            }
        }
    }

    fn pop_modes(&mut self, pushed: Vec<(Guid, Option<Guid>)>) {
        for (set_id, prev) in pushed.into_iter().rev() {
            match prev {
                Some(old) => {
                    self.active_modes.insert(set_id, old);
                }
                None => {
                    self.active_modes.remove(&set_id);
                }
            }
        }
    }

    /// Pushes a filter layer and returns how many layers to pop. Vello's clip paths do not
    /// clip what a filter spreads, so under a clipping frame or a mask the filter layer goes
    /// into a clip layer of the innermost clip, whose result the outer clip paths do clip.
    pub(crate) fn push_filter_layer(&mut self, filter: Filter, reach: f64, world: Affine) -> usize {
        record::push_filter(&mut self.rc, self.clip.as_ref(), world, filter, reach)
    }

    /// Strokes: precomputed outline geometry, or stroke the base shape.
    fn draw_strokes(
        &mut self,
        kind: &str,
        data: &Val,
        (fill_paths, outlines): (&[GeomPath], &[GeomPath]),
        world: Affine,
        (w, h): (f64, f64),
    ) {
        if data
            .get("strokePaints")
            .is_some_and(|p| !p.items().is_empty())
        {
            if data.get("strokeBrushGuid").is_some() {
                // Whole stored outlines are Figma's brush result, drawn as stored; anything else
                // (missing, partial or stale) is the approximation.
                let stored = !outlines.is_empty()
                    && matches!(data.get("strokeGeometry"), Some(Val::Arr(paths)) if paths.len() == outlines.len());
                self.stats.approximated_strokes += usize::from(!stored);
                if kind == "LINE"
                    && outlines.is_empty()
                    && let Some(paths) = stroke::line_brush(self.doc, data)
                {
                    self.paint_paths(data, "strokePaints", &paths, world, w, h);
                    return;
                }
            }
            // Per-side borders are built already aligned, so they skip the clip below.
            let ring = (outlines.is_empty() && is_box_shape(kind))
                .then(|| stroke::sides(kind, data))
                .flatten();
            // Figma stores inside and outside strokes as centred strokes of twice the weight
            // and clips them to the fill shape (inside) or to everything but it (outside).
            let align = data.text("strokeAlign").filter(|a| *a != "CENTER");
            // Some(outside) when the stroke is aligned to the fill shape (see below).
            let aligned = match align {
                // The network is only scanned when an inside/outside stroke needs it.
                Some(a)
                    if ring.is_none()
                        && !fill_paths.is_empty()
                        && (is_box_shape(kind)
                            || kind == "TEXT"
                            // Only drawn from its stored result: a closed fill shape.
                            || kind == "BOOLEAN_OPERATION"
                            // Any fill region of the network, open paths included (none if no region).
                            || kind == "VECTOR") =>
                {
                    Some(a == "OUTSIDE")
                }
                _ => None,
            };
            // shortcut: nodes with no fill region (open paths, lines, other vector-like kinds)
            // draw stored inside/outside strokes unclipped (counted); clip them when a case needs it.
            if align.is_some() && aligned.is_none() && ring.is_none() {
                self.stats.approximated_strokes += 1;
            }
            if let Some(outside) = aligned {
                self.rc.set_transform(world);
                if outside {
                    // Isolated layer: the fills erase the band at the end (see below). An
                    // EvenOdd clip would show it inside overlapping contours.
                    self.rc.push_opacity_layer(1.0);
                } else {
                    let (clip, rule) = inside_clip(fill_paths);
                    self.rc.set_fill_rule(rule);
                    self.rc.push_clip_layer(&clip);
                }
            }
            if !outlines.is_empty() {
                self.paint_paths(data, "strokePaints", outlines, world, w, h);
            } else if let Some(ring) = ring {
                self.paint_paths(data, "strokePaints", &[ring], world, w, h);
            } else if let (Some(weight), Some(shape)) = (
                data.num("strokeWeight"),
                geom::stroke_shape(kind, data).or_else(|| {
                    (kind == "VECTOR")
                        .then(|| network::stroke_path(data, &self.doc.blobs))
                        .flatten()
                }),
            ) && weight > 0.0
            {
                let width = f64::from(weight) * if aligned.is_some() { 2.0 } else { 1.0 };
                let (outline, mut approximated) = stroke::outline(data, &shape, width);
                // Markers are sized from the weight itself, not the doubled aligned width.
                let ends = if kind == "VECTOR" {
                    network::open_ends(data, &self.doc.blobs)
                } else {
                    stroke::open_ends(&shape)
                };
                let (markers, marked) = stroke::markers(data, &ends, f64::from(weight));
                approximated |= marked;
                self.stats.approximated_strokes += usize::from(approximated);
                let parts: Vec<GeomPath> = std::iter::once(outline)
                    .chain(markers)
                    .map(GeomPath::plain)
                    .collect();
                self.paint_paths(data, "strokePaints", &parts, world, w, h);
            }
            if aligned == Some(true) {
                // Each fill erases the stroke under it (DestOut), so the band is kept only
                // outside the union of the fills, whatever their winding.
                // DestOut erases by the source alpha, so the paint must be opaque.
                self.rc
                    .set_paint(vello_cpu::PaintType::Solid(AlphaColor::BLACK));
                self.rc
                    .set_blend_mode(BlendMode::new(Mix::Normal, Compose::DestOut));
                for g in fill_paths {
                    self.rc.set_fill_rule(g.rule);
                    self.rc.fill_path(&g.path);
                }
                self.rc.set_blend_mode(BlendMode::default());
            }
            if aligned.is_some() {
                self.rc.pop_layer();
            }
        }
    }

    fn text_paths(&mut self, data: &Val, stale_glyphs: bool) -> text::TextPaths {
        if !stale_glyphs {
            let stored = text::stored(data, &self.doc.blobs, self.variables.tokens());
            if !stored.glyphs.is_empty() || text::visible_glyphs(data).iter().any(text::is_emoji) {
                self.stats.text_stored_glyphs += 1;
                return stored;
            }
        }
        if text::characters(data).trim().is_empty() {
            return text::TextPaths::default();
        }
        if let Some(paths) = self
            .fonts
            .as_mut()
            .and_then(|f| f.layout(data, self.variables.tokens()))
            && !paths.glyphs.is_empty()
        {
            self.stats.text_system_fonts += 1;
            self.stats.text_truncation_ignored += usize::from(paths.truncation_ignored);
            return paths;
        }
        self.stats.text_missing += 1;
        text::TextPaths::default()
    }

    /// Paints `paths` with the node's `key` paints. Paths with a vector style id use the paints
    /// from `vectorData.styleOverrideTable` instead, when that entry overrides them.
    fn draw_connector(&mut self, node: &Node, world: Affine) {
        let parts = connector::parts(node);
        // Generated labels have fresh glyphs even when their connector has stale text.
        self.stats.unsupported_paints += usize::from(parts.is_empty());
        for (part, parent) in parts {
            let data = Cow::Borrowed(&part.data);
            self.draw_with_data(&part, world * parent, None, Some((data, false, false)));
        }
    }

    /// The colour of a node that draws nothing but one opaque solid fill: no children, effects,
    /// strokes or opacity, and one visible paint. Only such a `LINEAR_BURN` node is drawn by
    /// [`Ctx::burn_paths`]; any other one stays counted.
    fn lone_solid(
        &self,
        node: &Node,
        data: &Val,
        fills: &[GeomPath],
        stroked: bool,
        kind: &str,
    ) -> Option<AlphaColor<Srgb>> {
        let mut visible = data
            .get("fillPaints")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .filter(|p| p.flag("visible") != Some(false));
        let (Some(fill), None) = (visible.next(), visible.next()) else {
            return None;
        };
        let plain = kind != "TEXT"
            && !fills.is_empty()
            && fills.iter().all(|g| g.style == 0)
            && !stroked
            && data.num("opacity").unwrap_or(1.0) >= 1.0
            && data
                .get("effects")
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .all(|e| e.flag("visible") == Some(false))
            && self.overrides.children(self.doc, node).is_empty()
            && fill.text("type").unwrap_or("SOLID") == "SOLID"
            && matches!(
                fill.text("blendMode"),
                None | Some("NORMAL" | "PASS_THROUGH")
            );
        let colour = paint::color(fill.get("color"), fill.num("opacity").unwrap_or(1.0))?;
        (plain && colour.components[3] >= 1.0).then_some(colour)
    }

    /// Draws `LINEAR_BURN` of an opaque `colour` over what is drawn inside `paths`: per channel
    /// `max(0, backdrop + colour - 1)`. Vello has no such mix, so it takes four fills: white
    /// under the backdrop (a transparent backdrop then gives the colour itself), white
    /// Difference inverts the backdrop, Plus adds the inverted colour, and white Difference
    /// inverts back.
    fn burn_paths<P: std::borrow::Borrow<GeomPath>>(
        &mut self,
        paths: &[P],
        colour: AlphaColor<Srgb>,
        world: Affine,
    ) {
        let [red, green, blue, _] = colour.components;
        let white = || PaintType::Solid(AlphaColor::new([1.0, 1.0, 1.0, 1.0]));
        let steps = [
            (BlendMode::new(Mix::Normal, Compose::DestOver), white()),
            (BlendMode::new(Mix::Difference, Compose::SrcOver), white()),
            (
                BlendMode::new(Mix::Normal, Compose::Plus),
                PaintType::Solid(AlphaColor::new([1.0 - red, 1.0 - green, 1.0 - blue, 1.0])),
            ),
            (BlendMode::new(Mix::Difference, Compose::SrcOver), white()),
        ];
        self.rc.set_transform(world);
        for (mode, source) in steps {
            self.rc.set_blend_mode(mode);
            self.rc.set_paint(source);
            for path in paths {
                let path = path.borrow();
                self.rc.set_fill_rule(path.rule);
                self.rc.fill_path(&path.path);
            }
        }
        self.rc.set_blend_mode(BlendMode::default());
    }

    fn paint_paths(
        &mut self,
        data: &Val,
        key: &str,
        paths: &[GeomPath],
        world: Affine,
        w: f64,
        h: f64,
    ) {
        if paths.is_empty() {
            return;
        }
        let styles = data
            .path(&["vectorData", "styleOverrideTable"])
            .map(Val::items)
            .unwrap_or_default();
        static NONE: Val = Val::Arr(Vec::new());
        let paints_for = |style: u32| -> &Val {
            if style != 0
                && let Some(entry) = styles
                    .iter()
                    .find(|e| e.get("styleID").and_then(Val::as_u32) == Some(style))
                && let Some(p) = entry.get(key)
            {
                return p;
            }
            data.get(key).unwrap_or(&NONE)
        };
        // Group consecutive paths that share a paint list, keeping draw order.
        let mut start = 0;
        while start < paths.len() {
            let paints = paints_for(paths[start].style);
            let mut end = start + 1;
            while end < paths.len() && std::ptr::eq(paints_for(paths[end].style), paints) {
                end += 1;
            }
            self.paint_group(paints, &paths[start..end], false, world, w, h);
            start = end;
        }
    }

    /// Paints decorated text glyphs and decoration bars, resolving non-empty
    /// `textDecorationFillPaints` (where an explicit empty run `[]` inherits the run/node fill
    /// rather than node-level `textDecorationFillPaints`) and per-run `textData.styleOverrideTable`
    /// fills. Glyphs and decorations that share one paint list are grouped so translucent solid
    /// fills composite once across glyph/bar overlaps instead of darkening at crossings.
    fn paint_text_paths(
        &mut self,
        data: &Val,
        glyphs: &[GeomPath],
        decorations: &[GeomPath],
        world: Affine,
        w: f64,
        h: f64,
    ) {
        if glyphs.is_empty() && decorations.is_empty() {
            return;
        }
        let styles = data
            .path(&["textData", "styleOverrideTable"])
            .map(Val::items)
            .unwrap_or_default();
        static NONE: Val = Val::Arr(Vec::new());
        let paints_for = |style: u32, decoration: bool| -> &Val {
            let entry = (style != 0)
                .then(|| {
                    styles
                        .iter()
                        .find(|e| e.get("styleID").and_then(Val::as_u32) == Some(style))
                })
                .flatten();
            if decoration {
                match entry.and_then(|e| e.get("textDecorationFillPaints")) {
                    Some(p) if !p.items().is_empty() => return p,
                    // Explicit `[]` resets the run to inherit its fill paint, not node decoration paint.
                    Some(_) => {}
                    None => {
                        if let Some(p) = data
                            .get("textDecorationFillPaints")
                            .filter(|p| !p.items().is_empty())
                        {
                            return p;
                        }
                    }
                }
            }
            if let Some(p) = entry.and_then(|e| e.get("fillPaints")) {
                return p;
            }
            data.get("fillPaints").unwrap_or(&NONE)
        };
        // Group paths by shared paint list in first-seen order (glyphs before decorations within
        // each group, and distinct decoration paints after glyphs).
        let mut groups: Vec<(&Val, Vec<&GeomPath>, bool, bool)> = Vec::new();
        for (paths, is_dec) in [(glyphs, false), (decorations, true)] {
            for g in paths {
                let paints = paints_for(g.style, is_dec);
                if let Some(group) = groups
                    .iter_mut()
                    .find(|(p, _, _, _)| std::ptr::eq(*p, paints))
                {
                    group.1.push(g);
                    group.2 |= !is_dec;
                    group.3 |= is_dec;
                } else {
                    groups.push((paints, vec![g], !is_dec, is_dec));
                }
            }
        }
        for (paints, group, has_glyph, has_dec) in groups {
            self.paint_group(paints, &group, has_glyph && has_dec, world, w, h);
        }
    }

    fn paint_group<P: std::borrow::Borrow<GeomPath>>(
        &mut self,
        paints: &Val,
        paths: &[P],
        isolate_translucent_solid: bool,
        world: Affine,
        w: f64,
        h: f64,
    ) {
        for p in paints.items() {
            let resolved = if p.text("type") == Some("PATTERN") {
                self.pattern_paint(p, w, h, world)
            } else {
                let mut img = paint::ImageCtx {
                    images: self.images,
                    wanted: &mut self.wanted,
                    screen: paint::linear_scale(world),
                    full: self.rc.full_images(),
                    shaders: self.shaders.as_deref(),
                    time_ms: self.playhead.as_ref().map_or(0.0, |p| p.time_us / 1e3),
                };
                paint::resolve(p, w, h, self.doc, &mut img, &mut self.stats)
            };
            let Some(resolved) = resolved else {
                continue;
            };
            if let PaintType::Solid(c) = resolved.paint
                && c.components[3] <= 0.0
            {
                continue;
            }
            if let PaintType::Solid(c) = resolved.paint
                && c.components[3] >= 1.0
                && paint::is_linear_burn(p.text("blendMode"))
            {
                self.burn_paths(paths, c, world);
                continue;
            }
            let mode = paint::blend_mode(p.text("blendMode"));
            self.stats.approximated_blends += usize::from(mode.is_none());
            let blend = mode.filter(|m| *m != BlendMode::default());
            if let Some(hash) = &resolved.source
                && let PaintType::Image(image) = &resolved.paint
                && let ImageSource::Pixmap(pixmap) = &image.image
            {
                self.rc.image_source(pixmap, hash);
            }
            self.rc.set_transform(world);
            if let Some(mode) = blend {
                self.rc.set_blend_mode(mode);
            }
            if let Some(clip) = resolved.clip {
                self.rc.push_clip_path(&clip.to_path(0.1));
            }
            let isolated = if isolate_translucent_solid
                && blend.is_none()
                && let PaintType::Solid(c) = resolved.paint
                && c.components[3] < 1.0
            {
                let [r, g, b, a] = c.components;
                self.rc.push_opacity_layer(a);
                self.rc
                    .set_paint(PaintType::Solid(AlphaColor::new([r, g, b, 1.0])));
                true
            } else {
                self.rc.set_paint(resolved.paint);
                false
            };
            self.rc.set_paint_transform(resolved.transform);
            for g in paths {
                let g = g.borrow();
                self.rc.set_fill_rule(g.rule);
                self.rc.fill_path(&g.path);
            }
            if isolated {
                self.rc.pop_layer();
            }
            if blend.is_some() {
                self.rc.set_blend_mode(BlendMode::default());
            }
            self.rc.set_paint_transform(Affine::IDENTITY);
            if resolved.clip.is_some() {
                self.rc.pop_clip();
            }
        }
    }

    /// A layer with shader effects (`CUSTOM` effects a host can run): drawn without them into
    /// a pixmap over its box, run through them in order, and drawn in its place. `false`
    /// leaves the layer to the normal path (which counts the effects as skipped).
    // shortcut: the input is the layer's own box, so content outside it (children past an
    // unclipped frame, shadows) is cut; widen to the render bounds when a file needs it.
    fn draw_shader_effects(
        &mut self,
        node: &Node,
        data: &Val,
        world: Affine,
        path: Option<&[Guid]>,
        (stale, ink): (bool, bool),
    ) -> bool {
        let Some(host) = self.shaders.clone() else {
            return false;
        };
        let effects = data.get("effects").map(Val::items).unwrap_or_default();
        let custom: Vec<&Val> = effects
            .iter()
            .filter(|e| e.text("type") == Some("CUSTOM") && e.flag("visible") != Some(false))
            .collect();
        if custom.is_empty() || !custom.iter().all(|e| host.has_effect(self.doc, e)) {
            return false;
        }
        let (w, h) = size(data);
        let (pw, ph) = shader::pixel_size(w, h);
        let to_pixels =
            Affine::scale_non_uniform(f64::from(pw) / w.max(1e-6), f64::from(ph) / h.max(1e-6));
        // The layer without its shader effects, drawn with its box on the pixmap.
        let mut without = data.clone();
        if let Val::Obj(fields) = &mut without {
            let rest: Vec<Val> = effects
                .iter()
                .filter(|e| e.text("type") != Some("CUSTOM"))
                .cloned()
                .collect();
            fields.insert("effects", Val::Arr(rest));
        }
        let parent = to_pixels * affine(data.get("transform")).inverse();
        let mut canvas = RenderContext::new_with(pw, ph, RenderSettings::default());
        let screen = Rect::new(0.0, 0.0, f64::from(pw), f64::from(ph));
        self.offscreen(&mut canvas, screen, |ctx| {
            ctx.draw_with_data(node, parent, path, Some((Cow::Owned(without), stale, ink)));
        });
        canvas.flush();
        let mut input = Pixmap::new(pw, ph);
        canvas.render(&mut input, &mut Resources::new());
        let time_ms = self.playhead.as_ref().map_or(0.0, |p| p.time_us / 1e3);
        let mut out = Arc::new(input);
        for effect in custom {
            match host.effect(self.doc, effect, &out, time_ms) {
                shader::Shaded::Drawn(next) => out = next,
                // Drawn without it until it arrives.
                shader::Shaded::Pending => self.stats.images_loading += 1,
                shader::Shaded::Unavailable => self.stats.skipped_effects += 1,
            }
        }
        self.rc.set_transform(world);
        self.rc.set_paint(PaintType::Image(vello_cpu::Image {
            image: ImageSource::Pixmap(out),
            sampler: vello_cpu::peniko::ImageSampler {
                x_extend: vello_cpu::peniko::Extend::Pad,
                y_extend: vello_cpu::peniko::Extend::Pad,
                quality: vello_cpu::peniko::ImageQuality::Medium,
                alpha: 1.0,
            },
        }));
        self.rc.set_paint_transform(to_pixels.inverse());
        self.rc.fill_path(&Rect::new(0.0, 0.0, w, h).to_path(0.1));
        self.rc.set_paint_transform(Affine::IDENTITY);
        true
    }

    /// Runs `draw` as this walk on another canvas (output area `screen`): overrides, stats,
    /// image requests and the work budget carry over and come back.
    fn offscreen(&mut self, rc: &mut dyn Canvas, screen: Rect, draw: impl FnOnce(&mut Ctx<'_>)) {
        let overrides = std::mem::replace(
            &mut self.overrides,
            Overrides::new(self.definitions.clone()),
        );
        let mut sub = Ctx {
            doc: self.doc,
            rc: record::Drawing::new(rc),
            stats: std::mem::take(&mut self.stats),
            images: self.images,
            wanted: std::mem::take(&mut self.wanted),
            fonts: self.fonts.as_deref_mut(),
            emoji_source: &mut *self.emoji_source,
            overrides,
            variables: self.variables.clone(),
            definitions: self.definitions.clone(),
            inspection_work: &mut *self.inspection_work,
            work_left: self.work_left,
            depth: self.depth,
            patterns: std::mem::take(&mut self.patterns),
            exhausted: self.exhausted,
            screen,
            inherited_reach: 0.0,
            // Another canvas: the outer clip is applied when its output is drawn.
            clip: None,
            playhead: self.playhead.clone(),
            shaders: self.shaders.clone(),
            delays: std::mem::take(&mut self.delays),
            // The prototype's state draws inside an offscreen group as outside it.
            inspect: self.inspect,
            outer: self.outer,
            found: Vec::new(),
            prototype: self.prototype.clone(),
            next_remap: self.next_remap.take(),
            remaps: std::mem::take(&mut self.remaps),
            child_scroll: self.child_scroll.take(),
            scrollers: Vec::new(),
            child_filter: self.child_filter.take(),
            scroll_depth: self.scroll_depth,
            variants: std::collections::HashMap::new(),
            clips: Vec::new(),
            active_modes: self.active_modes.clone(),
        };
        draw(&mut sub);
        self.overrides = sub.overrides;
        self.patterns = sub.patterns;
        self.stats = sub.stats;
        self.wanted = sub.wanted;
        self.work_left = sub.work_left;
        self.exhausted = sub.exhausted;
        self.delays = sub.delays;
        self.remaps = sub.remaps;
    }

    /// Draws children, turning mask layers into clips for the siblings above them.
    fn draw_children(&mut self, node: &Node, data: &Val, world: Affine, path: Option<&[Guid]>) {
        let mut mask_layers = 0;
        let scroll = self.child_scroll.take();
        let filter = self.child_filter.take();
        let outer_clip = self.clip.clone();
        for id in children_topmost_first(self.overrides.children(self.doc, node), data).rev() {
            if self.exhausted || !self.charge_work() {
                break;
            }
            let Some(child) = self.doc.node(id) else {
                continue;
            };
            if node.kind == "CANVAS"
                && child.kind == "FRAME"
                && child.data.flag("isSlotContent") == Some(true)
            {
                continue;
            }
            let (child_path, (child_data, stale_glyphs, approximate_ink)) =
                self.child_patch(node, data, child, path);
            if filter
                .as_ref()
                .is_some_and(|f| !f.keeps(child.id, &child_data))
            {
                continue;
            }
            let world = match scroll {
                Some(offset) => world * prototype::scrolled(&child_data, offset),
                None => world,
            };
            if child_data.flag("mask") == Some(true) && visible(&child_data) {
                if self.inspect.is_some() {
                    continue;
                }
                if !self.charge_work() {
                    break;
                }
                let tf = world * affine(child_data.get("transform"));
                let fill_scale = self.geometry_scale(child_path.as_deref(), "fillGeometry");
                let mut shapes = geometry_scaled(
                    &child_data,
                    "fillGeometry",
                    &self.doc.blobs,
                    &mut self.stats.unsupported_paints,
                    fill_scale,
                );
                let boolean = child.kind == "BOOLEAN_OPERATION";
                let stored_boolean = boolean
                    && matches!(child_data.get("fillGeometry"), Some(Val::Arr(paths))
                        if paths.len() == shapes.len());
                // Missing or partly decoded: the clip is what decoded, or none at all.
                self.stats.approximated_booleans += usize::from(boolean && !stored_boolean);
                if shapes.is_empty() && !stored_boolean {
                    shapes.extend(base_shape(&child.kind, &child_data).map(GeomPath::plain));
                }
                let mut combined = BezPath::new();
                for g in shapes {
                    combined.extend(g.path);
                }
                if stored_boolean || !combined.elements().is_empty() {
                    self.stats.masks += 1;
                    self.stats.approximated_instance_ink += usize::from(approximate_ink);
                    self.rc.set_transform(tf);
                    self.rc.push_clip_path(&combined);
                    self.rc.set_transform(world);
                    self.clip = Some((combined, tf));
                    mask_layers += 1;
                }
                continue;
            }
            self.draw_with_data(
                child,
                world,
                child_path.as_deref(),
                Some((child_data, stale_glyphs, approximate_ink)),
            );
        }
        for _ in 0..mask_layers {
            self.rc.pop_clip();
        }
        self.clip = outer_clip;
    }

    fn charge_work(&mut self) -> bool {
        // A recording over its size limit is thrown away: stop walking, count nothing.
        if self.rc.full() {
            return false;
        }
        if self.exhausted || self.work_left == 0 {
            self.exhausted = true;
            self.stats.budget_exhausted += 1;
            false
        } else {
            self.work_left -= 1;
            true
        }
    }
    /// Draws an instance's component; `id` is the instance (it names paths inside it when it
    /// is a document node, `path` `None`).
    fn draw_instance(&mut self, id: Guid, data: &Val, world: Affine, path: Option<&[Guid]>) {
        self.stats.instances += 1;
        let Some(symbol) = resolve::symbol_id(data).and_then(|id| self.doc.node(id)) else {
            self.stats.missing_symbols += 1;
            return;
        };
        if !self.overrides.can_enter(symbol.id) {
            self.stats.depth_skipped += 1;
            return;
        }
        if !self.charge_work() {
            return;
        }
        let base: Vec<Guid> = path.map(<[Guid]>::to_vec).unwrap_or_default();
        let outer = self.outer;
        if path.is_none() {
            self.outer = Some(id);
        }
        let delay = self
            .playhead
            .as_ref()
            .map_or(0.0, |p| p.motion.instance_delay(data));
        self.delays.push(delay);
        self.overrides.enter(symbol, data, &base);
        self.child_scroll = self.scroll_of(id, path, data);
        let remap = self.next_remap.take().filter(|(of, _)| *of == id);
        if let Some((_, map)) = &remap {
            self.remaps.push((self.overrides.depth(), map.clone()));
        }
        self.draw_children(symbol, &symbol.data, world, Some(&base));
        if remap.is_some() {
            self.remaps.pop();
        }
        self.overrides.leave();
        self.outer = outer;
        self.delays.pop();
    }
}
