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

#[derive(Clone, Copy)]
enum Stagger {
    Grid,
    // Odd rows shift across by half a period.
    Rows,
    // Odd columns shift down by half a period.
    Columns,
}

// Measured in Figma on one configuration only: a 122 x 103 rectangle, a 20 x 20 source at scale
// 1 and spacing 0.25 on both axes. The period is the scaled source plus its gap, tile x (1 +
// spacing); the anchor offset is START 0, CENTER (shape - tile) / 2, END shape - tile. CENTER,
// END, hexagonal tiles and other scales or spacings are inferred from that one case.
// Returns the period and the offset of the anchor tile.
fn axis(shape: f64, tile: f64, spacing: f64, align: &str) -> Option<(f64, f64)> {
    if !shape.is_finite() || !tile.is_finite() || tile <= 0. || !spacing.is_finite() || spacing < 0.
    {
        return None;
    }
    let period = tile * (1. + spacing);
    let offset = match align {
        "START" => 0.,
        "CENTER" => (shape - tile) / 2.,
        "END" => shape - tile,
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
        w: f64,
        h: f64,
        world: Affine,
    ) -> Option<paint::ResolvedPaint> {
        let opacity = p.num("opacity").unwrap_or(1.);
        if p.flag("visible") == Some(false) || opacity <= 0. {
            return None;
        }
        let result = self.pattern_cell(p, (w, h), world, opacity);
        self.stats.unsupported_paints += usize::from(result.is_none());
        result
    }

    fn pattern_cell(
        &mut self,
        p: &Val,
        (w, h): (f64, f64),
        world: Affine,
        opacity: f32,
    ) -> Option<paint::ResolvedPaint> {
        let src = p.get("sourceNodeId")?.as_guid()?;
        let node = self.doc.node(src)?;
        let stagger = match p.text("patternTileType").unwrap_or("RECTANGULAR") {
            "RECTANGULAR" => Stagger::Grid,
            "HORIZONTAL_HEXAGONAL" => Stagger::Rows,
            "VERTICAL_HEXAGONAL" => Stagger::Columns,
            _ => return None,
        };
        if self.patterns.sources.contains(&src)
            || self.patterns.sources.len() >= 4
            || !opacity.is_finite()
            || p.num("rotation").unwrap_or(0.) != 0.
        {
            return None;
        }
        // Hexagonal placement is confirmed only with START alignment; other combinations are counted.
        let start = p.text("horizontalAlignment").unwrap_or("START") == "START"
            && p.text("verticalAlignment").unwrap_or("START") == "START";
        if !matches!(stagger, Stagger::Grid) && !start {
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
            w,
            sw * scale,
            gap("x"),
            p.text("horizontalAlignment").unwrap_or("START"),
        )?;
        let (period_y, y) = axis(
            h,
            sh * scale,
            gap("y"),
            p.text("verticalAlignment").unwrap_or("START"),
        )?;
        // A hexagonal cell holds two staggered rows or columns, so one repeat covers the stagger.
        let (cell_x, cell_y) = match stagger {
            Stagger::Grid => (period_x, period_y),
            Stagger::Rows => (period_x, 2. * period_y),
            Stagger::Columns => (2. * period_x, period_y),
        };
        let ppu = paint::linear_scale(world);
        let (pw, ph) = ((cell_x * ppu).ceil(), (cell_y * ppu).ceil());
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
        let to_cell = Affine::scale_non_uniform(pw * scale / cell_x, ph * scale / cell_y);
        let parent = to_cell * geom::affine(node.data.get("transform")).inverse();
        if !parent.is_finite() {
            return None;
        }
        // A staggered tile that crosses the cell edge is also drawn one period back, so it wraps.
        let copies = match stagger {
            Stagger::Grid => vec![(0., 0.)],
            Stagger::Rows => vec![
                (0., 0.),
                (period_x / 2., period_y),
                (-period_x / 2., period_y),
            ],
            Stagger::Columns => {
                vec![
                    (0., 0.),
                    (period_x, period_y / 2.),
                    (period_x, -period_y / 2.),
                ]
            }
        };
        let (kx, ky) = (pw / cell_x, ph / cell_y);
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
            for &(dx, dy) in &copies {
                let shift = Affine::translate((dx * kx, dy * ky));
                ctx.draw(node, shift * parent, None);
            }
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
                * Affine::scale_non_uniform(cell_x / pw, cell_y / ph),
            clip: None,
            source: None,
        })
    }
}
