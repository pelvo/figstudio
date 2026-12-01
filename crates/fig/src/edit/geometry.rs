//! Parametric shapes, `commandsBlob` outline generation, squircle corner smoothing, and
//! Figma resize constraints (`MIN`, `CENTER`, `MAX`, `STRETCH`, `SCALE`).

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

use serde::{Deserialize, Serialize};

use crate::edit::schema_check::{intern_node_enum, is_finite_f32, require_finite_f32};
use crate::edit::{NodePatch, Txn, fractional};
use crate::{Document, FigError, Guid, Obj, Val, intern};

/// One command in a Figma `commandsBlob` path stream (`0..=4` + little-endian `f32` coords).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PathCmd {
    Close,
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo(f32, f32, f32, f32),
    CubicTo(f32, f32, f32, f32, f32, f32),
}

/// Encodes `cmds` into Figma's binary `commandsBlob` representation.
pub fn encode_path_commands(cmds: &[PathCmd]) -> Vec<u8> {
    let mut out = Vec::with_capacity(cmds.len() * 12);
    let push = |buf: &mut Vec<u8>, v: f32| buf.extend_from_slice(&v.to_le_bytes());
    for &cmd in cmds {
        match cmd {
            PathCmd::Close => out.push(0),
            PathCmd::MoveTo(x, y) => {
                out.push(1);
                push(&mut out, x);
                push(&mut out, y);
            }
            PathCmd::LineTo(x, y) => {
                out.push(2);
                push(&mut out, x);
                push(&mut out, y);
            }
            PathCmd::QuadTo(cx, cy, x, y) => {
                out.push(3);
                for v in [cx, cy, x, y] {
                    push(&mut out, v);
                }
            }
            PathCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                out.push(4);
                for v in [c1x, c1y, c2x, c2y, x, y] {
                    push(&mut out, v);
                }
            }
        }
    }
    out
}

