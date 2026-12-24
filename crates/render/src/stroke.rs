//! Stroke outlines built from a node's stroke fields when no stored geometry applies:
//! join, cap and dash pattern, and independent per-side border weights.

use figstudio_fig::Val;
use vello_cpu::kurbo::{
    BezPath, Cap, Circle, Join, PathEl, Point, Rect, RoundedRect, RoundedRectRadii, Shape, Stroke,
    StrokeOpts, Vec2,
};
use vello_cpu::peniko::Fill;

use crate::geom::{GeomPath, corner_radii, size};

/// Stretch the brush outline along a straight line or stamp it at the brush's spacing.
/// The caller counts these placements because the file does not specify the stroke fit.
pub(crate) fn line_brush(doc: &figstudio_fig::Document, data: &Val) -> Option<Vec<GeomPath>> {
    use vello_cpu::kurbo::Affine;
    let brush = doc.node(data.get("strokeBrushGuid")?.as_guid()?)?;
    if brush.kind != "BRUSH" {
        return None;
    }
    let (bw, bh) = size(&brush.data);
    let length = size(data).0;
    let weight = f64::from(data.num("strokeWeight")?);
    if [bw, bh, length, weight]
        .iter()
        .any(|v| !v.is_finite() || *v <= 0.)
    {
        return None;
    }
    let mut skipped = 0;
    let mut paths = crate::geom::geometry(&brush.data, "fillGeometry", &doc.blobs, &mut skipped);
    if skipped != 0 || paths.is_empty() {
        return None;
    }
    for g in &mut paths {
        g.style = 0;
    }
    let scale = weight / bh;
    match brush.data.text("brushType")? {
        "STRETCH" => {
            let reverse = data
                .path(&["stretchStrokeSettings", "orientation"])
                .and_then(Val::as_str)
                == Some("REVERSE");
            let (x, sx) = if reverse {
                (length, -length / bw)
            } else {
                (0., length / bw)
            };
            let fit = Affine::translate((x, -weight / 2.)) * Affine::scale_non_uniform(sx, scale);
            for g in &mut paths {
                g.path.apply_affine(fit);
            }
            Some(paths)
        }
        "SCATTER" => {
            let settings = data
                .get("scatterStrokeSettings")
                .or_else(|| brush.data.get("scatterStrokeSettings"));
            let number = |key: &str| settings.and_then(|s| s.num(key)).map_or(0., f64::from);
            let width = bw * scale;
            let step = width * (1. + number("gap"));
            let angle = number("rotation").to_radians();
            if !step.is_finite() || step <= 0. || !angle.is_finite() {
                return None;
            }
            let count = (length / step).ceil() as usize;
            // Limit path expansion even if a malformed file requests microscopic spacing.
            let commands = paths.iter().map(|g| g.path.elements().len()).sum::<usize>();
            if count > 4096 || count.saturating_mul(commands) > 100_000 {
                return None;
            }
            let stamp = Affine::rotate(angle)
                * Affine::scale(scale)
                * Affine::translate((-bw / 2., -bh / 2.));
            let mut out = Vec::new();
            for i in 0..count {
                let x = width.min(length) / 2. + i as f64 * step;
                if x > length && i > 0 {
                    break;
                }
                let fit = Affine::translate((x, 0.)) * stamp;
                for g in &paths {
                    let mut copy = g.clone();
                    copy.path.apply_affine(fit);
                    out.push(copy);
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// Figma's miter limit (joins sharper than about 29 degrees are bevelled), as in SVG.
const MITER_LIMIT: f64 = 4.0;

/// Most dashes drawn along one outline. A tiny pattern on a long path would emit millions of
/// segments; past this the stroke is drawn solid and counted as approximated.
const MAX_DASHES: f64 = 10_000.0;

/// Fields whose change makes stored `strokeGeometry` stale.
pub(crate) const STROKE_SHAPE: [&str; 11] = [
    "strokeWeight",
    "strokeBrushGuid",
    "strokeAlign",
    "strokeJoin",
    "strokeCap",
    "dashPattern",
    "borderStrokeWeightsIndependent",
    "borderTopWeight",
    "borderRightWeight",
    "borderBottomWeight",
    "borderLeftWeight",
];

const SIDES: [&str; 4] = [
    "borderTopWeight",
    "borderRightWeight",
    "borderBottomWeight",
    "borderLeftWeight",
];

/// Line-end markers are a guess at Figma's proportions: each is this many stroke weights across.
const MARKER_SIZE: f64 = 4.0;

/// A line-end marker that a `strokeCap` value asks for, drawn at each open end.
#[derive(Clone, Copy)]
enum Marker {
    /// Open chevron, its tip at the end (`ARROW_LINES`).
    Chevron,
    /// Outlined equilateral triangle, its tip at the end (`ARROW_EQUILATERAL`).
    OutlineTriangle,
    /// Filled equilateral triangle, its tip at the end (`TRIANGLE_FILLED`).
    Triangle,
    /// Filled circle centred on the end (`CIRCLE_FILLED`).
    Circle,
    /// Filled diamond centred on the end (`DIAMOND_FILLED`).
    Diamond,
}

impl Marker {
    fn from_cap(cap: &str) -> Option<Self> {
        Some(match cap {
            "ARROW_LINES" => Self::Chevron,
            "ARROW_EQUILATERAL" => Self::OutlineTriangle,
            "TRIANGLE_FILLED" => Self::Triangle,
            "CIRCLE_FILLED" => Self::Circle,
            "DIAMOND_FILLED" => Self::Diamond,
            _ => return None,
        })
    }
}

/// Outline of `shape` stroked at `width` with the node's join, cap and dashes, plus whether
/// part of the style could not be drawn exactly (an unknown cap, an oversized dash count).
pub(crate) fn outline(data: &Val, shape: &BezPath, width: f64) -> (BezPath, bool) {
    let join = match data.text("strokeJoin") {
        Some("ROUND") => Join::Round,
        Some("BEVEL") => Join::Bevel,
        _ => Join::Miter,
    };
    let (cap, mut approximated) = match data.text("strokeCap") {
        None | Some("NONE") => (Cap::Butt, false),
        Some("ROUND") => (Cap::Round, false),
        Some("SQUARE") => (Cap::Square, false),
        // Line-end markers are drawn by `markers` over this butt end.
        // shortcut: an unknown cap draws as a butt cap; add it to `Marker` when a file needs it.
        Some(cap) => (Cap::Butt, Marker::from_cap(cap).is_none()),
    };
    let mut style = Stroke::new(width)
        .with_join(join)
        .with_miter_limit(MITER_LIMIT)
        .with_caps(cap);
    let dashes: Vec<f64> = data
        .get("dashPattern")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter_map(Val::as_f32)
        .map(f64::from)
        .collect();
    let period: f64 = dashes.iter().sum();
    let valid = dashes.iter().all(|d| d.is_finite() && *d >= 0.0) && period > 0.0;
    if valid && shape.perimeter(0.1) / period <= MAX_DASHES {
        style = style.with_dashes(0.0, dashes);
    } else if !dashes.is_empty() {
        approximated = true;
    }
    let path = vello_cpu::kurbo::stroke(
        shape.path_elements(0.1),
        &style,
        &StrokeOpts::default(),
        0.1,
    );
    (path, approximated)
}

/// Both ends of each open subpath of `shape`: the point, and the unit direction pointing past
/// it. A closed subpath has no ends.
pub(crate) fn open_ends(shape: &BezPath) -> Vec<(Point, Vec2)> {
    let mut ends = Vec::new();
    // The open subpath being read; `None` after a close until the next move.
    let mut run: Option<Run> = None;
    let mut from = Point::ZERO;
    for el in shape.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                ends.extend(run.take().map(|r| r.ends()).unwrap_or_default());
                run = Some(Run::at(p));
                from = p;
            }
            PathEl::LineTo(to) => {
                if let Some(r) = run.as_mut() {
                    r.segment(from, &[], to);
                }
                from = to;
            }
            PathEl::QuadTo(c, to) => {
                if let Some(r) = run.as_mut() {
                    r.segment(from, &[c], to);
                }
                from = to;
            }
            PathEl::CurveTo(c1, c2, to) => {
                if let Some(r) = run.as_mut() {
                    r.segment(from, &[c1, c2], to);
                }
                from = to;
            }
            PathEl::ClosePath => run = None,
        }
    }
    ends.extend(run.map(|r| r.ends()).unwrap_or_default());
    ends
}

/// An open subpath being read: its first point and the direction leaving it, and its last
/// point and the direction arriving at it.
struct Run {
    start: Point,
    leave: Option<Vec2>,
    end: Point,
    arrive: Option<Vec2>,
}

impl Run {
    fn at(p: Point) -> Self {
        Self {
            start: p,
            leave: None,
            end: p,
            arrive: None,
        }
    }

    /// Adds a segment from `from` through `controls` to `to`. A tangent is the first control
    /// point that differs from its end, so a degenerate handle falls back to the chord.
    fn segment(&mut self, from: Point, controls: &[Point], to: Point) {
        let leave = controls
            .iter()
            .copied()
            .chain([to])
            .find_map(|c| unit(c - from));
        let arrive = controls
            .iter()
            .rev()
            .copied()
            .chain([from])
            .find_map(|c| unit(to - c));
        self.leave = self.leave.or(leave);
        self.arrive = arrive.or(self.arrive);
        self.end = to;
    }

    fn ends(self) -> Vec<(Point, Vec2)> {
        let start = self.leave.map(|d| (self.start, -d));
        let end = self.arrive.map(|d| (self.end, d));
        start.into_iter().chain(end).collect()
    }
}

/// `v` as a unit vector, or `None` when it is (nearly) zero.
pub(crate) fn unit(v: Vec2) -> Option<Vec2> {
    let len = v.hypot();
    (len > 1e-9).then(|| v / len)
}

/// The line-end markers for `data`'s `strokeCap` at each of `ends`, sized from `weight`, and
/// whether any was drawn. The proportions are guesses, so a drawn marker counts as approximated.
pub(crate) fn markers(data: &Val, ends: &[(Point, Vec2)], weight: f64) -> (Vec<BezPath>, bool) {
    let Some(marker) = data.text("strokeCap").and_then(Marker::from_cap) else {
        return (Vec::new(), false);
    };
    let paths: Vec<BezPath> = ends
        .iter()
        .map(|(tip, out)| marker_path(marker, *tip, *out, weight))
        .collect();
    let drawn = !paths.is_empty();
    (paths, drawn)
}

/// One marker at `tip`, `out` being the unit direction pointing past the end. Outlined
/// markers are returned as their stroke outline, the rest as fill paths.
fn marker_path(marker: Marker, tip: Point, out: Vec2, weight: f64) -> BezPath {
    let size = MARKER_SIZE * weight;
    let normal = Vec2::new(-out.y, out.x);
    let at = |along: f64, across: f64| tip + out * along + normal * across;
    // The base of an equilateral triangle `size` on a side, its tip at `tip`.
    let base = -size * 3f64.sqrt() / 2.0;
    match marker {
        Marker::Chevron => stroke_outline(
            &path_through(&[at(base, size / 2.0), tip, at(base, -size / 2.0)], false),
            weight,
        ),
        Marker::OutlineTriangle => stroke_outline(
            &path_through(&[tip, at(base, size / 2.0), at(base, -size / 2.0)], true),
            weight,
        ),
        Marker::Triangle => path_through(&[tip, at(base, size / 2.0), at(base, -size / 2.0)], true),
        Marker::Circle => Circle::new(tip, size / 2.0).to_path(0.1),
        Marker::Diamond => path_through(
            &[
                at(size / 2.0, 0.0),
                at(0.0, size / 2.0),
                at(-size / 2.0, 0.0),
                at(0.0, -size / 2.0),
            ],
            true,
        ),
    }
}

fn path_through(points: &[Point], closed: bool) -> BezPath {
    let mut path = BezPath::new();
    for (i, p) in points.iter().enumerate() {
        if i == 0 {
            path.move_to(*p);
        } else {
            path.line_to(*p);
        }
    }
    if closed {
        path.close_path();
    }
    path
}

/// Outline of `path` stroked at `width` with mitred corners and butt ends.
fn stroke_outline(path: &BezPath, width: f64) -> BezPath {
    let style = Stroke::new(width)
        .with_join(Join::Miter)
        .with_miter_limit(MITER_LIMIT)
        .with_caps(Cap::Butt);
    vello_cpu::kurbo::stroke(path.path_elements(0.1), &style, &StrokeOpts::default(), 0.1)
}

/// One side's weight; Figma omits a side whose weight is zero.
fn side(data: &Val, key: &str) -> f64 {
    data.num(key)
        .map(f64::from)
        .filter(|w| w.is_finite())
        .map_or(0.0, |w| w.max(0.0))
}

/// Largest weight any side of the node's stroke can have.
pub(crate) fn max_weight(data: &Val) -> f64 {
    SIDES
        .iter()
        .map(|k| side(data, k))
        .fold(side(data, "strokeWeight"), f64::max)
}

/// The border of a rectangle-like node with independent per-side weights, already placed
/// for its alignment (draw it without the inside/outside clip). `None` for uniform strokes.
pub(crate) fn sides(kind: &str, data: &Val) -> Option<GeomPath> {
    // Ellipses have no sides; Figma ignores per-side weights on them.
    if data.flag("borderStrokeWeightsIndependent") != Some(true) || kind == "ELLIPSE" {
        return None;
    }
    let [t, r, b, l] = SIDES.map(|k| side(data, k));
    // Share of each side's weight that lies outside the shape.
    let out = match data.text("strokeAlign") {
        Some("INSIDE") => 0.0,
        Some("OUTSIDE") => 1.0,
        _ => 0.5,
    };
    let inn = 1.0 - out;
    let (w, h) = size(data);
    let outer = Rect::new(-out * l, -out * t, w + out * r, h + out * b);
    let x0 = inn * l;
    let y0 = inn * t;
    let inner = Rect::new(x0, y0, (w - inn * r).max(x0), (h - inn * b).max(y0));
    let radii = corner_radii(data, w, h);
    // Each corner's radius grows by the outer part of its wider side and shrinks by the inner part.
    let corner = |radius: f64, a: f64, c: f64, share: f64, grow: bool| {
        if radius <= 0.0 {
            0.0
        } else if grow {
            radius + share * a.max(c)
        } else {
            (radius - share * a.max(c)).max(0.0)
        }
    };
    let ring = |rect: Rect, share: f64, grow: bool| {
        let radii = RoundedRectRadii::new(
            corner(radii.top_left, t, l, share, grow),
            corner(radii.top_right, t, r, share, grow),
            corner(radii.bottom_right, b, r, share, grow),
            corner(radii.bottom_left, b, l, share, grow),
        );
        RoundedRect::from_rect(rect, radii).to_path(0.1)
    };
    let mut path = ring(outer, out, true);
    path.extend(ring(inner, inn, false));
    Some(GeomPath {
        path,
        rule: Fill::EvenOdd,
        style: 0,
    })
}
