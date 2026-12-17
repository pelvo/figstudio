//! Gradient handles: what the canvas and panel show, and the patch a move writes.

use figstudio_fig::edit::{GradientHandle, HandleMove};
use figstudio_fig::{Obj, Val, intern};

use super::{GradientPoint, Handles, handles};

/// A radial paint whose stored transform is `[a b c; d e f]`.
fn radial(stored: [f64; 6]) -> Val {
    let [a, b, c, d, e, f] = stored;
    let transform = [
        ("m00", a),
        ("m01", b),
        ("m02", c),
        ("m10", d),
        ("m11", e),
        ("m12", f),
    ];
    Val::Obj(Obj::from([
        ("type", Val::Enum(intern("GRADIENT_RADIAL"))),
        (
            "transform",
            Val::Obj(Obj::from(transform.map(|(k, v)| (k, Val::Float(v))))),
        ),
    ]))
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
}

/// `[2 0 -.5; 0 4 -1]` maps the unit square to gradient space, so the centre is (.5, .375) and
/// the rim points are one radius (a quarter of a unit in x, an eighth in y) out from it.
#[test]
fn a_radial_shows_its_centre_and_rim_points_from_the_stored_transform() {
    let paint = radial([2.0, 0.0, -0.5, 0.0, 4.0, -1.0]);
    let Some(Handles::Radial {
        centre,
        rim_x,
        rim_y,
    }) = handles(&paint)
    else {
        panic!("a radial paint has a centre and two rim handles");
    };
    assert!(near(centre, [0.5, 0.375]), "{centre:?}");
    assert!(near(rim_x, [0.75, 0.375]), "{rim_x:?}");
    assert!(near(rim_y, [0.5, 0.5]), "{rim_y:?}");
}

#[test]
fn moving_a_radial_handle_writes_that_handle_and_none_else() {
    let paint = radial([2.0, 0.0, -0.5, 0.0, 4.0, -1.0]);
    let handles = handles(&paint).unwrap();
    let patch = handles
        .move_patch(GradientPoint::Centre, [0.6, 0.4])
        .unwrap();
    assert_eq!(
        patch.handle,
        Some(HandleMove {
            handle: GradientHandle::Centre,
            to: [0.6, 0.4],
        })
    );
    assert_eq!(patch.handles, None);

    // Translating to an old rim is valid because the rims move with the centre.
    assert!(
        handles
            .move_patch(GradientPoint::Centre, [0.75, 0.375])
            .is_some()
    );
    // A rim dropped onto the centre leaves the x axis with no length: nothing to draw.
    assert!(
        handles
            .move_patch(GradientPoint::RimX, [0.5, 0.375])
            .is_none()
    );
}

#[test]
fn a_radial_switches_to_a_two_point_kind_along_its_x_axis() {
    let paint = radial([2.0, 0.0, -0.5, 0.0, 4.0, -1.0]);
    let (from, to) = handles(&paint).unwrap().endpoints();
    assert!(near(from, [0.25, 0.375]), "{from:?}");
    assert!(near(to, [0.75, 0.375]), "{to:?}");
}

#[test]
fn an_endpoint_onto_the_other_endpoint_is_not_a_move() {
    let endpoints = Handles::Endpoints {
        start: [0.0, 0.5],
        end: [1.0, 0.5],
    };
    assert!(
        endpoints
            .move_patch(GradientPoint::Start, [1.0, 0.5])
            .is_none()
    );
    assert_eq!(
        endpoints
            .move_patch(GradientPoint::Start, [0.2, 0.5])
            .and_then(|p| p.handles),
        Some([[0.2, 0.5], [1.0, 0.5]])
    );
}
