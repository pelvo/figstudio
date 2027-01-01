//! Drop and inner shadows drawn from the node's fill shape, and noise and texture drawn as a
//! seeded speck pattern over the fill.
//!
//! Figma composites every drop shadow behind the node in list order, and an inner shadow is
//! the blurred, offset outside of the shape clipped to the shape and drawn over the fills.

use std::borrow::Cow;
use std::sync::Arc;

use figstudio_fig::{Guid, Node, Val};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::filter_effects::{EdgeMode, Filter, FilterPrimitive};
use vello_cpu::kurbo::{Affine, BezPath, Rect, Shape, Stroke, StrokeOpts};
use vello_cpu::peniko::{BlendMode, Extend, Fill, ImageAlphaType, ImageQuality, ImageSampler};
use vello_cpu::{
    Image, ImageSource, PaintType, PixelMetadata, Pixmap, RenderContext, RenderSettings, Resources,
};

use crate::geom::GeomPath;
use crate::record::Canvas;
use crate::{Ctx, affine, effect_reach, morphology, paint, shader};

/// Whether the node's own fill shape can stand in for the node when casting shadows.
pub(crate) fn casts_shadow(data: &Val, fill_paths: &[GeomPath]) -> bool {
    !fill_paths.is_empty()
        && data
            .get("fillPaints")
            .is_some_and(|p| p.items().iter().any(paint_has_alpha))
}

pub(crate) fn paint_has_alpha(p: &Val) -> bool {
    p.flag("visible") != Some(false)
        && p.num("opacity").unwrap_or(1.0) > 0.0
        && (p.text("type") != Some("SOLID")
            || p.get("color").and_then(|c| c.num("a")).unwrap_or(1.0) > 0.0)
}

/// Whether a `TEXT` node paints runs or decorations with paint overrides beyond
/// the node's own `fillPaints` (making a single-alpha fill silhouette approximate).
pub(crate) fn has_text_paint_overrides(data: &Val, has_decorations: bool) -> bool {
    (has_decorations
        && data
            .get("textDecorationFillPaints")
            .is_some_and(|p| p.items().iter().any(paint_has_alpha)))
        || data
            .path(&["textData", "styleOverrideTable"])
            .is_some_and(|table| {
                table.items().iter().any(|entry| {
                    entry.get("fillPaints").is_some()
                        || (has_decorations
                            && entry
                                .get("textDecorationFillPaints")
                                .is_some_and(|p| p.items().iter().any(paint_has_alpha)))
                })
            })
}

/// Opaque geometry does not model paint alpha, style overrides, strokes or children.
pub(crate) fn approximate_silhouette(data: &Val, has_children: bool) -> bool {
    has_children
        || data
            .get("strokePaints")
            .is_some_and(|p| p.items().iter().any(paint_has_alpha))
        || data
            .path(&["vectorData", "styleOverrideTable"])
            .is_some_and(|p| !p.items().is_empty())
        || data.get("fillPaints").is_some_and(|p| {
            p.items().iter().any(|p| {
                paint_has_alpha(p)
                    && (p.text("type") != Some("SOLID")
                        || p.num("opacity").unwrap_or(1.0) < 1.0
                        || p.get("color").and_then(|c| c.num("a")).unwrap_or(1.0) < 1.0)
            })
        })
}

/// Whether a filter over the whole drawn layer (fills, strokes, children) casts the node's only
/// drop shadow exactly. Several shadows would each see the others' alpha, a spread is not a
/// filter primitive, the opacity layer sits inside the filter so it would not fade the shadow,
/// and a blur after the shadow would find the shadow's filter layer already open.
pub(crate) fn casts_from_layer(data: &Val, opacity: f32) -> bool {
    let effects = data.get("effects").map(Val::items).unwrap_or_default();
    let visible = || effects.iter().filter(|e| e.flag("visible") != Some(false));
    let mut drops = visible().filter(|e| e.text("type") == Some("DROP_SHADOW"));
    let blurred =
        visible().any(|e| matches!(e.text("type"), Some("FOREGROUND_BLUR" | "LAYER_BLUR")));
    opacity >= 1.0
        && !blurred
        && matches!((drops.next(), drops.next()), (Some(e), None) if e.num("spread").unwrap_or(0.0) == 0.0)
}

