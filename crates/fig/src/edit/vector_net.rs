//! Lossless `vectorNetworkBlob` codec and the boolean operation kinds (computed in
//! [`crate::edit::outline`]).

use kurbo::{CubicBez, Line, PathSeg, Point, Vec2};
use serde::{Deserialize, Serialize};

use crate::FigError;
use crate::edit::geometry::{PathCmd, cubic_extrema};

/// One vertex of a Figma `vectorNetworkBlob` (12 bytes: `u32` style, `f32` x, `f32` y).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorVertex {
    pub style: u32,
    pub x: f32,
    pub y: f32,
}

/// One segment of a Figma `vectorNetworkBlob` (28 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorSegment {
    pub style: u32,
    pub start: u32,
    pub tangent_start: (f32, f32),
    pub end: u32,
    pub tangent_end: (f32, f32),
}

/// One filled region of a Figma `vectorNetworkBlob`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VectorRegion {
    pub winding_nonzero: bool,
    pub style_id: u32,
    pub loops: Vec<Vec<u32>>,
}

/// Complete editable Figma Vector Network.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VectorNetwork {
    pub vertices: Vec<VectorVertex>,
    pub segments: Vec<VectorSegment>,
    pub regions: Vec<VectorRegion>,
}

impl VectorNetwork {
    /// A segment's path in network coordinates, including its two relative tangents.
    pub fn segment_path(&self, index: usize) -> Option<PathSeg> {
        let edge = self.segments.get(index)?;
        let start = self.vertices.get(edge.start as usize)?;
        let end = self.vertices.get(edge.end as usize)?;
        let p = Point::new(f64::from(start.x), f64::from(start.y));
        let q = Point::new(f64::from(end.x), f64::from(end.y));
        let tangent = |(x, y): (f32, f32)| Vec2::new(f64::from(x), f64::from(y));
        let a = tangent(edge.tangent_start);
        let b = tangent(edge.tangent_end);
        Some(if a == Vec2::ZERO && b == Vec2::ZERO {
            PathSeg::Line(Line::new(p, q))
        } else {
            PathSeg::Cubic(CubicBez::new(p, p + a, q + b, q))
        })
    }
}

/// Decodes a `vectorNetworkBlob` byte slice into a [`VectorNetwork`].
pub fn decode_vector_network(bytes: &[u8]) -> Option<VectorNetwork> {
    struct Cur<'a>(&'a [u8]);
    impl<'a> Cur<'a> {
        fn word(&mut self) -> Option<u32> {
            let (head, tail) = self.0.split_at_checked(4)?;
            self.0 = tail;
            Some(u32::from_le_bytes(head.try_into().ok()?))
        }
        fn float(&mut self) -> Option<f32> {
            let v = f32::from_bits(self.word()?);
            v.is_finite().then_some(v)
        }
        fn rem(&self) -> usize {
            self.0.len()
        }
    }

    let mut r = Cur(bytes);
    let v_count = usize::try_from(r.word()?).ok()?;
    let s_count = usize::try_from(r.word()?).ok()?;
    let r_count = usize::try_from(r.word()?).ok()?;
    // Minimum wire size per entry: vertex = 12 B, segment = 28 B, region header = 8 B (`packed` + `loop_count`).
    if v_count
        .checked_mul(12)?
        .checked_add(s_count.checked_mul(28)?)?
        .checked_add(r_count.checked_mul(8)?)?
        > r.rem()
    {
        return None;
    }

    let mut vertices = Vec::with_capacity(v_count);
    for _ in 0..v_count {
        vertices.push(VectorVertex {
            style: r.word()?,
            x: r.float()?,
            y: r.float()?,
        });
    }

    let mut segments = Vec::with_capacity(s_count);
    for _ in 0..s_count {
        let style = r.word()?;
        let start = r.word()?;
        let ax = r.float()?;
        let ay = r.float()?;
        let end = r.word()?;
        let bx = r.float()?;
        let by = r.float()?;
        if start as usize >= v_count || end as usize >= v_count {
            return None;
        }
        segments.push(VectorSegment {
            style,
            start,
            tangent_start: (ax, ay),
            end,
            tangent_end: (bx, by),
        });
    }

    let mut regions = Vec::with_capacity(r_count);
    for _ in 0..r_count {
        let packed = r.word()?;
        let loop_count = usize::try_from(r.word()?).ok()?;
        if loop_count.checked_mul(4)? > r.rem() {
            return None;
        }
        let mut loops = Vec::with_capacity(loop_count);
        for _ in 0..loop_count {
            let edge_count = usize::try_from(r.word()?).ok()?;
            if edge_count.checked_mul(4)? > r.rem() {
                return None;
            }
            let mut edges = Vec::with_capacity(edge_count);
            for _ in 0..edge_count {
                let idx = r.word()?;
                if idx as usize >= s_count {
                    return None;
                }
                edges.push(idx);
            }
            loops.push(edges);
        }
        regions.push(VectorRegion {
            winding_nonzero: (packed & 1) != 0,
            style_id: packed >> 1,
            loops,
        });
    }
    (r.rem() == 0).then_some(VectorNetwork {
        vertices,
        segments,
        regions,
    })
}

