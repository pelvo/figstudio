//! Render a pattern's source in its own component scope, then repeat one cell of pixels.
use std::sync::Arc;

use figstudio_fig::{Guid, Val, resolve::Overrides};
use vello_cpu::kurbo::{Affine, Rect};
use vello_cpu::peniko::{Extend, ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, PaintType, Pixmap, RenderContext, RenderSettings, Resources};

use crate::{Ctx, geom, paint, shader};

#[derive(Default)]
pub(super) struct PatternState {
    sources: Vec<Guid>,
    pixels: usize,
}

// Figma measures the transparent gap relative to the scaled source on each axis.
fn axis(tile: f64, spacing: f64, align: &str) -> Option<(f64, f64)> {
    if !tile.is_finite() || tile <= 0. || !spacing.is_finite() || spacing < 0. {
        return None;
    }
    let period = tile * (1. + spacing);
    // Center/end anchoring and negative overlap need their own Figma pixel probes.
    let offset: f64 = match align {
        "START" => 0.,
        _ => return None,
    };
    (period.is_finite() && offset.is_finite()).then_some((period, offset))
}

impl Ctx<'_> {
    // Keep tile buffers and source traversal out of the ordinary recursive draw stack.
    #[inline(never)]
    pub(super) fn pattern_paint(
        &mut self,
        p: &Val,
        _w: f64,
        _h: f64,
        world: Affine,
    ) -> Option<paint::ResolvedPaint> {
        let opacity = p.num("opacity").unwrap_or(1.);
        if p.flag("visible") == Some(false) || opacity <= 0. {
            return None;
        }
        let result = self.pattern_cell(p, world, opacity);
        self.stats.unsupported_paints += usize::from(result.is_none());
        result
    }

    fn pattern_cell(
        &mut self,
        p: &Val,
        world: Affine,
        opacity: f32,
    ) -> Option<paint::ResolvedPaint> {
        let src = p.get("sourceNodeId")?.as_guid()?;
        let node = self.doc.node(src)?;
        if self.patterns.sources.contains(&src)
            || self.patterns.sources.len() >= 4
            || p.text("patternTileType").unwrap_or("RECTANGULAR") != "RECTANGULAR"
            || !opacity.is_finite()
            || p.num("rotation").unwrap_or(0.) != 0.
        {
            return None;
        }
        let (sw, sh) = geom::size(&node.data);
        let scale = f64::from(p.num("scale").unwrap_or(1.));
        let gap = |key| {
            f64::from(
                p.get("patternSpacing")
                    .and_then(|s| s.num(key))
                    .or_else(|| p.num("spacing"))
                    .unwrap_or(0.),
            )
        };
        let (period_x, x) = axis(
            sw * scale,
            gap("x"),
            p.text("horizontalAlignment").unwrap_or("START"),
        )?;
        let (period_y, y) = axis(
            sh * scale,
            gap("y"),
            p.text("verticalAlignment").unwrap_or("START"),
        )?;
        let ppu = paint::linear_scale(world);
        let (pw, ph) = ((period_x * ppu).ceil(), (period_y * ppu).ceil());
        if ![pw, ph]
            .iter()
            .all(|v| (1.0..=shader::MAX_SIDE).contains(v))
        {
            return None;
        }
        let (cw, ch) = (pw as u16, ph as u16);
        let pixels = usize::from(cw) * usize::from(ch);
        // Bound retained images across all patterns and nested offscreen draws in this walk.
        if self.patterns.pixels + pixels > 16 * 1024 * 1024 {
            return None;
        }
        let to_cell = Affine::scale_non_uniform(pw * scale / period_x, ph * scale / period_y);
        let parent = to_cell * geom::affine(node.data.get("transform")).inverse();
        if !parent.is_finite() {
            return None;
        }
        // Tiling a source into an offscreen image changes its sampling even at integer sizes.
        self.stats.approximated_paints += 1;
        self.patterns.pixels += pixels;
        self.patterns.sources.push(src);
        let mut canvas = RenderContext::new_with(cw, ch, RenderSettings::default());
        let screen = Rect::new(0., 0., pw, ph);
        let overrides = std::mem::replace(
            &mut self.overrides,
            Overrides::new(self.definitions.clone()),
        );
        let remaps = std::mem::take(&mut self.remaps);
        let delays = std::mem::take(&mut self.delays);
        let next = self.next_remap.take();
        let scroll = self.child_scroll.take();
        let filter = self.child_filter.take();
        self.offscreen(&mut canvas, screen, |ctx| {
            ctx.outer = None;
            ctx.active_modes.clone_from(&ctx.prototype.modes);
            ctx.enter_ancestor_modes(node.parent);
            ctx.draw(node, parent, None);
        });
        self.overrides = overrides;
        self.remaps = remaps;
        self.delays = delays;
        self.next_remap = next;
        self.child_scroll = scroll;
        self.child_filter = filter;
        self.patterns.sources.pop();
        canvas.flush();
        let mut cell = Pixmap::new(cw, ch);
        canvas.render(&mut cell, &mut Resources::new());
        Some(paint::ResolvedPaint {
            paint: PaintType::Image(Image {
                image: ImageSource::Pixmap(Arc::new(cell)),
                sampler: ImageSampler {
                    x_extend: Extend::Repeat,
                    y_extend: Extend::Repeat,
                    quality: ImageQuality::Medium,
                    alpha: opacity,
                },
            }),
            transform: Affine::translate((x, y))
                * Affine::scale_non_uniform(period_x / pw, period_y / ph),
            clip: None,
            source: None,
        })
    }
}