/// Decodes a Figma binary `commandsBlob` into [`PathCmd`]s.
pub fn decode_path_commands(bytes: &[u8]) -> Option<Vec<PathCmd>> {
    let read = |at: usize| -> Option<f32> {
        let b: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(f32::from_le_bytes(b))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let tag = bytes[i];
        i += 1;
        match tag {
            0 => out.push(PathCmd::Close),
            1 => {
                out.push(PathCmd::MoveTo(read(i)?, read(i + 4)?));
                i += 8;
            }
            2 => {
                out.push(PathCmd::LineTo(read(i)?, read(i + 4)?));
                i += 8;
            }
            3 => {
                out.push(PathCmd::QuadTo(
                    read(i)?,
                    read(i + 4)?,
                    read(i + 8)?,
                    read(i + 12)?,
                ));
                i += 16;
            }
            4 => {
                out.push(PathCmd::CubicTo(
                    read(i)?,
                    read(i + 4)?,
                    read(i + 8)?,
                    read(i + 12)?,
                    read(i + 16)?,
                    read(i + 20)?,
                ));
                i += 24;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Builds a Kiwi `Path` struct entry (`{ windingRule, commandsBlob, styleID }`).
pub fn make_path_entry(blob_index: usize, even_odd: bool) -> Val {
    make_styled_path_entry(blob_index, even_odd, 0)
}

/// Builds a Kiwi `Path` struct entry with an explicit vector `styleID`.
pub fn make_styled_path_entry(blob_index: usize, even_odd: bool, style_id: u32) -> Val {
    Val::Obj(Obj::from([
        (
            "windingRule",
            Val::Enum(intern(if even_odd { "ODD" } else { "NONZERO" })),
        ),
        ("commandsBlob", Val::Int(blob_index as i64)),
        ("styleID", Val::Int(i64::from(style_id))),
    ]))
}

/// Builds a 2x3 Figma `Matrix` (`m00..m12`) for translation `(x, y)` and rotation `deg`.
pub fn matrix_2x3(x: f64, y: f64, rotation_deg: f64) -> Val {
    let rad = rotation_deg.to_radians();
    let (s, c) = rad.sin_cos();
    Val::Obj(Obj::from([
        ("m00", Val::Float(c)),
        ("m01", Val::Float(-s)),
        ("m02", Val::Float(x)),
        ("m10", Val::Float(s)),
        ("m11", Val::Float(c)),
        ("m12", Val::Float(y)),
    ]))
}

/// Rotates `existing`'s 2x2 linear part to target angle `degrees` (`R(target - current) * L`),
/// keeping the local pivot fixed and preserving scale, reflection, and shear. Rejects non-finite
/// inputs or a degenerate zero X-basis vector where the current angle is undefined.
pub(crate) fn rotate_transform(
    existing: Option<&Val>,
    degrees: f64,
    (px, py): (f64, f64),
) -> Result<Val, FigError> {
    require_finite_f32(degrees, "rotate degrees")?;
    let get = |k: &str, default: f64| existing.and_then(|t| t.num(k)).map_or(default, f64::from);
    let (m00, m01, m02) = (get("m00", 1.0), get("m01", 0.0), get("m02", 0.0));
    let (m10, m11, m12) = (get("m10", 0.0), get("m11", 1.0), get("m12", 0.0));
    for v in [m00, m01, m02, m10, m11, m12] {
        require_finite_f32(v, "rotate transform")?;
    }
    let x_len = m00.hypot(m10);
    if !x_len.is_finite() || x_len <= 1e-12 {
        return Err(FigError::malformed(
            "cannot rotate node with degenerate zero X-basis transform",
        ));
    }
    let delta = degrees.to_radians() - m10.atan2(m00);
    let (s, c) = delta.sin_cos();
    let n00 = c * m00 - s * m10;
    let n01 = c * m01 - s * m11;
    let n10 = s * m00 + c * m10;
    let n11 = s * m01 + c * m11;
    let nx = m02 + (m00 - n00) * px + (m01 - n01) * py;
    let ny = m12 + (m10 - n10) * px + (m11 - n11) * py;
    for v in [n00, n01, n10, n11, nx, ny] {
        require_finite_f32(v, "rotated transform")?;
    }
    Ok(Val::Obj(Obj::from([
        ("m00", Val::Float(n00)),
        ("m01", Val::Float(n01)),
        ("m02", Val::Float(nx)),
        ("m10", Val::Float(n10)),
        ("m11", Val::Float(n11)),
        ("m12", Val::Float(ny)),
    ])))
}

/// Generates rounded-rectangle outline commands with per-corner radii `[tl, tr, br, bl]`
/// and optional squircle `smoothing` (`0.0..=1.0`).
pub fn rounded_rect_commands(w: f32, h: f32, radii: [f32; 4], smoothing: f32) -> Vec<PathCmd> {
    let w = if w.is_finite() { w.max(0.0) } else { 0.0 };
    let h = if h.is_finite() { h.max(0.0) } else { 0.0 };
    let max_r = (w.min(h) * 0.5).max(0.0);
    let [tl, tr, br, bl] = radii.map(|r| {
        if r.is_finite() {
            r.clamp(0.0, max_r)
        } else {
            0.0
        }
    });
    if tl <= 1e-4 && tr <= 1e-4 && br <= 1e-4 && bl <= 1e-4 {
        return vec![
            PathCmd::MoveTo(0.0, 0.0),
            PathCmd::LineTo(w, 0.0),
            PathCmd::LineTo(w, h),
            PathCmd::LineTo(0.0, h),
            PathCmd::Close,
        ];
    }
    // Kappa for circular cubic bezier (~0.55228475); smoothing pulls handles slightly further
    // along the straight tangent for iOS-style continuous curvature.
    let smooth = if smoothing.is_finite() {
        smoothing.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let k = 0.552_284_8 + smooth * 0.12;
    let mut cmds = Vec::with_capacity(10);
    cmds.push(PathCmd::MoveTo(tl, 0.0));
    cmds.push(PathCmd::LineTo(w - tr, 0.0));
    if tr > 0.0 {
        cmds.push(PathCmd::CubicTo(
            w - tr * (1.0 - k),
            0.0,
            w,
            tr * (1.0 - k),
            w,
            tr,
        ));
    }
    cmds.push(PathCmd::LineTo(w, h - br));
    if br > 0.0 {
        cmds.push(PathCmd::CubicTo(
            w,
            h - br * (1.0 - k),
            w - br * (1.0 - k),
            h,
            w - br,
            h,
        ));
    }
    cmds.push(PathCmd::LineTo(bl, h));
    if bl > 0.0 {
        cmds.push(PathCmd::CubicTo(
            bl * (1.0 - k),
            h,
            0.0,
            h - bl * (1.0 - k),
            0.0,
            h - bl,
        ));
    }
    cmds.push(PathCmd::LineTo(0.0, tl));
    if tl > 0.0 {
        cmds.push(PathCmd::CubicTo(
            0.0,
            tl * (1.0 - k),
            tl * (1.0 - k),
            0.0,
            tl,
            0.0,
        ));
    }
    cmds.push(PathCmd::Close);
    cmds
}

/// Generates ellipse / arc / donut outline commands matching Figma's `arcData`.
pub fn ellipse_commands(
    w: f32,
    h: f32,
    start_angle: f32,
    end_angle: f32,
    inner_radius: f32,
) -> Vec<PathCmd> {
    let w = if w.is_finite() { w.max(0.0) } else { 0.0 };
    let h = if h.is_finite() { h.max(0.0) } else { 0.0 };
    let (rx, ry) = (w * 0.5, h * 0.5);
    let (cx, cy) = (rx, ry);
    let angles_valid = start_angle.is_finite() && end_angle.is_finite();
    let raw_delta = if angles_valid {
        (end_angle - start_angle).clamp(-TAU, TAU)
    } else {
        TAU
    };
    let sweep = raw_delta.abs();
    let full = !angles_valid || sweep >= TAU - 1e-3 || sweep <= 1e-5;
    let inner = if inner_radius.is_finite() {
        inner_radius.clamp(0.0, 0.999)
    } else {
        0.0
    };

    if full && inner <= 1e-4 {
        let k = 0.552_284_8;
        return vec![
            PathCmd::MoveTo(cx + rx, cy),
            PathCmd::CubicTo(cx + rx, cy + ry * k, cx + rx * k, cy + ry, cx, cy + ry),
            PathCmd::CubicTo(cx - rx * k, cy + ry, cx - rx, cy + ry * k, cx - rx, cy),
            PathCmd::CubicTo(cx - rx, cy - ry * k, cx - rx * k, cy - ry, cx, cy - ry),
            PathCmd::CubicTo(cx + rx * k, cy - ry, cx + rx, cy - ry * k, cx + rx, cy),
            PathCmd::Close,
        ];
    }

    let a0 = if full {
        0.0
    } else {
        start_angle.rem_euclid(TAU)
    };
    let a1 = if full { TAU } else { a0 + raw_delta };
    let mut cmds = Vec::new();
    append_arc_beziers(&mut cmds, cx, cy, rx, ry, a0, a1, true);
    if full {
        cmds.push(PathCmd::Close);
        if inner > 1e-4 {
            append_arc_beziers(&mut cmds, cx, cy, rx * inner, ry * inner, TAU, 0.0, true);
            cmds.push(PathCmd::Close);
        }
    } else if inner > 1e-4 {
        append_arc_beziers(&mut cmds, cx, cy, rx * inner, ry * inner, a1, a0, false);
        cmds.push(PathCmd::Close);
    } else {
        cmds.push(PathCmd::LineTo(cx, cy));
        cmds.push(PathCmd::Close);
    }
    cmds
}

#[expect(clippy::too_many_arguments)]
fn append_arc_beziers(
    out: &mut Vec<PathCmd>,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    a0: f32,
    a1: f32,
    move_first: bool,
) {
    let total = if (a1 - a0).is_finite() {
        (a1 - a0).clamp(-TAU, TAU)
    } else {
        TAU
    };
    let segs = ((total.abs() / FRAC_PI_2).ceil() as usize).clamp(1, 8);
    let step = total / segs as f32;
    let k = (4.0 / 3.0) * (step * 0.25).tan();
    let (s0, c0) = a0.sin_cos();
    let start_pt = (cx + rx * c0, cy + ry * s0);
    if move_first {
        out.push(PathCmd::MoveTo(start_pt.0, start_pt.1));
    } else {
        out.push(PathCmd::LineTo(start_pt.0, start_pt.1));
    }
    for i in 0..segs {
        let t0 = a0 + step * i as f32;
        let t1 = t0 + step;
        let (sin0, cos0) = t0.sin_cos();
        let (sin1, cos1) = t1.sin_cos();
        let p0 = (cx + rx * cos0, cy + ry * sin0);
        let p3 = (cx + rx * cos1, cy + ry * sin1);
        let c1 = (p0.0 - k * rx * sin0, p0.1 + k * ry * cos0);
        let c2 = (p3.0 + k * rx * sin1, p3.1 - k * ry * cos1);
        out.push(PathCmd::CubicTo(c1.0, c1.1, c2.0, c2.1, p3.0, p3.1));
    }
}

/// Generates regular polygon (`count >= 3`) or star (`inner_scale < 1.0`) outline commands.
/// Vertex `count` is capped at `512` to bound path allocation on malformed inputs.
pub fn polygon_or_star_commands(
    w: f32,
    h: f32,
    count: u32,
    inner_scale: Option<f32>,
) -> Vec<PathCmd> {
    let w = if w.is_finite() { w.max(0.0) } else { 0.0 };
    let h = if h.is_finite() { h.max(0.0) } else { 0.0 };
    let n = count.clamp(3, 512) as usize;
    let (cx, cy) = (w * 0.5, h * 0.5);
    let (rx, ry) = (w * 0.5, h * 0.5);
    let mut cmds = Vec::new();
    if let Some(inner) = inner_scale {
        let ir = if inner.is_finite() {
            inner.clamp(0.01, 1.0)
        } else {
            0.5
        };
        let total = n * 2;
        for i in 0..total {
            let angle = -FRAC_PI_2 + (i as f32 * PI / n as f32);
            let (s, c) = angle.sin_cos();
            let scale = if i % 2 == 0 { 1.0 } else { ir };
            let (px, py) = (cx + rx * scale * c, cy + ry * scale * s);
            if i == 0 {
                cmds.push(PathCmd::MoveTo(px, py));
            } else {
                cmds.push(PathCmd::LineTo(px, py));
            }
        }
    } else {
        for i in 0..n {
            let angle = -FRAC_PI_2 + (i as f32 * TAU / n as f32);
            let (s, c) = angle.sin_cos();
            let (px, py) = (cx + rx * c, cy + ry * s);
            if i == 0 {
                cmds.push(PathCmd::MoveTo(px, py));
            } else {
                cmds.push(PathCmd::LineTo(px, py));
            }
        }
    }
    cmds.push(PathCmd::Close);
    cmds
}

/// Resolves the effective `[tl, tr, br, bl]` corner radii of `data`, ignoring residual
/// per-corner fields when `rectangleCornerRadiiIndependent` is not `true`.
pub(crate) fn corner_radii_of(data: &Val) -> [f32; 4] {
    let base = data.num("cornerRadius").unwrap_or(0.0);
    if data.flag("rectangleCornerRadiiIndependent") == Some(true) {
        [
            data.num("rectangleTopLeftCornerRadius").unwrap_or(base),
            data.num("rectangleTopRightCornerRadius").unwrap_or(base),
            data.num("rectangleBottomRightCornerRadius").unwrap_or(base),
            data.num("rectangleBottomLeftCornerRadius").unwrap_or(base),
        ]
    } else {
        [base; 4]
    }
}

/// Recomputes parametric `fillGeometry` commands for `kind` + `data`, or returns `None` for
/// non-parametric kinds (`VECTOR`, `TEXT`, `INSTANCE`, etc.).
pub fn rebuild_shape_geometry(kind: &str, data: &Val) -> Option<Vec<PathCmd>> {
    let w = data
        .path(&["size", "x"])
        .and_then(Val::as_f32)
        .unwrap_or(0.0);
    let h = data
        .path(&["size", "y"])
        .and_then(Val::as_f32)
        .unwrap_or(0.0);
    let smooth = data.num("cornerSmoothing").unwrap_or(0.0);
    match kind {
        "ROUNDED_RECTANGLE" | "RECTANGLE" | "FRAME" | "SECTION" | "SYMBOL" => {
            Some(rounded_rect_commands(w, h, corner_radii_of(data), smooth))
        }
        "ELLIPSE" => {
            let arc = data.get("arcData");
            let a0 = arc.and_then(|a| a.num("startingAngle")).unwrap_or(0.0);
            let a1 = arc.and_then(|a| a.num("endingAngle")).unwrap_or(TAU);
            let inner = arc.and_then(|a| a.num("innerRadius")).unwrap_or(0.0);
            Some(ellipse_commands(w, h, a0, a1, inner))
        }
        "LINE" => Some(vec![PathCmd::MoveTo(0.0, 0.0), PathCmd::LineTo(w, 0.0)]),
        "REGULAR_POLYGON" => {
            let count = data.get("count").and_then(Val::as_u32).unwrap_or(3);
            Some(polygon_or_star_commands(w, h, count, None))
        }
        "STAR" => {
            let count = data.get("count").and_then(Val::as_u32).unwrap_or(5);
            let inner = data.num("starInnerScale").unwrap_or(0.381_966);
            Some(polygon_or_star_commands(w, h, count, Some(inner)))
        }
        _ => None,
    }
}

/// Parameters for creating a new layer in a [`Document`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateShapeParams {
    pub kind: String,
    pub parent: Guid,
    pub name: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub corner_radius: f32,
    #[serde(default)]
    pub fill_hex: Option<String>,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub star_inner_scale: Option<f32>,
}

/// Appends a newly constructed shape/container node (and its `fillGeometry` blob) to `txn`.
pub fn create_shape_node(
    doc: &Document,
    txn: &mut Txn,
    new_id: Guid,
    params: &CreateShapeParams,
) -> Result<Guid, FigError> {
    if doc.node(params.parent).is_none() {
        return Err(FigError::malformed(format!(
            "parent {} does not exist",
            params.parent
        )));
    }
    require_finite_f32(params.x, "create_shape x")?;
    require_finite_f32(params.y, "create_shape y")?;
    require_finite_f32(params.width, "create_shape width")?;
    require_finite_f32(params.height, "create_shape height")?;
    require_finite_f32(
        f64::from(params.corner_radius),
        "create_shape corner_radius",
    )?;
    if let Some(ir) = params.star_inner_scale {
        require_finite_f32(f64::from(ir), "create_shape star_inner_scale")?;
    }
    let normalized_kind = match params.kind.as_str() {
        "RECTANGLE" => "ROUNDED_RECTANGLE",
        other => other,
    };
    let schema = doc.decoded_schema()?;
    // Figma stores a group as a frame that resizes to fit its children.
    let group = normalized_kind == "GROUP";
    let stored_kind = if group { "FRAME" } else { normalized_kind };
    let type_enum = intern_node_enum(&schema, "type", stored_kind, "create_shape")?;
    let last_pos = doc
        .children(params.parent)
        .last()
        .and_then(|id| doc.node(*id))
        .map(|n| n.position.as_str());
    let pos = fractional::between(last_pos, None);

    let mut obj = Obj::new();
    obj.insert("guid", new_id.to_val());
    obj.insert("phase", Val::Enum(intern("CREATED")));
    obj.insert("type", type_enum);
    if group {
        obj.insert("resizeToFit", Val::Bool(true));
    }
    obj.insert(
        "name",
        Val::Str(
            params
                .name
                .clone()
                .unwrap_or_else(|| default_layer_name(normalized_kind)),
        ),
    );
    obj.insert("visible", Val::Bool(true));
    obj.insert("opacity", Val::Float(1.0));
    obj.insert("transform", matrix_2x3(params.x, params.y, 0.0));
    obj.insert(
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(params.width.max(0.0))),
            ("y", Val::Float(params.height.max(0.0))),
        ])),
    );
    obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", params.parent.to_val()),
            ("position", Val::Str(pos)),
        ])),
    );
    obj.insert("horizontalConstraint", Val::Enum(intern("MIN")));
    obj.insert("verticalConstraint", Val::Enum(intern("MIN")));
    obj.insert("strokeWeight", Val::Float(1.0));
    obj.insert("strokeAlign", Val::Enum(intern("INSIDE")));
    obj.insert("strokeJoin", Val::Enum(intern("MITER")));

    if params.corner_radius > 0.0 {
        obj.insert("cornerRadius", Val::Float(f64::from(params.corner_radius)));
    }
    if normalized_kind == "FRAME" {
        obj.insert("frameMaskDisabled", Val::Bool(false));
    }
    if let Some(c) = params.count {
        obj.insert("count", Val::Int(i64::from(c.clamp(3, 512))));
    }
    if let Some(ir) = params.star_inner_scale {
        let clamped_ir = if ir.is_finite() {
            ir.clamp(0.01, 1.0)
        } else {
            0.5
        };
        obj.insert("starInnerScale", Val::Float(f64::from(clamped_ir)));
    }

    let default_hex = match normalized_kind {
        "FRAME" => Some("#FFFFFF"),
        "SECTION" => Some("#F5F5F5"),
        "GROUP" => None,
        // Figma's default line: a 1px black centred stroke.
        "LINE" => Some("#000000"),
        _ => Some("#D9D9D9"),
    };
    if let Some(hex_str) = params.fill_hex.as_deref().or(default_hex) {
        let paint = crate::edit::styles_vars::hex_paint(hex_str)?;
        if normalized_kind == "LINE" {
            obj.insert("strokePaints", Val::Arr(vec![paint]));
            obj.insert("strokeAlign", Val::Enum(intern("CENTER")));
        } else {
            obj.insert("fillPaints", Val::Arr(vec![paint]));
        }
    }

    let mut data = Val::Obj(obj);
    if normalized_kind != "LINE"
        && normalized_kind != "GROUP"
        && let Some(cmds) = rebuild_shape_geometry(normalized_kind, &data)
    {
        let blob_idx = doc.blobs.len() + txn.add_blobs.len();
        txn.add_blobs.push(encode_path_commands(&cmds));
        data.set(
            "fillGeometry",
            Val::Arr(vec![make_path_entry(blob_idx, false)]),
        );
    }

    txn.create_node(new_id, data);
    Ok(new_id)
}

