//! The Pencil's simplification and curve fitting, on paths built in the test.

use std::f32::consts::TAU;

use egui::{pos2, vec2};

use super::*;

/// A circle of radius 100 around (100, 100), 360 samples one degree apart.
fn circle() -> Vec<Pos2> {
    (0..=360)
        .map(|i| {
            let a = i as f32 * TAU / 360.0;
            pos2(100.0 + 100.0 * a.cos(), 100.0 + 100.0 * a.sin())
        })
        .collect()
}

/// Dense points along the curves of `net`: 200 per segment, in page units.
fn sample(net: &VectorNetwork) -> Vec<Pos2> {
    let mut out = Vec::new();
    for s in &net.segments {
        let a = net.vertices[s.start as usize];
        let b = net.vertices[s.end as usize];
        let p0 = vec2(a.x, a.y);
        let p1 = p0 + vec2(s.tangent_start.0, s.tangent_start.1);
        let p3 = vec2(b.x, b.y);
        let p2 = p3 + vec2(s.tangent_end.0, s.tangent_end.1);
        for k in 0..=200 {
            let t = k as f32 / 200.0;
            let u = 1.0 - t;
            let p = p0 * (u * u * u)
                + p1 * (3.0 * u * u * t)
                + p2 * (3.0 * u * t * t)
                + p3 * (t * t * t);
            out.push(pos2(p.x, p.y));
        }
    }
    out
}

/// The farthest any of `input` is from the nearest of `curve`'s sample points.
fn worst_gap(input: &[Pos2], curve: &[Pos2]) -> f32 {
    input
        .iter()
        .map(|p| {
            curve
                .iter()
                .map(|c| p.distance(*c))
                .fold(f32::MAX, f32::min)
        })
        .fold(0.0, f32::max)
}

fn assert_close(a: (f32, f32), b: (f32, f32)) {
    assert!(
        (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4,
        "{a:?} != {b:?}"
    );
}

#[test]
fn simplify_drops_jitter_and_keeps_the_endpoints() {
    // A straight run with ±0.2 jitter: a 0.5 tolerance keeps only its two ends.
    let input: Vec<Pos2> = (0..=100)
        .map(|i| pos2(i as f32, ((i * 7) % 5) as f32 * 0.1 - 0.2))
        .collect();
    assert_eq!(simplify(&input, 0.5), vec![input[0], input[100]]);
}

#[test]
fn simplify_reduces_a_circle_and_stays_within_tolerance() {
    let input = circle();
    let out = simplify(&input, 0.5);
    assert!(
        out.len() < 60,
        "{} points left of {}",
        out.len(),
        input.len()
    );
    assert_eq!(out.first(), input.first());
    assert_eq!(out.last(), input.last());
    // Every input point lies within the tolerance of the simplified polyline.
    let worst = input
        .iter()
        .map(|p| {
            out.windows(2)
                .map(|w| distance_to_segment(*p, w[0], w[1]))
                .fold(f32::MAX, f32::min)
        })
        .fold(0.0, f32::max);
    assert!(worst <= 0.5 + 1e-3, "worst {worst}");
}

#[test]
fn a_short_input_is_returned_as_is() {
    let two = vec![pos2(0.0, 0.0), pos2(5.0, 5.0)];
    assert_eq!(simplify(&two, 0.5), two);
}

#[test]
fn the_fitted_curve_is_open_and_passes_near_every_input_point() {
    let input = circle();
    let simplified = simplify(&input, 0.5);
    let net = network(&simplified);
    assert_eq!(net.vertices.len(), simplified.len());
    assert_eq!(net.segments.len(), simplified.len() - 1);
    assert!(net.regions.is_empty(), "an open stroke has no region");
    let gap = worst_gap(&input, &sample(&net));
    assert!(gap < 1.0, "curve strays {gap} from the input");
}

#[test]
fn the_fitted_handles_follow_catmull_rom_and_the_ends_repeat_their_neighbour() {
    let p = [
        pos2(0.0, 0.0),
        pos2(10.0, 30.0),
        pos2(40.0, 20.0),
        pos2(60.0, 60.0),
    ];
    let net = network(&p);
    for (v, q) in net.vertices.iter().zip(p) {
        assert_eq!((v.x, v.y), (q.x, q.y));
    }
    // The first segment has no point before its start, so that point is repeated.
    let first = &net.segments[0];
    assert_close(first.tangent_start, (10.0 / 6.0, 30.0 / 6.0));
    assert_close(first.tangent_end, (-40.0 / 6.0, -20.0 / 6.0));
    // The last segment has no point after its end.
    let last = &net.segments[2];
    assert_close(last.tangent_start, (50.0 / 6.0, 30.0 / 6.0));
    assert_close(last.tangent_end, (-20.0 / 6.0, -40.0 / 6.0));
}

#[test]
fn fewer_than_two_points_make_a_network_with_no_segments() {
    let net = network(&[pos2(3.0, 4.0)]);
    assert_eq!(net.vertices.len(), 1);
    assert!(net.segments.is_empty());
}
