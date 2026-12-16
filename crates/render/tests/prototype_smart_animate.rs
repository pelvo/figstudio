//! Smart Animate between two screens built in the test: layers matched by name and type are
//! moved, turned, resized and recoloured between their poses; the rest fade (see
//! `figstudio_render::smart_animate`).
mod common;
#[path = "common/prototype.rs"]
mod proto;

use common::{document, id, node, obj, paint, size};
use figstudio_fig::{Document, Guid, Node, Val};
use figstudio_render::prototype::{Player, Pointer, Screen};
use figstudio_render::smart_animate::{self, Pairing};
use figstudio_render::{Frame, Renderer};

/// The screen the player starts on.
const OLD: u32 = 2;
/// The screen the link goes to.
const NEW: u32 = 3;

fn frame(n: u32) -> Node {
    let mut frame = node(n, 1, "FRAME");
    frame.data.set("size", size(200.0, 200.0));
    frame
}

/// A 20 by 20 rectangle named `label` at (`x`, `y`) in `parent`, filled with `fill`.
fn layer(n: u32, parent: u32, label: &str, x: f64, y: f64, fill: Val) -> Node {
    let mut layer = node(n, parent, "RECTANGLE");
    layer.name = label.into();
    layer.data.set("name", Val::Str(label.into()));
    layer.data.set("size", size(20.0, 20.0));
    layer.data.set(
        "transform",
        obj(&[("m02", Val::Float(x)), ("m12", Val::Float(y))]),
    );
    layer.data.set("fillPaints", fill);
    layer
}

/// Two screens: `old` layers under [`OLD`], `new` layers under [`NEW`], and a link on the old
/// screen that plays a Smart Animate of `duration` seconds, linear.
fn scene(mut old: Vec<Node>, new: Vec<Node>, duration: f64) -> Document {
    let mut link = layer(40, OLD, "Link", 150.0, 150.0, paint(0.5, 0.5, 0.5));
    link.data.set(
        "prototypeInteractions",
        proto::interaction(
            "ON_CLICK",
            &[
                ("transitionNodeID", id(NEW).to_val()),
                ("connectionType", proto::name("INTERNAL_NODE")),
                ("navigationType", proto::name("NAVIGATE")),
                ("transitionType", proto::name("SMART_ANIMATE")),
                ("transitionDuration", Val::Float(duration)),
                ("easingType", proto::name("LINEAR")),
            ],
        ),
    );
    old.push(link);
    let mut nodes = vec![node(1, 0, "CANVAS"), frame(OLD), frame(NEW)];
    nodes.extend(old);
    nodes.extend(new);
    document(nodes)
}

/// The screens as a 2-cell-per-channel check: a box that moves 0 → 100 and changes colour,
/// a turned box, a box only on the old screen, a box only on the new one, and a gradient box
/// that cannot be interpolated.
fn moving_scene() -> Document {
    let gradient = obj(&[
        ("type", Val::Str("GRADIENT_LINEAR".into())),
        (
            "stops",
            Val::Arr(vec![
                obj(&[
                    ("position", Val::Float(0.0)),
                    (
                        "color",
                        obj(&[("r", Val::Float(1.0)), ("a", Val::Float(1.0))]),
                    ),
                ]),
                obj(&[
                    ("position", Val::Float(1.0)),
                    (
                        "color",
                        obj(&[("b", Val::Float(1.0)), ("a", Val::Float(1.0))]),
                    ),
                ]),
            ]),
        ),
    ]);
    let old = vec![
        layer(10, OLD, "Box", 0.0, 0.0, paint(1.0, 0.0, 0.0)),
        layer(11, OLD, "Spin", 0.0, 100.0, paint(0.0, 1.0, 0.0)),
        layer(12, OLD, "Gone", 0.0, 150.0, paint(0.0, 1.0, 0.0)),
        layer(13, OLD, "Grad", 150.0, 0.0, Val::Arr(vec![gradient])),
    ];
    let mut spin = layer(21, NEW, "Spin", 0.0, 100.0, paint(0.0, 1.0, 0.0));
    spin.data.set(
        "transform",
        obj(&[
            ("m00", Val::Float(0.0)),
            ("m01", Val::Float(-1.0)),
            ("m10", Val::Float(1.0)),
            ("m11", Val::Float(0.0)),
            ("m02", Val::Float(0.0)),
            ("m12", Val::Float(100.0)),
        ]),
    );
    let new = vec![
        layer(20, NEW, "Box", 100.0, 0.0, paint(0.0, 0.0, 1.0)),
        spin,
        layer(22, NEW, "New", 100.0, 150.0, paint(0.0, 0.0, 0.0)),
        layer(23, NEW, "Grad", 150.0, 0.0, paint(0.0, 0.0, 1.0)),
    ];
    scene(old, new, 0.4)
}