/// Validates `net` so its encoded `vectorNetworkBlob` always decodes cleanly and every region
/// loop forms a closed, finite path.
pub fn validate_vector_network(net: &VectorNetwork) -> Result<(), FigError> {
    u32::try_from(net.vertices.len())
        .map_err(|_| FigError::malformed("vector network has too many vertices"))?;
    u32::try_from(net.segments.len())
        .map_err(|_| FigError::malformed("vector network has too many segments"))?;
    u32::try_from(net.regions.len())
        .map_err(|_| FigError::malformed("vector network has too many regions"))?;

    for (i, v) in net.vertices.iter().enumerate() {
        if !v.x.is_finite() || !v.y.is_finite() {
            return Err(FigError::malformed(format!(
                "vector network vertex {i} has non-finite coordinates"
            )));
        }
    }

    let v_len = net.vertices.len();
    for (i, s) in net.segments.iter().enumerate() {
        let start = usize::try_from(s.start)
            .ok()
            .filter(|&idx| idx < v_len)
            .ok_or_else(|| {
                FigError::malformed(format!(
                    "vector network segment {i} start vertex {} out of range (len {v_len})",
                    s.start
                ))
            })?;
        let end = usize::try_from(s.end)
            .ok()
            .filter(|&idx| idx < v_len)
            .ok_or_else(|| {
                FigError::malformed(format!(
                    "vector network segment {i} end vertex {} out of range (len {v_len})",
                    s.end
                ))
            })?;
        if !s.tangent_start.0.is_finite()
            || !s.tangent_start.1.is_finite()
            || !s.tangent_end.0.is_finite()
            || !s.tangent_end.1.is_finite()
        {
            return Err(FigError::malformed(format!(
                "vector network segment {i} has non-finite tangent"
            )));
        }
        let p = net.vertices[start];
        let q = net.vertices[end];
        if !(p.x + s.tangent_start.0).is_finite()
            || !(p.y + s.tangent_start.1).is_finite()
            || !(q.x + s.tangent_end.0).is_finite()
            || !(q.y + s.tangent_end.1).is_finite()
        {
            return Err(FigError::malformed(format!(
                "vector network segment {i} control point overflows f32"
            )));
        }
    }

    let s_len = net.segments.len();
    for (ri, r) in net.regions.iter().enumerate() {
        if r.style_id > (u32::MAX >> 1) {
            return Err(FigError::malformed(format!(
                "vector network region {ri} style_id {} exceeds 31-bit field",
                r.style_id
            )));
        }
        if r.loops.is_empty() {
            return Err(FigError::malformed(format!(
                "vector network region {ri} has no loops"
            )));
        }
        u32::try_from(r.loops.len()).map_err(|_| {
            FigError::malformed(format!("vector network region {ri} has too many loops"))
        })?;
        for (li, lp) in r.loops.iter().enumerate() {
            u32::try_from(lp.len()).map_err(|_| {
                FigError::malformed(format!(
                    "vector network region {ri} loop {li} has too many edges"
                ))
            })?;
            if lp.is_empty() {
                return Err(FigError::malformed(format!(
                    "vector network region {ri} loop {li} is empty"
                )));
            }
            for &idx in lp {
                if usize::try_from(idx).ok().filter(|&i| i < s_len).is_none() {
                    return Err(FigError::malformed(format!(
                        "vector network region {ri} loop {li} segment {idx} out of range (len {s_len})"
                    )));
                }
            }
            if directed_loop_cmds(net, lp, false)
                .or_else(|| directed_loop_cmds(net, lp, true))
                .is_none()
            {
                return Err(FigError::malformed(format!(
                    "vector network region {ri} loop {li} is not a closed connected cycle"
                )));
            }
        }
    }
    Ok(())
}

