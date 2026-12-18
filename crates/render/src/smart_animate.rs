//! Smart Animate: the layers of two screens matched by name and type within matching parents,
//! each matched pair moved, turned, resized, faded and recoloured between its two poses, and the
//! two screens drawn as one frame. An estimate of Figma's playback (see `docs/APPROXIMATIONS.md`).

use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, TAU};

use figstudio_fig::{Document, Guid, Node, Obj, Val};
use vello_cpu::Pixmap;
use vello_cpu::kurbo::Affine;

use crate::geom::{affine, size};
use crate::{Frame, Renderer, Stats, Viewport, node_bounds};

/// How a matched pair is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pairing {
    /// Moves, turns, resizes and recolours from its old pose to its new one.
    Morph,
    /// Not interpolated (a gradient or image fill, changed text, vector geometry): the old layer
    /// fades out where it is as the new one fades in where it is.
    CrossFade,
}

/// A layer's pose and paint: position and size in its parent's coordinates, turn in radians,
/// opacity, solid fill as RGBA (`None`: no fill) and corner radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub angle: f64,
    pub opacity: f64,
    pub fill: Option<[f64; 4]>,
    pub radius: f64,
}

/// A matched pair: the layer on the old screen and the one on the new screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub from: Guid,
    pub to: Guid,
    pub pairing: Pairing,
    start: Look,
    end: Look,
}

impl Pair {
    /// The pose at `progress` (0 is the old layer, 1 the new one; clamped). Pass the eased
    /// progress of the transition.
    pub fn look_at(&self, progress: f64) -> Look {
        let t = progress.clamp(0.0, 1.0);
        let (s, e) = (self.start, self.end);
        let lerp = |a: f64, b: f64| a + (b - a) * t;
        // The shorter way round, so a turn from 350 to 10 degrees passes through 0.
        let turn = (e.angle - s.angle + PI).rem_euclid(TAU) - PI;
        Look {
            x: lerp(s.x, e.x),
            y: lerp(s.y, e.y),
            width: lerp(s.width, e.width),
            height: lerp(s.height, e.height),
            angle: s.angle + turn * t,
            opacity: lerp(s.opacity, e.opacity),
            fill: blend_fill(s.fill, e.fill, t),
            radius: lerp(s.radius, e.radius),
        }
    }
}

/// The matched layers of two screens and how many of them are drawn as an estimate.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The screen being left.
    pub from: Guid,
    /// The screen being entered.
    pub to: Guid,
    pub pairs: Vec<Pair>,
    /// Layers drawn as an estimate: cross-faded pairs, and unmatched layers nested in a moved
    /// layer (they swap at once with their parent instead of fading).
    pub approximated: usize,
}

/// Matches the layers of screen `from` with those of screen `to`. Hidden layers are skipped.
/// Children of the same parent match when they have the same name and type, first with first;
/// the children of a matched pair match the same way. Unmatched layers fade out (old screen) or
/// in (new screen).
pub fn plan(doc: &Document, from: Guid, to: Guid) -> Plan {
    let mut plan = Plan {
        from,
        to,
        pairs: Vec::new(),
        approximated: 0,
    };
    match_children(doc, from, to, false, &mut plan);
    plan
}

fn match_children(doc: &Document, old: Guid, new: Guid, nested: bool, plan: &mut Plan) {
    let olds = visible_children(doc, old);
    let news = visible_children(doc, new);
    let mut taken = vec![false; news.len()];
    for &f in &olds {
        let Some(old_node) = doc.node(f) else {
            continue;
        };
        let found = news.iter().enumerate().find(|&(i, &t)| {
            !taken[i]
                && doc
                    .node(t)
                    .is_some_and(|n| n.name == old_node.name && n.kind == old_node.kind)
        });
        let Some((i, &t)) = found else {
            if nested {
                plan.approximated += 1;
            }
            continue;
        };
        taken[i] = true;
        let Some(new_node) = doc.node(t) else {
            continue;
        };
        let (mut start, mut end) = (look(old_node), look(new_node));
        // A layer without a size (a group) keeps the other side's size rather than collapsing.
        if old_node.data.get("size").is_none() {
            (start.width, start.height) = (end.width, end.height);
        }
        if new_node.data.get("size").is_none() {
            (end.width, end.height) = (start.width, start.height);
        }
        let pairing = pairing(old_node, new_node);
        if pairing == Pairing::CrossFade {
            plan.approximated += 1;
        }
        plan.pairs.push(Pair {
            from: f,
            to: t,
            pairing,
            start,
            end,
        });
        if pairing == Pairing::Morph {
            match_children(doc, f, t, true, plan);
        }
    }
    if nested {
        plan.approximated += taken.iter().filter(|taken| !**taken).count();
    }
}