/// Whether a drop shadow with spread is cast from the node's whole alpha silhouette: drawn alone
/// offscreen, dilated or eroded, then blurred and tinted (`Ctx::draw_spread_shadow`). A positive
/// spread on a plain fill keeps the fill outline, which it already draws exactly.
pub(crate) fn spreads_silhouette(
    data: &Val,
    effect: &Val,
    casting: bool,
    silhouette: bool,
) -> bool {
    let spread = f64::from(effect.num("spread").unwrap_or(0.0));
    let effects = data.get("effects").map(Val::items).unwrap_or_default();
    let visible = || effects.iter().filter(|e| e.flag("visible") != Some(false));
    let drops = visible()
        .filter(|e| e.text("type") == Some("DROP_SHADOW"))
        .count();
    let blurred =
        visible().any(|e| matches!(e.text("type"), Some("FOREGROUND_BLUR" | "LAYER_BLUR")));
    spread.is_finite()
        && spread != 0.0
        && (spread < 0.0 || !casting || silhouette)
        && drops == 1
        && !blurred
        && f64::from(data.num("opacity").unwrap_or(1.0)) >= 1.0
        && data.text("blendMode").is_none_or(|m| m == "NORMAL")
        && effect.text("blendMode").is_none_or(|m| m == "NORMAL")
}

/// Where a spread shadow's offscreen layer sits: `region` in node-local units, drawn on
/// `width`x`height` pixels through `to_pixels`.
pub(crate) struct SpreadGrid {
    region: Rect,
    to_pixels: Affine,
    world: Affine,
    width: u16,
    height: u16,
}

/// The grid for a spread shadow: the node's box grown by the effect's reach, so the spread, blur
/// and offset fit. `None` when the grid would exceed the shader's pixel cap.
pub(crate) fn spread_grid(effect: &Val, (w, h): (f64, f64), world: Affine) -> Option<SpreadGrid> {
    let margin = effect_reach(effect) + 1.0;
    let region = Rect::new(-margin, -margin, w + margin, h + margin);
    let [a, b, c, d, _, _] = world.as_coeffs();
    let width = (region.width() * a.hypot(b)).ceil();
    let height = (region.height() * c.hypot(d)).ceil();
    let fits = |side: f64| (1.0..=shader::MAX_SIDE).contains(&side);
    if !(fits(width) && fits(height)) {
        return None;
    }
    let (width, height) = (width as u16, height as u16);
    let to_pixels = Affine::scale_non_uniform(
        f64::from(width) / region.width(),
        f64::from(height) / region.height(),
    ) * Affine::translate((-region.x0, -region.y0));
    Some(SpreadGrid {
        region,
        to_pixels,
        world,
        width,
        height,
    })
}

/// Combined path for the approximate inner mask; drop masks draw paths separately.
fn union(fill: &[GeomPath]) -> (BezPath, Fill) {
    let mut path = BezPath::new();
    for g in fill {
        path.extend(g.path.iter());
    }
    (path, fill.first().map_or(Fill::NonZero, |g| g.rule))
}

fn spread_outline(path: &BezPath, spread: f64) -> BezPath {
    let style = Stroke::new(spread * 2.0);
    vello_cpu::kurbo::stroke(path.iter(), &style, &StrokeOpts::default(), 0.1)
}

/// Count an effect once even when several parts of it are approximate.
pub(crate) fn is_approximate(
    effect: &Val,
    fill: &[GeomPath],
    world: Affine,
    silhouette: bool,
    fallback: bool,
) -> bool {
    let [a, b, c, d, _, _] = world.as_coeffs();
    let x = a.hypot(b);
    let y = c.hypot(d);
    let anisotropic = (x - y).abs() > 1e-6 * x.max(y) || (a * c + b * d).abs() > 1e-6 * x * y;
    let compound_inner = effect.text("type") == Some("INNER_SHADOW")
        && (fill.len() > 1
            || fill.iter().any(|g| {
                g.rule == Fill::NonZero
                    && g.path
                        .elements()
                        .iter()
                        .filter(|e| matches!(e, vello_cpu::kurbo::PathEl::MoveTo(_)))
                        .count()
                        > 1
            }));
    silhouette
        || compound_inner
        || effect.text("blendMode").is_some_and(|m| {
            m != "NORMAL"
                && (fallback || m == "PASS_THROUGH" || paint::blend_mode(Some(m)).is_none())
        })
        || effect.num("spread").unwrap_or(0.0) < 0.0
        || (fallback && effect.num("spread").unwrap_or(0.0) > 0.0)
        || (anisotropic && effect.num("radius").unwrap_or(0.0) > 0.0)
}