/// Validates and encodes a [`VectorNetwork`] into Figma's binary `vectorNetworkBlob` format.
pub fn try_encode_vector_network(net: &VectorNetwork) -> Result<Vec<u8>, FigError> {
    validate_vector_network(net)?;
    Ok(encode_vector_network_unchecked(net))
}

/// Encodes an already-validated [`VectorNetwork`] into Figma's binary `vectorNetworkBlob` format.
fn encode_vector_network_unchecked(net: &VectorNetwork) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + net.vertices.len() * 12 + net.segments.len() * 28);
    let push_u32 = |buf: &mut Vec<u8>, v: u32| buf.extend_from_slice(&v.to_le_bytes());
    let push_f32 = |buf: &mut Vec<u8>, v: f32| buf.extend_from_slice(&v.to_le_bytes());

    push_u32(&mut out, net.vertices.len() as u32);
    push_u32(&mut out, net.segments.len() as u32);
    push_u32(&mut out, net.regions.len() as u32);

    for v in &net.vertices {
        push_u32(&mut out, v.style);
        push_f32(&mut out, v.x);
        push_f32(&mut out, v.y);
    }
    for s in &net.segments {
        push_u32(&mut out, s.style);
        push_u32(&mut out, s.start);
        push_f32(&mut out, s.tangent_start.0);
        push_f32(&mut out, s.tangent_start.1);
        push_u32(&mut out, s.end);
        push_f32(&mut out, s.tangent_end.0);
        push_f32(&mut out, s.tangent_end.1);
    }
    for r in &net.regions {
        let packed = (r.style_id << 1) | u32::from(r.winding_nonzero);
        push_u32(&mut out, packed);
        push_u32(&mut out, r.loops.len() as u32);
        for lp in &r.loops {
            push_u32(&mut out, lp.len() as u32);
            for &idx in lp {
                push_u32(&mut out, idx);
            }
        }
    }
    out
}

/// One filled region outline extracted from a [`VectorNetwork`], keeping its winding rule
/// and `style_id` (index into `vectorData.styleOverrideTable`, `0` = node fill).
#[derive(Clone, Debug, PartialEq)]
pub struct VectorFillPath {
    pub cmds: Vec<PathCmd>,
    pub even_odd: bool,
    pub style_id: u32,
}

/// Converts [`VectorNetwork`] regions into `(PathCmds, even_odd)` outlines for `fillGeometry`.
pub fn network_to_fill_paths(net: &VectorNetwork) -> Vec<(Vec<PathCmd>, bool)> {
    network_to_styled_fill_paths(net)
        .into_iter()
        .map(|p| (p.cmds, p.even_odd))
        .collect()
}

/// Converts [`VectorNetwork`] regions into filled outlines preserving winding rule and `style_id`.
pub fn network_to_styled_fill_paths(net: &VectorNetwork) -> Vec<VectorFillPath> {
    let mut out = Vec::new();
    for region in &net.regions {
        let mut cmds = Vec::new();
        let mut ok = true;
        for lp in &region.loops {
            if let Some(loop_cmds) =
                directed_loop_cmds(net, lp, false).or_else(|| directed_loop_cmds(net, lp, true))
            {
                cmds.extend(loop_cmds);
            } else {
                ok = false;
                break;
            }
        }
        if ok && !cmds.is_empty() {
            out.push(VectorFillPath {
                cmds,
                even_odd: !region.winding_nonzero,
                style_id: region.style_id,
            });
        }
    }
    out
}