fn visible_children(doc: &Document, parent: Guid) -> Vec<Guid> {
    doc.children(parent)
        .iter()
        .copied()
        .filter(|&id| doc.node(id).is_some_and(|n| visible(&n.data)))
        .collect()
}

fn visible(data: &Val) -> bool {
    data.flag("visible") != Some(false)
}

/// Morphs when the pair can be interpolated; otherwise it cross-fades.
fn pairing(old: &Node, new: &Node) -> Pairing {
    let vector = matches!(new.kind.as_str(), "VECTOR" | "BOOLEAN_OPERATION");
    if characters(old) == characters(new)
        && !vector
        && solid_fills_only(old)
        && solid_fills_only(new)
    {
        Pairing::Morph
    } else {
        Pairing::CrossFade
    }
}

fn characters(node: &Node) -> Option<&str> {
    node.data
        .path(&["textData", "characters"])
        .and_then(Val::as_str)
}

/// The visible fills of a layer: at most one, and it is solid.
fn solid_fills_only(node: &Node) -> bool {
    let fills = visible_fills(node);
    fills.len() <= 1
        && fills
            .iter()
            .all(|p| p.text("type").unwrap_or("SOLID") == "SOLID")
}

fn visible_fills(node: &Node) -> Vec<&Val> {
    node.data
        .get("fillPaints")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter(|p| visible(p))
        .collect()
}

fn look(node: &Node) -> Look {
    let d = &node.data;
    // Kurbo's coefficients are [a, b, c, d, e, f] = [m00, m10, m01, m11, m02, m12].
    let [a, b, _, _, e, f] = affine(d.get("transform")).as_coeffs();
    let (width, height) = size(d);
    Look {
        x: e,
        y: f,
        width,
        height,
        angle: b.atan2(a),
        opacity: f64::from(d.num("opacity").unwrap_or(1.0)).clamp(0.0, 1.0),
        fill: solid_fill(node),
        radius: f64::from(d.num("cornerRadius").unwrap_or(0.0)),
    }
}

fn solid_fill(node: &Node) -> Option<[f64; 4]> {
    let paint = *visible_fills(node).first()?;
    let color = paint.get("color")?;
    let channel =
        |k: &str, default: f32| f64::from(color.num(k).unwrap_or(default)).clamp(0.0, 1.0);
    let opacity = f64::from(paint.num("opacity").unwrap_or(1.0)).clamp(0.0, 1.0);
    Some([
        channel("r", 0.0),
        channel("g", 0.0),
        channel("b", 0.0),
        channel("a", 1.0) * opacity,
    ])
}