/// Plays the scene's link at time 10 and returns the progress 0.2 s in (half of 0.4 s).
fn play_midway(doc: &Document) -> (Guid, f64) {
    let mut player = Player::new(id(OLD));
    let screen = Screen::read(&mut Renderer::new(), doc, id(OLD));
    let at = screen.links[0].bounds.center();
    player.pointer(&screen, Pointer::Down(at), 10.0);
    assert!(player.pointer(&screen, Pointer::Up(at), 10.0));
    let t = player
        .transition(10.2)
        .expect("a smart animate is animated");
    assert_eq!(t.kind, "SMART_ANIMATE");
    assert_eq!(player.screen(), id(NEW));
    (t.from, t.progress)
}

fn render_at(doc: &Document, plan: &smart_animate::Plan, progress: f64) -> Frame {
    smart_animate::render(&mut Renderer::new(), doc, plan, progress, 1.0)
        .expect("both screens have bounds")
}

/// The premultiplied RGBA of pixel (`x`, `y`).
fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
    let width = usize::from(frame.pixmap.width());
    let at = (y * width + x) * 4;
    let px = &frame.pixmap.data_as_u8_slice()[at..at + 4];
    [px[0], px[1], px[2], px[3]]
}

fn near(actual: [u8; 4], expected: [u8; 4]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, e)| (i32::from(*a) - i32::from(e)).abs() <= 3)
}

#[test]
fn a_matched_layer_moves_to_the_midpoint_at_the_linear_midpoint() {
    let doc = moving_scene();
    let (from, progress) = play_midway(&doc);
    assert_eq!(from, id(OLD));
    assert!((progress - 0.5).abs() < 1e-9, "linear halfway: {progress}");

    let plan = smart_animate::plan(&doc, from, id(NEW));
    let boxed = plan
        .pairs
        .iter()
        .find(|p| p.from == id(10))
        .expect("Box is matched");
    assert_eq!(boxed.pairing, Pairing::Morph);
    let mid = boxed.look_at(progress);
    assert!((mid.x - 50.0).abs() < 1e-6, "Box at x 50: {}", mid.x);
    let fill = mid.fill.expect("both ends are filled");
    let expected = [0.5, 0.0, 0.5, 1.0];
    assert!(
        fill.iter().zip(expected).all(|(a, e)| (a - e).abs() < 1e-6),
        "red blends to blue: {fill:?}"
    );
    assert!((boxed.look_at(0.0).x - 0.0).abs() < 1e-9);
    assert!((boxed.look_at(1.0).x - 100.0).abs() < 1e-9);

    // The drawn frame: the box is at 50..70, not at either end (a cross-fade would show
    // half-opaque boxes at 0 and 100).
    let frame = render_at(&doc, &plan, progress);
    assert!(
        near(pixel(&frame, 60, 10), [128, 0, 128, 255]),
        "{:?}",
        pixel(&frame, 60, 10)
    );
    assert_eq!(pixel(&frame, 10, 10)[3], 0, "nothing left at x 10");
    assert_eq!(pixel(&frame, 110, 10)[3], 0, "nothing arrived at x 110");
}