/// Computes exact axis-aligned bounds `(min_x, min_y, max_x, max_y)` of `net`, including cubic
/// Bezier extrema of curved segments.
pub fn network_bounds(net: &VectorNetwork) -> Option<(f64, f64, f64, f64)> {
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut any = false;
    for v in &net.vertices {
        let (x, y) = (f64::from(v.x), f64::from(v.y));
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            any = true;
        }
    }
    for s in &net.segments {
        if s.tangent_start == (0.0, 0.0) && s.tangent_end == (0.0, 0.0) {
            continue;
        }
        let Some(p) = net.vertices.get(s.start as usize) else {
            continue;
        };
        let Some(q) = net.vertices.get(s.end as usize) else {
            continue;
        };
        let (px, py) = (f64::from(p.x), f64::from(p.y));
        let (qx, qy) = (f64::from(q.x), f64::from(q.y));
        let (c1x, c1y) = (
            px + f64::from(s.tangent_start.0),
            py + f64::from(s.tangent_start.1),
        );
        let (c2x, c2y) = (
            qx + f64::from(s.tangent_end.0),
            qy + f64::from(s.tangent_end.1),
        );
        cubic_extrema(px, c1x, c2x, qx, &mut min_x, &mut max_x);
        cubic_extrema(py, c1y, c2y, qy, &mut min_y, &mut max_y);
    }
    (any && min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite())
        .then_some((min_x, min_y, max_x, max_y))
}

fn directed_loop_cmds(
    net: &VectorNetwork,
    edges: &[u32],
    reverse_first: bool,
) -> Option<Vec<PathCmd>> {
    let first = net.segments.get(*edges.first()? as usize)?;
    let start_v = if reverse_first {
        first.end
    } else {
        first.start
    };
    let mut cur = start_v;
    let v0 = net.vertices.get(cur as usize)?;
    let mut cmds = vec![PathCmd::MoveTo(v0.x, v0.y)];
    for &eidx in edges {
        let seg = net.segments.get(eidx as usize)?;
        let (next_v, ta, tb) = if seg.start == cur {
            (seg.end, seg.tangent_start, seg.tangent_end)
        } else if seg.end == cur {
            (seg.start, seg.tangent_end, seg.tangent_start)
        } else {
            return None;
        };
        let p = net.vertices.get(cur as usize)?;
        let q = net.vertices.get(next_v as usize)?;
        if ta == (0.0, 0.0) && tb == (0.0, 0.0) {
            cmds.push(PathCmd::LineTo(q.x, q.y));
        } else {
            cmds.push(PathCmd::CubicTo(
                p.x + ta.0,
                p.y + ta.1,
                q.x + tb.0,
                q.y + tb.1,
                q.x,
                q.y,
            ));
        }
        cur = next_v;
    }
    if cur != start_v {
        return None;
    }
    cmds.push(PathCmd::Close);
    Some(cmds)
}

/// 2D Boolean operation kind matching Figma `BooleanOperation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BooleanOp {
    Union,
    Subtract,
    Intersect,
    Exclude,
}

impl BooleanOp {
    pub fn from_figma_name(s: &str) -> Option<Self> {
        match s {
            "UNION" => Some(Self::Union),
            "SUBTRACT" => Some(Self::Subtract),
            "INTERSECT" => Some(Self::Intersect),
            "EXCLUDE" | "XOR" => Some(Self::Exclude),
            _ => None,
        }
    }