/// Blends two fills. A missing fill is the other fill's colour at no opacity.
fn blend_fill(from: Option<[f64; 4]>, to: Option<[f64; 4]>, t: f64) -> Option<[f64; 4]> {
    let (a, b) = match (from, to) {
        (None, None) => return None,
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, [a[0], a[1], a[2], 0.0]),
        (None, Some(b)) => ([b[0], b[1], b[2], 0.0], b),
    };
    Some(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

/// Both screens at `progress` as one frame at `scale` output pixels per unit, or `None` when a
/// screen has no bounds or the frame is too large. The old screen fades out under the new one;
/// each morphing pair is drawn once, on top, at its pose; the rest of the new screen fades in.
pub fn render(
    renderer: &mut Renderer,
    doc: &Document,
    plan: &Plan,
    progress: f64,
    scale: f64,
) -> Option<Frame> {
    let t = progress.clamp(0.0, 1.0);
    let old_bounds = node_bounds(doc, plan.from)?;
    let new_bounds = node_bounds(doc, plan.to)?;
    let width = u16::try_from((new_bounds.width() * scale).ceil().max(1.0) as u32).ok()?;
    let height = u16::try_from((new_bounds.height() * scale).ceil().max(1.0) as u32).ok()?;
    // Both screens are drawn in the new screen's size, each from its own top left.
    let viewport = |origin: (f64, f64)| Viewport {
        width,
        height,
        transform: Affine::scale(scale) * Affine::translate((-origin.0, -origin.1)),
        background: None,
    };
    let (old_view, new_view) = (
        viewport((old_bounds.x0, old_bounds.y0)),
        viewport((new_bounds.x0, new_bounds.y0)),
    );

    let morphs: Vec<&Pair> = plan
        .pairs
        .iter()
        .filter(|p| p.pairing == Pairing::Morph)
        .collect();
    let old_morphs: HashSet<Guid> = morphs.iter().map(|p| p.from).collect();
    let new_morphs: HashSet<Guid> = morphs.iter().map(|p| p.to).collect();
    let poses: HashMap<Guid, Look> = morphs.iter().map(|p| (p.to, p.look_at(t))).collect();
    let mut screen = HashSet::new();
    collect_subtree(doc, plan.to, &mut screen);
    let mut drawn = HashSet::new();
    for pair in &morphs {
        collect_subtree(doc, pair.to, &mut drawn);
    }

    // Each pass is the document with its layers adjusted, drawn with the renderer's own
    // opacity and clipping.
    let old = pass(renderer, doc, plan.from, &old_view, |n| {
        if old_morphs.contains(&n.id) {
            set_visible(&mut n.data, false);
        }
        if n.id == plan.from {
            scale_opacity(&mut n.data, 1.0 - t);
        }
    })?;
    let new = pass(renderer, doc, plan.to, &new_view, |n| {
        if new_morphs.contains(&n.id) {
            set_visible(&mut n.data, false);
        }
        if n.id == plan.to {
            scale_opacity(&mut n.data, t);
        }
    })?;
    let moved = pass(renderer, doc, plan.to, &new_view, |n| {
        if n.id == plan.to {
            // The screen's own background is in the other two passes.
            n.data.set("fillPaints", Val::Arr(Vec::new()));
        } else if screen.contains(&n.id) && !drawn.contains(&n.id) {
            set_visible(&mut n.data, false);
        }
        if let Some(look) = poses.get(&n.id) {
            set_look(&mut n.data, *look);
        }
    })?;

    let mut pixmap = old.pixmap;
    over(&mut pixmap, &new.pixmap);
    over(&mut pixmap, &moved.pixmap);
    let mut stats = Stats::default();
    stats.max_with(&old.stats);
    stats.max_with(&new.stats);
    stats.max_with(&moved.stats);
    stats.smart_animate_approximated = plan.approximated;
    let mut wanted = old.wanted;
    wanted.extend(new.wanted);
    wanted.extend(moved.wanted);
    Some(Frame {
        pixmap,
        stats,
        wanted,
    })
}

/// Draws `root` from a copy of `doc` whose nodes `edit` has changed.
fn pass(
    renderer: &mut Renderer,
    doc: &Document,
    root: Guid,
    viewport: &Viewport,
    mut edit: impl FnMut(&mut Node),
) -> Option<Frame> {
    let mut nodes = doc.nodes.clone();
    for node in &mut nodes {
        edit(node);
    }
    let mut edited = doc.clone();
    edited.set_nodes(nodes).ok()?;
    Some(renderer.render(&edited, root, viewport))
}

fn collect_subtree(doc: &Document, root: Guid, out: &mut HashSet<Guid>) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if out.insert(id) {
            stack.extend_from_slice(doc.children(id));
        }
    }
}

fn set_visible(data: &mut Val, shown: bool) {
    data.set("visible", Val::Bool(shown));
}

fn scale_opacity(data: &mut Val, factor: f64) {
    let opacity = data.num("opacity").map_or(1.0, f64::from);
    data.set("opacity", Val::Float(opacity * factor));
}

/// Writes a pose onto a layer: its transform (turn and position), size when it has one, paint,
/// opacity and corner radius.
fn set_look(data: &mut Val, look: Look) {
    let (cos, sin) = (look.angle.cos(), look.angle.sin());
    data.set(
        "transform",
        Val::Obj(Obj::from([
            ("m00", Val::Float(cos)),
            ("m01", Val::Float(-sin)),
            ("m02", Val::Float(look.x)),
            ("m10", Val::Float(sin)),
            ("m11", Val::Float(cos)),
            ("m12", Val::Float(look.y)),
        ])),
    );
    if data.get("size").is_some() {
        data.set(
            "size",
            Val::Obj(Obj::from([
                ("x", Val::Float(look.width)),
                ("y", Val::Float(look.height)),
            ])),
        );
    }
    let paints = look
        .fill
        .map(|[r, g, b, a]| {
            let color = Val::Obj(Obj::from([
                ("r", Val::Float(r)),
                ("g", Val::Float(g)),
                ("b", Val::Float(b)),
                ("a", Val::Float(a)),
            ]));
            Val::Arr(vec![Val::Obj(Obj::from([
                ("type", Val::Str("SOLID".into())),
                ("color", color),
            ]))])
        })
        .unwrap_or_else(|| Val::Arr(Vec::new()));
    data.set("fillPaints", paints);
    data.set("opacity", Val::Float(look.opacity));
    data.set("cornerRadius", Val::Float(look.radius));
}

/// Source-over of premultiplied RGBA: `src` drawn on top of `dst`.
fn over(dst: &mut Pixmap, src: &Pixmap) {
    let (dst, _) = dst.data_as_u8_slice_mut().as_chunks_mut::<4>();
    let (src, _) = src.data_as_u8_slice().as_chunks::<4>();
    for (d, s) in dst.iter_mut().zip(src) {
        let keep = 255 - u32::from(s[3]);
        for (out, top) in d.iter_mut().zip(s) {
            *out = (u32::from(*top) + (u32::from(*out) * keep + 127) / 255) as u8;
        }
    }
}