/// Resizes `node_id` to `(new_w, new_h)` and propagates Figma constraints (`MIN`, `CENTER`,
/// `MAX`, `STRETCH`, `SCALE`) to non-auto-layout (or `ABSOLUTE`) children.
pub fn resize_node_with_constraints(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
    new_w: f64,
    new_h: f64,
) -> Result<(), FigError> {
    if doc.node(node_id).is_none() {
        return Err(FigError::malformed(format!("missing node {node_id}")));
    }
    require_finite_f32(new_w, "resize width")?;
    require_finite_f32(new_h, "resize height")?;
    // A worklist instead of recursion: a deep imported tree must not overflow the call stack.
    // Stage into a local Txn so an atomic failure leaves the caller's `txn` untouched.
    let mut local = Txn::new("resize");
    let blob_base = doc.blobs.len() + txn.add_blobs.len();
    let mut work = vec![(node_id, new_w, new_h)];
    let mut seen = std::collections::HashSet::new();
    while let Some((id, w, h)) = work.pop() {
        if seen.insert(id) {
            resize_one(doc, &mut local, blob_base, id, w, h, &mut work)?;
        }
    }
    txn.patches.extend(local.patches);
    txn.add_blobs.extend(local.add_blobs);
    Ok(())
}

/// Resizes one node and queues the constrained children whose size changes in `work`.
fn resize_one(
    doc: &Document,
    txn: &mut Txn,
    blob_base: usize,
    node_id: Guid,
    new_w: f64,
    new_h: f64,
    work: &mut Vec<(Guid, f64, f64)>,
) -> Result<(), FigError> {
    let Some(node) = doc.node(node_id) else {
        return Ok(());
    };
    let old_w = node
        .data
        .path(&["size", "x"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    let old_h = node
        .data
        .path(&["size", "y"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    let new_w = new_w.max(0.0);
    let new_h = new_h.max(0.0);

    let mut set = Obj::new();
    let new_size = Val::Obj(Obj::from([
        ("x", Val::Float(new_w)),
        ("y", Val::Float(new_h)),
    ]));
    set.insert("size", new_size);

    let mut unset = Vec::new();
    sync_node_derived_caches_at(
        blob_base,
        &node.kind,
        &node.data,
        &mut set,
        &mut unset,
        &mut txn.add_blobs,
    );
    txn.modify(node_id, set, unset);

    let is_stack = matches!(
        node.data.text("stackMode"),
        Some("HORIZONTAL" | "VERTICAL" | "GRID")
    );
    for &child_id in doc.children(node_id) {
        let Some(child) = doc.node(child_id) else {
            continue;
        };
        if is_stack && child.data.text("stackPositioning") != Some("ABSOLUTE") {
            continue;
        }
        let cx = child
            .data
            .path(&["transform", "m02"])
            .and_then(Val::as_f32)
            .map_or(0.0, f64::from);
        let cy = child
            .data
            .path(&["transform", "m12"])
            .and_then(Val::as_f32)
            .map_or(0.0, f64::from);
        let cw = child
            .data
            .path(&["size", "x"])
            .and_then(Val::as_f32)
            .map_or(0.0, f64::from);
        let ch = child
            .data
            .path(&["size", "y"])
            .and_then(Val::as_f32)
            .map_or(0.0, f64::from);

        let hc = child.data.text("horizontalConstraint").unwrap_or("MIN");
        let vc = child.data.text("verticalConstraint").unwrap_or("MIN");
        let (nx, nw) = solve_1d_constraint(hc, old_w, new_w, cx, cw);
        let (ny, nh) = solve_1d_constraint(vc, old_h, new_h, cy, ch);

        let pos_changed = coord_changed(cx, nx, 1e-4) || coord_changed(cy, ny, 1e-4);
        let size_changed = coord_changed(cw, nw, 1e-4) || coord_changed(ch, nh, 1e-4);
        if pos_changed {
            require_finite_f32(nx, "constrained child x")?;
            require_finite_f32(ny, "constrained child y")?;
        }
        if size_changed {
            require_finite_f32(nw, "constrained child width")?;
            require_finite_f32(nh, "constrained child height")?;
        }
        if size_changed && child.kind == "BOOLEAN_OPERATION" {
            return Err(FigError::malformed(format!(
                "cannot resize parent {node_id}: constraint on BOOLEAN_OPERATION child {child_id} would change its size"
            )));
        }
        if pos_changed {
            let mut tf = child
                .data
                .get("transform")
                .cloned()
                .unwrap_or_else(|| matrix_2x3(0.0, 0.0, 0.0))
                .into_owned();
            tf.set("m02", Val::Float(nx));
            tf.set("m12", Val::Float(ny));
            txn.set_field(child_id, "transform", tf);
        }
        if size_changed {
            work.push((child_id, nw, nh));
        }
    }
    Ok(())
}

pub(crate) fn coord_changed(old: f64, new: f64, eps: f64) -> bool {
    (new - old).abs() > eps || (!is_finite_f32(new) && is_finite_f32(old))
}

pub(crate) fn solve_1d_constraint(
    mode: &str,
    old_parent: f64,
    new_parent: f64,
    pos: f64,
    len: f64,
) -> (f64, f64) {
    let delta = new_parent - old_parent;
    match mode {
        "MAX" | "FIXED_MAX" => (pos + delta, len),
        "CENTER" => (pos + delta * 0.5, len),
        "STRETCH" => {
            let right_margin = old_parent - (pos + len);
            let new_len = (new_parent - pos - right_margin).max(0.0);
            (pos, new_len)
        }
        "SCALE" if old_parent > 1e-6 => {
            let ratio = new_parent / old_parent;
            (pos * ratio, (len * ratio).max(0.0))
        }
        _ => (pos, len),
    }
}

fn default_layer_name(kind: &str) -> String {
    match kind {
        "FRAME" => "Frame".into(),
        "SECTION" => "Section".into(),
        "GROUP" => "Group".into(),
        "ROUNDED_RECTANGLE" | "RECTANGLE" => "Rectangle".into(),
        "ELLIPSE" => "Ellipse".into(),
        "LINE" => "Line".into(),
        "REGULAR_POLYGON" => "Polygon".into(),
        "STAR" => "Star".into(),
        "TEXT" => "Text".into(),
        "VECTOR" => "Vector".into(),
        _ => kind.to_string(),
    }
}

/// Fields whose change alters a node's fill/shape outline.
pub(crate) const SHAPE_GEOMETRY_INPUTS: &[&str] = &[
    "size",
    "cornerRadius",
    "cornerSmoothing",
    "rectangleCornerRadiiIndependent",
    "rectangleTopLeftCornerRadius",
    "rectangleTopRightCornerRadius",
    "rectangleBottomRightCornerRadius",
    "rectangleBottomLeftCornerRadius",
    "arcData",
    "count",
    "starInnerScale",
    "vectorData",
];

/// Fields whose change invalidates pre-baked `strokeGeometry` (mirrors `crates/render/src/stroke.rs`).
const STROKE_SHAPE_INPUTS: &[&str] = &[
    "strokeWeight",
    "strokeAlign",
    "strokeJoin",
    "strokeCap",
    "dashPattern",
    "miterLimit",
    "strokeMiterAngle",
    "borderStrokeWeightsIndependent",
    "borderTopWeight",
    "borderRightWeight",
    "borderBottomWeight",
    "borderLeftWeight",
];

/// Fields whose change invalidates `derivedTextData` and text `fillGeometry` / `strokeGeometry`
/// on `TEXT` nodes.
pub(crate) const TEXT_LAYOUT_INPUTS: &[&str] = &[
    "textData",
    "size",
    "fontName",
    "fontSize",
    "textAlignHorizontal",
    "textAlignVertical",
    "textAutoResize",
    "lineHeight",
    "letterSpacing",
    "paragraphIndent",
    "paragraphSpacing",
    "textCase",
    "textDecoration",
    "textTruncation",
    "maxLines",
    "listSpacing",
    "leadingTrim",
    "hangingPunctuation",
    "hangingList",
    "styleIdForText",
    "inheritTextStyleID",
];

/// Whether `paints` contains at least one visible paint with non-zero opacity/alpha.
pub(crate) fn has_visible_paints(paints: Option<&Val>) -> bool {
    paints.is_some_and(|list| {
        list.items().iter().any(|paint| {
            if paint.flag("visible") == Some(false) {
                return false;
            }
            if !paint
                .num("opacity")
                .is_none_or(|o| o.is_finite() && o > 0.0)
            {
                return false;
            }
            if paint.text("type").unwrap_or("SOLID") == "SOLID"
                && let Some(a) = paint.path(&["color", "a"]).and_then(Val::as_f32)
                && (!a.is_finite() || a <= 0.0)
            {
                return false;
            }
            true
        })
    })
}

pub(crate) fn patch_touches_any(set: &Obj, unset: &[String], keys: &[&str]) -> bool {
    keys.iter()
        .any(|k| set.contains_key(k) || unset.iter().any(|u| u == k))
}

/// Whether a `VECTOR` node carries both a `vectorNetworkBlob` index and positive finite
/// `normalizedSize`, allowing `fillGeometry` to be rescaled from its vector network on `size` edits.
fn vector_is_rescalable(data: &Val) -> bool {
    data.path(&["vectorData", "vectorNetworkBlob"])
        .and_then(Val::as_u32)
        .is_some()
        && data
            .path(&["vectorData", "normalizedSize", "x"])
            .and_then(Val::as_f32)
            .is_some_and(|v| v.is_finite() && v > 0.0)
        && data
            .path(&["vectorData", "normalizedSize", "y"])
            .and_then(Val::as_f32)
            .is_some_and(|v| v.is_finite() && v > 0.0)
}

fn push_unset_unique(unset: &mut Vec<String>, key: &str) {
    if !unset.iter().any(|u| u == key) {
        unset.push(key.to_string());
    }
}

fn apply_patch_preview(before: &Val, set: &Obj, unset: &[String]) -> Val {
    let mut preview = before.clone().into_owned();
    if let Val::Obj(ref mut map) = preview {
        for key in unset {
            map.remove(key);
        }
        for (k, v) in set.iter() {
            map.insert(k, v.clone());
        }
    }
    preview
}

/// Enforces the shared derived-cache contract for a single `NodePatch::Modify` against `before`:
/// - rebuilds stored parametric `fillGeometry` (or unsets stale `INSTANCE` `fillGeometry` on
///   shape edits and stale `VECTOR` `fillGeometry` when `vectorData` changes) unless the patch
///   itself sets or unsets `fillGeometry`;
/// - unsets stale `derivedTextData` on `TEXT` nodes when text or typography inputs change;
/// - unsets stale `strokeGeometry` when shape, text, stroke-shape, `fillGeometry`, or
///   stroke-paint visibility transitions occur, while preserving valid `strokeGeometry` on
///   color-only edits to already visibly stroked nodes and respecting caller-supplied caches.
pub(crate) fn sync_node_derived_caches(
    doc: &Document,
    kind: &str,
    before: &Val,
    set: &mut Obj,
    unset: &mut Vec<String>,
    add_blobs: &mut Vec<Vec<u8>>,
) {
    sync_node_derived_caches_at(doc.blobs.len(), kind, before, set, unset, add_blobs);
}

fn sync_node_derived_caches_at(
    blob_base: usize,
    kind: &str,
    before: &Val,
    set: &mut Obj,
    unset: &mut Vec<String>,
    add_blobs: &mut Vec<Vec<u8>>,
) {
    let shape_touched = patch_touches_any(set, unset, SHAPE_GEOMETRY_INPUTS);
    let stroke_shape_touched = patch_touches_any(set, unset, STROKE_SHAPE_INPUTS);
    let text_touched = kind == "TEXT" && patch_touches_any(set, unset, TEXT_LAYOUT_INPUTS);

    // 1. Keep stored parametric `fillGeometry` fresh (or drop stale `INSTANCE` / `VECTOR`
    // `fillGeometry` when shape inputs change without a replacement `fillGeometry`).
    if shape_touched
        && before.get("fillGeometry").is_some()
        && !set.contains_key("fillGeometry")
        && !unset.iter().any(|u| u == "fillGeometry")
    {
        let preview = apply_patch_preview(before, set, unset);
        let eff_kind = preview.text("type").unwrap_or(kind);
        if let Some(cmds) = rebuild_shape_geometry(eff_kind, &preview) {
            let blob_idx = blob_base + add_blobs.len();
            add_blobs.push(encode_path_commands(&cmds));
            set.insert(
                "fillGeometry",
                Val::Arr(vec![make_path_entry(blob_idx, false)]),
            );
        } else if eff_kind == "INSTANCE"
            || (eff_kind == "VECTOR"
                && (patch_touches_any(set, unset, &["vectorData"])
                    || (patch_touches_any(set, unset, &["size"])
                        && vector_is_rescalable(&preview))))
        {
            push_unset_unique(unset, "fillGeometry");
        }
    }

    // 2. Drop stale `derivedTextData` and pre-baked `fillGeometry` on `TEXT` layout/typography edits.
    if text_touched {
        if before.get("derivedTextData").is_some() && !set.contains_key("derivedTextData") {
            push_unset_unique(unset, "derivedTextData");
        }
        if before.get("fillGeometry").is_some()
            && !set.contains_key("fillGeometry")
            && !unset.iter().any(|u| u == "fillGeometry")
        {
            push_unset_unique(unset, "fillGeometry");
        }
    }

    // 3. Drop stale `strokeGeometry` unless the patch explicitly supplies a fresh one.
    if before.get("strokeGeometry").is_some() && !set.contains_key("strokeGeometry") {
        let fill_geom_touched = patch_touches_any(set, unset, &["fillGeometry"]);
        let stroke_paint_transition = if patch_touches_any(set, unset, &["strokePaints"]) {
            let had_visible = has_visible_paints(before.get("strokePaints"));
            let after_paints = if set.contains_key("strokePaints") {
                set.get("strokePaints")
            } else if unset.iter().any(|u| u == "strokePaints") {
                None
            } else {
                before.get("strokePaints")
            };
            let has_visible = has_visible_paints(after_paints);
            !had_visible || !has_visible
        } else {
            false
        };
        if shape_touched
            || stroke_shape_touched
            || text_touched
            || fill_geom_touched
            || stroke_paint_transition
        {
            push_unset_unique(unset, "strokeGeometry");
        }
    }
}

/// Applies [`sync_node_derived_caches`] across every `NodePatch::Modify` in `txn` against `doc`
/// (tracking intra-transaction updates when a batch touches the same node more than once).
pub(crate) fn sync_derived_caches_in_txn(doc: &Document, txn: &mut Txn) {
    let multi = txn.patches.len() > 1;
    let mut overlay: HashMap<Guid, Option<(String, Val)>> = HashMap::new();
    let add_blobs = &mut txn.add_blobs;

    for (id, patch) in &mut txn.patches {
        match patch {
            NodePatch::Modify { set, unset } => {
                let state: Option<(String, Val)> = if let Some(entry) = overlay.get(id) {
                    entry.clone()
                } else {
                    doc.node(*id).map(|n| (n.kind.clone(), n.data.clone()))
                };
                if let Some((kind, before)) = state {
                    sync_node_derived_caches(doc, &kind, &before, set, unset, add_blobs);
                    if multi {
                        let after = apply_patch_preview(&before, set, unset);
                        let after_kind = after.text("type").map(str::to_string).unwrap_or(kind);
                        overlay.insert(*id, Some((after_kind, after)));
                    }
                }
            }
            NodePatch::Create { data, .. } if multi => {
                let kind = data.text("type").unwrap_or("").to_string();
                overlay.insert(*id, Some((kind, data.clone())));
            }
            NodePatch::Delete if multi => {
                overlay.insert(*id, None);
            }
            _ => {}
        }
    }
}

/// Updates `[lo, hi]` with the interior extrema of a 1D cubic Bezier `(p0, c1, c2, p3)`.
pub(crate) fn cubic_extrema(p0: f64, c1: f64, c2: f64, p3: f64, lo: &mut f64, hi: &mut f64) {
    let a = -p0 + 3.0 * c1 - 3.0 * c2 + p3;
    let b = p0 - 2.0 * c1 + c2;
    let c = c1 - p0;
    let mut eval = |t: f64| {
        if t > 0.0 && t < 1.0 {
            let mt = 1.0 - t;
            let v =
                mt.powi(3) * p0 + 3.0 * mt * mt * t * c1 + 3.0 * mt * t * t * c2 + t.powi(3) * p3;
            if v.is_finite() {
                *lo = lo.min(v);
                *hi = hi.max(v);
            }
        }
    };
    if a.abs() < 1e-12 {
        if b.abs() > 1e-12 {
            eval(-c / (2.0 * b));
        }
    } else {
        let disc = b * b - a * c;
        if disc >= 0.0 {
            let s = disc.sqrt();
            eval((-b + s) / a);
            eval((-b - s) / a);
        }
    }
}

pub(crate) fn parse_hex_rgba(hex_str: &str) -> Option<[f64; 4]> {
    let s = hex_str.trim().strip_prefix('#').unwrap_or(hex_str.trim());
    if !s.is_ascii() {
        return None;
    }
    let bytes = hex::decode(s).ok()?;
    let (r, g, b, a) = match bytes.as_slice() {
        [r, g, b] => (*r, *g, *b, 255u8),
        [r, g, b, a] => (*r, *g, *b, *a),
        _ => return None,
    };
    Some([
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        f64::from(a) / 255.0,
    ])
}

pub(crate) fn parse_hex_solid_paint(hex_str: &str) -> Option<Val> {
    let [r, g, b, a] = parse_hex_rgba(hex_str)?;
    Some(Val::Obj(Obj::from([
        ("type", Val::Enum(intern("SOLID"))),
        ("visible", Val::Bool(true)),
        ("opacity", Val::Float(a)),
        ("blendMode", Val::Enum(intern("NORMAL"))),
        (
            "color",
            Val::Obj(Obj::from([
                ("r", Val::Float(r)),
                ("g", Val::Float(g)),
                ("b", Val::Float(b)),
                ("a", Val::Float(1.0)),
            ])),
        ),
    ])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_commands_roundtrip_exact() {
        let cmds = rounded_rect_commands(120.0, 60.0, [8.0, 12.0, 4.0, 0.0], 0.6);
        let bytes = encode_path_commands(&cmds);
        let decoded = decode_path_commands(&bytes).expect("decode");
        assert_eq!(decoded, cmds);
    }

    #[test]
    fn centered_rotation_preserves_scale_shear_and_reflection() {
        use crate::edit::space::Xform;

        let old = Xform {
            m00: 2.0,
            m01: 1.0,
            m02: 10.0,
            m10: 0.0,
            m11: -3.0,
            m12: 20.0,
        };
        let pivot = (4.0, 3.0);
        let rotated = rotate_transform(Some(&old.to_val()), 90.0, pivot).unwrap();
        let new = Xform::of(&Val::Obj(Obj::from([("transform", rotated)])));
        let (x, y) = old.apply(pivot);
        let (nx, ny) = new.apply(pivot);
        assert!((x - nx).abs() < 1e-6 && (y - ny).abs() < 1e-6);
        for (v, expected) in [
            (new.m00, 0.0),
            (new.m10, 2.0),
            (new.m01, 3.0),
            (new.m11, 1.0),
        ] {
            assert!((v - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn all_five_constraint_modes_behave_as_figma_specifies() {
        assert_eq!(
            solve_1d_constraint("MIN", 200.0, 300.0, 20.0, 50.0),
            (20.0, 50.0)
        );
        assert_eq!(
            solve_1d_constraint("MAX", 200.0, 300.0, 130.0, 50.0),
            (230.0, 50.0)
        );
        assert_eq!(
            solve_1d_constraint("CENTER", 200.0, 300.0, 75.0, 50.0),
            (125.0, 50.0)
        );
        assert_eq!(
            solve_1d_constraint("STRETCH", 200.0, 300.0, 20.0, 160.0),
            (20.0, 260.0)
        );
        assert_eq!(
            solve_1d_constraint("SCALE", 200.0, 400.0, 30.0, 50.0),
            (60.0, 100.0)
        );
    }

    #[test]
    fn instance_derived_geometry_contract_across_edits_autolayout_and_explicit_patches() {
        use crate::edit::{EditOp, History, execute_edit_ops};

        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/structure.fig");
        let mut doc = Document::open(path).unwrap();
        let page = doc.pages[0];
        let mut history = History::new(30);

        let master = execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::CreateShape {
                id: None,
                kind: "FRAME".into(),
                parent: page,
                name: Some("Card".into()),
                x: 0.0,
                y: 0.0,
                width: 80.0,
                height: 40.0,
                corner_radius: 0.0,
                fill_hex: Some("#FF0000".into()),
                count: None,
                star_inner_scale: None,
            }],
            None,
            None,
            false,
        )
        .unwrap()
        .0
        .created_ids[0];
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::CreateComponent { frame: master }],
            None,
            None,
            false,
        )
        .unwrap();
        let inst = execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: master,
                parent: page,
                x: 0.0,
                y: 0.0,
            }],
            None,
            None,
            false,
        )
        .unwrap()
        .0
        .created_ids[0];

        let seed_geom = |doc: &mut Document, id: Guid| -> usize {
            let mut t = Txn::new("seed prebaked instance fillGeometry + strokeGeometry");
            let blob = doc.blobs.len();
            t.add_blobs
                .push(encode_path_commands(&rounded_rect_commands(
                    80.0, 40.0, [0.0; 4], 0.0,
                )));
            t.set_field(
                id,
                "fillGeometry",
                Val::Arr(vec![make_path_entry(blob, false)]),
            );
            t.set_field(
                id,
                "strokeGeometry",
                Val::Arr(vec![make_path_entry(blob, true)]),
            );
            doc.apply_txn(&t).unwrap();
            blob
        };

        // Non-shape edit preserves pre-baked fillGeometry.
        seed_geom(&mut doc, inst);
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetSolidFill {
                target: inst,
                hex: Some("#00FF00".into()),
            }],
            None,
            None,
            false,
        )
        .unwrap();
        assert!(
            doc.node(inst).unwrap().data.get("fillGeometry").is_some(),
            "fill-color edit needlessly dropped INSTANCE fillGeometry"
        );

        // Manual Resize drops stale fillGeometry and strokeGeometry.
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::Resize {
                target: inst,
                width: 140.0,
                height: 40.0,
            }],
            None,
            None,
            false,
        )
        .unwrap();
        assert!(doc.node(inst).unwrap().data.get("fillGeometry").is_none());
        assert!(doc.node(inst).unwrap().data.get("strokeGeometry").is_none());

        // SetCornerRadii drops stale fillGeometry and strokeGeometry.
        seed_geom(&mut doc, inst);
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetCornerRadii {
                target: inst,
                radii: [12.0, 8.0, 12.0, 8.0],
                smoothing: None,
            }],
            None,
            None,
            false,
        )
        .unwrap();
        assert!(doc.node(inst).unwrap().data.get("fillGeometry").is_none());
        assert!(doc.node(inst).unwrap().data.get("strokeGeometry").is_none());

        // PatchRaw changing size + cornerRadius WITHOUT fillGeometry drops stale fillGeometry.
        seed_geom(&mut doc, inst);
        let drop_op: EditOp = serde_json::from_value(serde_json::json!({
            "op": "patch_raw",
            "target": inst.to_string(),
            "set": {
                "size": { "x": 160.0, "y": 50.0 },
                "cornerRadius": 6.0
            }
        }))
        .unwrap();
        execute_edit_ops(&mut doc, &mut history, &[drop_op], None, None, false).unwrap();
        assert!(doc.node(inst).unwrap().data.get("fillGeometry").is_none());

        // PatchRaw supplying explicit authoritative fillGeometry (and strokeGeometry) preserves it.
        let seeded_blob = seed_geom(&mut doc, inst);
        let auth_op: EditOp = serde_json::from_value(serde_json::json!({
            "op": "patch_raw",
            "target": inst.to_string(),
            "set": {
                "size": { "x": 200.0, "y": 60.0 },
                "cornerRadius": 20.0,
                "fillGeometry": [{
                    "windingRule": "NONZERO",
                    "commandsBlob": seeded_blob,
                    "styleID": 0
                }],
                "strokeGeometry": [{
                    "windingRule": "ODD",
                    "commandsBlob": seeded_blob,
                    "styleID": 0
                }]
            }
        }))
        .unwrap();
        execute_edit_ops(&mut doc, &mut history, &[auth_op], None, None, false).unwrap();
        let data = &doc.node(inst).unwrap().data;
        assert_eq!(
            data.get("fillGeometry").unwrap().items()[0]
                .get("commandsBlob")
                .and_then(Val::as_u32),
            Some(seeded_blob as u32),
            "PatchRaw explicit authoritative fillGeometry was overwritten or dropped"
        );
        assert_eq!(
            data.get("strokeGeometry").unwrap().items()[0]
                .get("commandsBlob")
                .and_then(Val::as_u32),
            Some(seeded_blob as u32),
            "PatchRaw explicit authoritative strokeGeometry was overwritten or dropped"
        );

        // Direct apply_auto_layout_to_doc stretch also drops stale INSTANCE fillGeometry via shared owner.
        let stack = execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::CreateShape {
                id: None,
                kind: "FRAME".into(),
                parent: page,
                name: Some("AL".into()),
                x: 0.0,
                y: 100.0,
                width: 220.0,
                height: 60.0,
                corner_radius: 0.0,
                fill_hex: None,
                count: None,
                star_inner_scale: None,
            }],
            None,
            None,
            false,
        )
        .unwrap()
        .0
        .created_ids[0];
        let al_inst = execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: master,
                parent: stack,
                x: 0.0,
                y: 0.0,
            }],
            None,
            None,
            false,
        )
        .unwrap()
        .0
        .created_ids[0];
        seed_geom(&mut doc, al_inst);
        let mut prep = Txn::new("direct autolayout setup");
        prep.set_field(stack, "stackMode", Val::Enum(intern("HORIZONTAL")));
        prep.set_field(al_inst, "stackChildPrimaryGrow", Val::Float(1.0));
        doc.apply_txn(&prep).unwrap();
        crate::edit::autolayout::apply_auto_layout_to_doc(&mut doc, Some(stack)).unwrap();
        let stretched = &doc.node(al_inst).unwrap().data;
        assert_eq!(
            stretched.path(&["size", "x"]).and_then(Val::as_f32),
            Some(220.0)
        );
        assert!(
            stretched.get("fillGeometry").is_none(),
            "direct apply_auto_layout_to_doc left stale INSTANCE fillGeometry"
        );
    }
}