/// Edge of a noise tile in specks; the tile repeats every `NOISE_TILE` `noiseSize` cells.
const NOISE_TILE: u16 = 32;

/// A 32-bit hash of the seed and a texel, so a seed always gives the same tile.
fn cell_hash(seed: u32, x: u32, y: u32) -> u32 {
    let mut h = seed ^ x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^ (h >> 16)
}

/// One axis of `noiseSize` in local units; a missing or non-positive size counts as 1.
fn cell_size(effect: &Val, axis: &str) -> f64 {
    let size = effect
        .get("noiseSize")
        .and_then(|s| s.num(axis))
        .map_or(1.0, f64::from);
    if size.is_finite() && size > 0.0 {
        size
    } else {
        1.0
    }
}

/// The seeded speck tile of a `NOISE` or `GRAIN` effect: each texel is a speck with the
/// chance `density` (missing means 1), coloured by `noiseType` from `color` and
/// `secondaryColor`. Missing `noiseType` (`GRAIN`) is `MONOTONE`.
fn speck_tile(effect: &Val) -> Pixmap {
    let seed = effect.num("seed").unwrap_or(0.0) as u32;
    let density = effect.num("density").unwrap_or(1.0).clamp(0.0, 1.0);
    let opacity = effect.num("opacity").unwrap_or(1.0).clamp(0.0, 1.0);
    let colour = |field: &str, default: [f32; 4]| {
        paint::color(effect.get(field), 1.0).map_or(default, |c| c.components)
    };
    let first = colour("color", [0.0, 0.0, 0.0, 0.25]);
    let second = colour("secondaryColor", [1.0, 1.0, 1.0, 0.25]);
    let edge = u32::from(NOISE_TILE);
    let mut data = vec![0u8; (edge * edge * 4) as usize];
    for y in 0..edge {
        for x in 0..edge {
            let h = cell_hash(seed, x, y);
            if (h & 0xffff) as f32 / 65_536.0 >= density {
                continue;
            }
            let pick = (h >> 16) as f32 / 65_536.0;
            let c = match effect.text("noiseType") {
                Some("MULTITONE") => {
                    std::array::from_fn(|k| first[k] + (second[k] - first[k]) * pick)
                }
                Some("DUOTONE") if pick >= 0.5 => second,
                _ => first,
            };
            let texel = [c[0], c[1], c[2], c[3] * opacity]
                .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            let i = ((y * edge + x) * 4) as usize;
            data[i..i + 4].copy_from_slice(&texel);
        }
    }
    let meta = PixelMetadata {
        may_have_transparency: true,
        alpha_type: ImageAlphaType::Alpha,
    };
    Pixmap::from_parts(data, NOISE_TILE, NOISE_TILE, meta)
}

struct Shadow {
    dx: f32,
    dy: f32,
    sigma: f32,
    color: AlphaColor<Srgb>,
    spread: f64,
}