    pub fn figma_name(self) -> &'static str {
        match self {
            Self::Union => "UNION",
            Self::Subtract => "SUBTRACT",
            Self::Intersect => "INTERSECT",
            // The file format's name (Figma's panel says Exclude).
            Self::Exclude => "XOR",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_network_roundtrips_byte_for_byte() {
        let net = VectorNetwork {
            vertices: vec![
                VectorVertex {
                    style: 0,
                    x: 0.0,
                    y: 0.0,
                },
                VectorVertex {
                    style: 0,
                    x: 100.0,
                    y: 0.0,
                },
                VectorVertex {
                    style: 0,
                    x: 50.0,
                    y: 80.0,
                },
            ],
            segments: vec![
                VectorSegment {
                    style: 0,
                    start: 0,
                    tangent_start: (0.0, 0.0),
                    end: 1,
                    tangent_end: (0.0, 0.0),
                },
                VectorSegment {
                    style: 0,
                    start: 1,
                    tangent_start: (0.0, 0.0),
                    end: 2,
                    tangent_end: (0.0, 0.0),
                },
                VectorSegment {
                    style: 0,
                    start: 2,
                    tangent_start: (0.0, 0.0),
                    end: 0,
                    tangent_end: (0.0, 0.0),
                },
            ],
            regions: vec![VectorRegion {
                winding_nonzero: true,
                style_id: 0,
                loops: vec![vec![0, 1, 2]],
            }],
        };
        let bytes = try_encode_vector_network(&net).expect("encode");
        let decoded = decode_vector_network(&bytes).expect("decode");
        assert_eq!(decoded, net);
        assert_eq!(
            try_encode_vector_network(&decoded).expect("re-encode"),
            bytes
        );
    }

    fn contour_signed_areas(cmds: &[PathCmd]) -> Vec<f64> {
        let ring_area = |ring: &[(f64, f64)]| -> f64 {
            let mut sum = 0.0;
            for i in 0..ring.len() {
                let (x0, y0) = ring[i];
                let (x1, y1) = ring[(i + 1) % ring.len()];
                sum += x0 * y1 - x1 * y0;
            }
            sum * 0.5
        };
        let mut areas = Vec::new();
        let mut cur: Vec<(f64, f64)> = Vec::new();
        for &cmd in cmds {
            match cmd {
                PathCmd::MoveTo(x, y) => {
                    if cur.len() >= 3 {
                        areas.push(ring_area(&cur));
                    }
                    cur.clear();
                    cur.push((f64::from(x), f64::from(y)));
                }
                PathCmd::LineTo(x, y)
                | PathCmd::QuadTo(_, _, x, y)
                | PathCmd::CubicTo(_, _, _, _, x, y) => {
                    cur.push((f64::from(x), f64::from(y)));
                }
                PathCmd::Close => {
                    if cur.len() >= 3 {
                        areas.push(ring_area(&cur));
                    }
                    cur.clear();
                }
            }
        }
        if cur.len() >= 3 {
            areas.push(ring_area(&cur));
        }
        areas
    }

    #[test]
    fn boolean_union_subtract_intersect_produce_closed_loops() {
        use crate::edit::geometry::rounded_rect_commands;
        use crate::edit::outline::{combine, from_bez, to_bez};

        let a = rounded_rect_commands(100.0, 100.0, [0.0; 4], 0.0);
        let mut b = rounded_rect_commands(100.0, 100.0, [0.0; 4], 0.0);
        for cmd in &mut b {
            match cmd {
                PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => {
                    *x += 50.0;
                    *y += 50.0;
                }
                _ => {}
            }
        }

        assert_eq!(
            BooleanOp::from_figma_name("EXCLUDE"),
            Some(BooleanOp::Exclude)
        );
        assert_eq!(BooleanOp::from_figma_name("XOR"), Some(BooleanOp::Exclude));
        assert_eq!(BooleanOp::from_figma_name("UNKNOWN"), None);

        for (op, expected_area, expected_loops) in [
            (BooleanOp::Union, 17_500.0, 1usize),
            (BooleanOp::Subtract, 7_500.0, 1),
            (BooleanOp::Intersect, 2_500.0, 1),
            (BooleanOp::Exclude, 15_000.0, 2),
        ] {
            assert_eq!(BooleanOp::from_figma_name(op.figma_name()), Some(op));
            let res =
                from_bez(&combine(op, &[to_bez(&a), to_bez(&b)]).expect("combine closed paths"));
            assert!(!res.is_empty(), "{op:?} produced empty output");
            assert_eq!(res.last(), Some(&PathCmd::Close));
            let areas = contour_signed_areas(&res);
            assert_eq!(areas.len(), expected_loops, "{op:?} loop count: {areas:?}");
            assert!(
                areas.iter().all(|&area| area > 0.0),
                "{op:?} outer contours must have positive signed area: {areas:?}"
            );
            let signed_sum: f64 = areas.iter().sum();
            let unsigned_sum: f64 = areas.iter().map(|area| area.abs()).sum();
            assert!(
                (signed_sum - expected_area).abs() < 1e-2
                    && (unsigned_sum - expected_area).abs() < 1e-2,
                "{op:?} area mismatch: expected {expected_area}, got signed={signed_sum} unsigned={unsigned_sum} ({areas:?})"
            );
        }
    }

    #[test]
    fn decode_rejects_huge_region_count_without_allocating() {
        for counts in [
            [u32::MAX, 0, 0],
            [0, u32::MAX, 0],
            [0, 0, u32::MAX],
            [u32::MAX, u32::MAX, u32::MAX],
        ] {
            let mut blob = Vec::with_capacity(12);
            for count in counts {
                blob.extend_from_slice(&count.to_le_bytes());
            }
            assert!(
                decode_vector_network(&blob).is_none(),
                "12-byte blob with header counts {counts:?} must fail cleanly"
            );
        }
    }
}
