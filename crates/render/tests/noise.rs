//! Noise and texture effects draw a seeded speck pattern over the fill, clipped to the shape;
//! glass needs the backdrop and stays counted as skipped.
mod common;
use common::*;
use figstudio_fig::{Document, Val};
use figstudio_render::{Renderer, Viewport};
use vello_cpu::kurbo::Affine;

fn colour(a: f64) -> Val {
    obj(&[
        ("r", Val::Float(0.0)),
        ("g", Val::Float(0.0)),
        ("b", Val::Float(0.0)),
        ("a", Val::Float(a)),
    ])
}

/// A `NOISE` or `GRAIN` effect as the file stores it (`GRAIN` has no density or noise type).
fn speckle(kind: &str, seed: i64, density: Option<f64>, blend: &str) -> Val {
    let mut fields = vec![
        ("type", Val::Str(kind.into())),
        ("visible", Val::Bool(true)),
        ("blendMode", Val::Str(blend.into())),
        ("color", colour(1.0)),
        (
            "noiseSize",
            obj(&[("x", Val::Float(2.0)), ("y", Val::Float(2.0))]),
        ),
        ("seed", Val::Int(seed)),
        ("opacity", Val::Float(1.0)),
    ];
    if let Some(density) = density {
        fields.push(("density", Val::Float(density)));
        fields.push(("noiseType", Val::Str("MONOTONE".into())));
    }
    obj(&fields)
}

/// A white 40x40 rectangle at (20,20) with the given effects.
fn with_effects(effects: Vec<Val>) -> Document {
    let mut rect = node(2, 1, "RECTANGLE");
    rect.data.set(
        "transform",
        obj(&[("m02", Val::Float(20.0)), ("m12", Val::Float(20.0))]),
    );
    rect.data.set("fillPaints", paint(1.0, 1.0, 1.0));
    rect.data.set("effects", Val::Arr(effects));
    document(vec![node(1, 0, "CANVAS"), rect])
}

fn render(doc: &Document) -> (Vec<u8>, figstudio_render::Stats) {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    let frame = renderer.render(
        doc,
        id(1),
        &Viewport {
            width: 80,
            height: 80,
            transform: Affine::IDENTITY,
            background: None,
        },
    );
    (frame.pixmap.data_as_u8_slice().to_vec(), frame.stats)
}

#[test]
fn noise_draws_seeded_specks_over_the_fill_the_same_on_every_render() {
    let doc = with_effects(vec![speckle("NOISE", 7, Some(0.5), "NORMAL")]);
    let (first, stats) = render(&doc);
    let (second, _) = render(&doc);
    assert_eq!(
        first, second,
        "a seeded noise renders the same bytes every time"
    );
    let (plain, _) = render(&with_effects(vec![]));
    assert_ne!(
        first, plain,
        "noise is drawn over the white fill, not skipped"
    );
    let changed = first
        .chunks(4)
        .zip(plain.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > 400,
        "about half the specks of the 40x40 shape change pixels ({changed})"
    );
    assert_eq!(stats.skipped_effects, 0);
    assert_eq!(
        stats.approximated_effects, 1,
        "the speck pattern is not Figma's exact noise, so the effect is counted"
    );
    // The noise stays inside the 40x40 shape at (20,20): the canvas outside it is untouched.
    assert_eq!(pixel(&first, 5, 5), pixel(&plain, 5, 5));
    assert_eq!(pixel(&first, 75, 75), pixel(&plain, 75, 75));
}

#[test]
fn noise_seed_changes_the_speck_pattern() {
    let (seven, _) = render(&with_effects(vec![speckle(
        "NOISE",
        7,
        Some(0.5),
        "NORMAL",
    )]));
    let (eight, _) = render(&with_effects(vec![speckle(
        "NOISE",
        8,
        Some(0.5),
        "NORMAL",
    )]));
    assert_ne!(seven, eight);
}

#[test]
fn texture_grain_draws_a_seeded_overlay_and_is_counted_approximate() {
    let doc = with_effects(vec![speckle("GRAIN", 3426, None, "NORMAL")]);
    let (first, stats) = render(&doc);
    let (second, _) = render(&doc);
    assert_eq!(first, second);
    let (plain, _) = render(&with_effects(vec![]));
    assert_ne!(first, plain, "grain is drawn, not skipped");
    assert_eq!(stats.skipped_effects, 0);
    assert_eq!(stats.approximated_effects, 1);
}

#[test]
fn noise_blend_mode_changes_how_the_specks_composite() {
    // Black specks over white: NORMAL darkens them, DIFFERENCE leaves white unchanged.
    let (normal, _) = render(&with_effects(vec![speckle(
        "NOISE",
        7,
        Some(0.5),
        "NORMAL",
    )]));
    let (difference, _) = render(&with_effects(vec![speckle(
        "NOISE",
        7,
        Some(0.5),
        "DIFFERENCE",
    )]));
    let (plain, _) = render(&with_effects(vec![]));
    assert_ne!(normal, plain);
    assert_eq!(
        difference, plain,
        "a black speck under DIFFERENCE changes nothing"
    );
}

#[test]
fn glass_needs_the_backdrop_so_it_is_counted_and_not_drawn() {
    let glass = obj(&[
        ("type", Val::Str("GLASS".into())),
        ("visible", Val::Bool(true)),
        ("blendMode", Val::Str("NORMAL".into())),
    ]);
    let (px, stats) = render(&with_effects(vec![glass]));
    let (plain, _) = render(&with_effects(vec![]));
    assert_eq!(px, plain);
    assert_eq!(stats.skipped_effects, 1);
}