impl Ctx<'_> {
    /// Charge every shadow attempt and bound Vello's retained filter pixmaps per node.
    pub(crate) fn admit_effect(&mut self, effect: &Val, shadows: &mut usize) -> bool {
        if !matches!(effect.text("type"), Some("DROP_SHADOW" | "INNER_SHADOW")) {
            return true;
        }
        let charged = self.charge_work();
        if !charged || *shadows >= 8 {
            self.stats.skipped_effects += 1;
            return false;
        }
        *shadows += 1;
        true
    }

    /// Reads the supported shadow parameters; the caller counts approximations.
    fn shadow(&self, effect: &Val) -> Shadow {
        let offset = effect.get("offset");
        let spread = f64::from(effect.num("spread").unwrap_or(0.0));
        Shadow {
            dx: offset.and_then(|o| o.num("x")).unwrap_or(0.0),
            dy: offset.and_then(|o| o.num("y")).unwrap_or(0.0),
            sigma: effect.num("radius").unwrap_or(0.0).max(0.0) / 2.0,
            color: paint::color(effect.get("color"), 1.0)
                .unwrap_or(AlphaColor::new([0.0, 0.0, 0.0, 0.25])),
            spread: spread.max(0.0),
        }
    }

    pub(crate) fn shadow_only_filter(&self, effect: &Val) -> Filter {
        Self::shadow_filter(&self.shadow(effect))
    }

    fn shadow_filter(s: &Shadow) -> Filter {
        Filter::from_primitive(FilterPrimitive::DropShadowOnly {
            dx: s.dx,
            dy: s.dy,
            std_deviation: s.sigma,
            color: s.color,
            edge_mode: EdgeMode::None,
        })
    }

    /// Returns how many layers to pop.
    fn push_shadow_layer(&mut self, s: &Shadow, effect: &Val, world: Affine) -> usize {
        let layers = self.push_filter_layer(Self::shadow_filter(s), effect_reach(effect), world);
        self.rc.set_paint(PaintType::Solid(AlphaColor::BLACK));
        layers
    }

    pub(crate) fn fallback_shadow(&mut self, effect: &Val) -> FilterPrimitive {
        let s = self.shadow(effect);
        FilterPrimitive::DropShadow {
            dx: s.dx,
            dy: s.dy,
            std_deviation: s.sigma,
            color: s.color,
            edge_mode: EdgeMode::None,
        }
    }

    // Blend the filtered result with the backdrop outside any shadow mask or inner clip.
    fn push_effect_blend(&mut self, effect: &Val, world: Affine) -> usize {
        if let Some(mode) =
            paint::blend_mode(effect.text("blendMode")).filter(|m| *m != BlendMode::default())
        {
            self.rc.set_transform(world);
            self.rc.push_blend_layer(mode);
            1
        } else {
            0
        }
    }

    pub(crate) fn draw_drop_shadow(&mut self, effect: &Val, fill: &[GeomPath], world: Affine) {
        let s = self.shadow(effect);
        self.stats.shadows += 1;
        let blend = self.push_effect_blend(effect, world);
        let layers = blend + self.push_shadow_layer(&s, effect, world);
        for g in fill {
            self.rc.set_fill_rule(g.rule);
            self.rc.fill_path(&g.path);
            if s.spread > 0.0 {
                self.rc.set_fill_rule(Fill::NonZero);
                self.rc.fill_path(&spread_outline(&g.path, s.spread));
            }
        }
        for _ in 0..layers {
            self.rc.pop_layer();
        }
    }

    pub(crate) fn draw_inner_shadow(&mut self, effect: &Val, fill: &[GeomPath], world: Affine) {
        let s = self.shadow(effect);
        self.stats.inner_shadows += 1;
        let blend = self.push_effect_blend(effect, world);
        // shortcut: compound nonzero complements and multi-path clips are approximate
        // (counted by the caller); use a boolean mask compositor when exactness is needed.
        let (path, rule) = union(fill);
        self.rc.set_transform(world);
        self.rc.set_fill_rule(rule);
        self.rc.push_clip_layer(&path);
        let layers = self.push_shadow_layer(&s, effect, world);
        // The outside of the shape, reaching past anything the blur can carry inwards.
        let margin = effect_reach(effect) + 1.0;
        let mut outside = path.clone();
        outside.extend(
            path.bounding_box()
                .inflate(margin, margin)
                .path_elements(0.1),
        );
        self.rc.set_fill_rule(if rule == Fill::NonZero {
            Fill::EvenOdd
        } else {
            rule
        });
        self.rc.fill_path(&outside);
        if s.spread > 0.0 {
            self.rc.set_fill_rule(Fill::NonZero);
            self.rc.fill_path(&spread_outline(&path, s.spread));
        }
        for _ in 0..=layers + blend {
            self.rc.pop_layer();
        }
    }

    /// Draws a drop shadow with spread from the node's alpha silhouette: the node is drawn alone
    /// offscreen, its alpha is dilated or eroded by the spread, then it is blurred and tinted as a
    /// drop shadow. Returns whether content reached the grid's edge (the shadow is then cut).
    // shortcut: content past the grid (children overflowing an unclipped frame) is cut from the
    // shadow, and counted when it happens. Upgrade: grow the grid to the layer's real bounds.
    // Kept out of line: its locals would otherwise widen every frame of the recursive node walk.
    #[inline(never)]
    pub(crate) fn draw_spread_shadow(
        &mut self,
        node: &Node,
        data: &Val,
        effect: &Val,
        grid: &SpreadGrid,
        path: Option<&[Guid]>,
        (stale, ink): (bool, bool),
    ) -> bool {
        let mut without = data.clone();
        if let Val::Obj(fields) = &mut without {
            let rest: Vec<Val> = data
                .get("effects")
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .filter(|e| e.text("type") != Some("DROP_SHADOW"))
                .cloned()
                .collect();
            fields.insert("effects", Val::Arr(rest));
        }
        let parent = grid.to_pixels * affine(data.get("transform")).inverse();
        let mut canvas =
            RenderContext::new_with(grid.width, grid.height, RenderSettings::default());
        let screen = Rect::new(0.0, 0.0, f64::from(grid.width), f64::from(grid.height));
        let stats = self.stats.clone();
        self.offscreen(&mut canvas, screen, |ctx| {
            ctx.draw_with_data(node, parent, path, Some((Cow::Owned(without), stale, ink)));
        });
        // The main walk draws and counts the node and its children; this walk does not.
        self.stats = stats;
        canvas.flush();
        let mut layer = Pixmap::new(grid.width, grid.height);
        canvas.render(&mut layer, &mut Resources::new());

        let (width, height) = (usize::from(grid.width), usize::from(grid.height));
        let mut alpha: Vec<u8> = layer
            .data_as_u8_slice()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| px[3])
            .collect();
        let cut = (0..width).any(|x| alpha[x] != 0 || alpha[(height - 1) * width + x] != 0)
            || (0..height).any(|y| alpha[y * width] != 0 || alpha[y * width + width - 1] != 0);
        let spread = f64::from(effect.num("spread").unwrap_or(0.0));
        let px_per_unit_x = f64::from(grid.width) / grid.region.width();
        let px_per_unit_y = f64::from(grid.height) / grid.region.height();
        morphology::spread_alpha(
            &mut alpha,
            width,
            height,
            (spread.abs() * px_per_unit_x).round() as usize,
            (spread.abs() * px_per_unit_y).round() as usize,
            spread > 0.0,
        );
        let mut rgba = vec![0u8; width * height * 4];
        for (px, a) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(alpha) {
            px[3] = a;
        }
        let meta = PixelMetadata {
            may_have_transparency: true,
            alpha_type: ImageAlphaType::Alpha,
        };
        let mask = Pixmap::from_parts(rgba, grid.width, grid.height, meta);

        let s = self.shadow(effect);
        self.stats.shadows += 1;
        let layers = self.push_shadow_layer(&s, effect, grid.world);
        self.rc.set_transform(grid.world);
        self.rc.set_paint(PaintType::Image(Image {
            image: ImageSource::Pixmap(Arc::new(mask)),
            sampler: ImageSampler {
                x_extend: Extend::Pad,
                y_extend: Extend::Pad,
                quality: ImageQuality::Medium,
                alpha: 1.0,
            },
        }));
        self.rc.set_paint_transform(grid.to_pixels.inverse());
        self.rc.fill_path(&grid.region.to_path(0.1));
        self.rc.set_paint_transform(Affine::IDENTITY);
        self.rc.set_paint(PaintType::Solid(AlphaColor::BLACK));
        for _ in 0..layers {
            self.rc.pop_layer();
        }
        cut
    }

    /// Draws a `NOISE` or `GRAIN` effect over the fill, clipped to the fill shape.
    pub(crate) fn draw_noise(&mut self, effect: &Val, fill: &[GeomPath], world: Affine) {
        // shortcut: Figma's noise algorithm is not published, so this is a seeded speck tile with
        // the stored colours, density and cell size. Radius, offset, spread and clip-to-shape are
        // not drawn, and the speck pattern differs from Figma's (counted as approximated).
        self.stats.approximated_effects += 1;
        let blend = self.push_effect_blend(effect, world);
        let (path, rule) = union(fill);
        // One texel is one speck: `noiseSize` is the size of a speck in local units.
        let cell = Affine::scale_non_uniform(cell_size(effect, "x"), cell_size(effect, "y"));
        self.rc.set_transform(world);
        self.rc.set_fill_rule(rule);
        self.rc.push_clip_layer(&path);
        self.rc.set_paint(PaintType::Image(Image {
            image: ImageSource::Pixmap(Arc::new(speck_tile(effect))),
            sampler: ImageSampler {
                x_extend: Extend::Repeat,
                y_extend: Extend::Repeat,
                quality: ImageQuality::Low,
                alpha: 1.0,
            },
        }));
        self.rc.set_paint_transform(cell);
        self.rc.fill_path(&path);
        self.rc.set_paint_transform(Affine::IDENTITY);
        self.rc.set_paint(PaintType::Solid(AlphaColor::BLACK));
        for _ in 0..=blend {
            self.rc.pop_layer();
        }
    }
}