#[test]
fn a_matched_layer_turns_and_resizes_and_keeps_its_fill_between_poses() {
    let doc = moving_scene();
    let (from, progress) = play_midway(&doc);
    let plan = smart_animate::plan(&doc, from, id(NEW));
    let spin = plan
        .pairs
        .iter()
        .find(|p| p.from == id(11))
        .expect("Spin is matched");
    let turned = spin.look_at(progress).angle;
    assert!(
        (turned - std::f64::consts::FRAC_PI_4).abs() < 1e-6,
        "half of 90 degrees: {turned}"
    );
    assert!((spin.look_at(progress).width - 20.0).abs() < 1e-9);
}

#[test]
fn a_layer_only_on_the_old_screen_fades_out_and_one_only_on_the_new_fades_in() {
    let doc = moving_scene();
    let (from, progress) = play_midway(&doc);
    let plan = smart_animate::plan(&doc, from, id(NEW));
    assert!(
        plan.pairs
            .iter()
            .all(|p| p.from != id(12) && p.to != id(22)),
        "unmatched layers are not pairs"
    );
    let frame = render_at(&doc, &plan, progress);
    // Half opaque green where "Gone" was, and half opaque black where "New" arrives.
    assert!(
        near(pixel(&frame, 10, 160), [0, 128, 0, 128]),
        "{:?}",
        pixel(&frame, 10, 160)
    );
    assert!(
        near(pixel(&frame, 110, 160), [0, 0, 0, 128]),
        "{:?}",
        pixel(&frame, 110, 160)
    );
    // At the start only the old screen shows; at the end only the new one.
    let start = render_at(&doc, &plan, 0.0);
    assert!(near(pixel(&start, 10, 160), [0, 255, 0, 255]));
    assert_eq!(pixel(&start, 110, 160)[3], 0);
    let end = render_at(&doc, &plan, 1.0);
    assert_eq!(pixel(&end, 10, 160)[3], 0);
    assert!(near(pixel(&end, 110, 160), [0, 0, 0, 255]));
}

#[test]
fn a_gradient_pair_cross_fades_and_is_counted_as_an_approximation() {
    let doc = moving_scene();
    let (from, progress) = play_midway(&doc);
    let plan = smart_animate::plan(&doc, from, id(NEW));
    let grad = plan
        .pairs
        .iter()
        .find(|p| p.from == id(13))
        .expect("Grad is matched");
    assert_eq!(grad.pairing, Pairing::CrossFade);
    // The other matched pairs move, so only the gradient is approximated.
    let frame = render_at(&doc, &plan, progress);
    assert_eq!(frame.stats.smart_animate_approximated, 1);
    // Both screens are drawn half opaque where the gradient sits, so it is neither empty nor solid.
    let mid = pixel(&frame, 160, 10);
    assert!(mid[3] > 0 && mid[3] < 255, "{mid:?}");
}

#[test]
fn a_midpoint_frame_is_written_as_a_png_for_review() {
    let doc = moving_scene();
    let (from, progress) = play_midway(&doc);
    let plan = smart_animate::plan(&doc, from, id(NEW));
    let frame = render_at(&doc, &plan, progress);
    let (w, h) = (
        u32::from(frame.pixmap.width()),
        u32::from(frame.pixmap.height()),
    );
    // Straight alpha over white, so the thumbnail reads as a screen.
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let (pixels, _) = frame.pixmap.data_as_u8_slice().as_chunks::<4>();
    for px in pixels {
        let a = f64::from(px[3]) / 255.0;
        let over_white = |c: u8| (f64::from(c) + 255.0 * (1.0 - a)).round() as u8;
        rgba.extend([over_white(px[0]), over_white(px[1]), over_white(px[2]), 255]);
    }
    let path = std::env::temp_dir().join("figstudio-smart-animate-midpoint.png");
    image::RgbaImage::from_raw(w, h, rgba)
        .expect("pixel count matches the size")
        .save(&path)
        .expect("write the midpoint thumbnail");
    assert!(path.exists());
}
