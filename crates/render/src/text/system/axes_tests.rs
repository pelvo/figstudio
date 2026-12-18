//! Variable-font axes and OpenType feature settings in the fallback text layout.

use epaint_default_fonts::HACK_REGULAR;
use figstudio_fig::{Obj, Val, tokens::Tokens};
use fontdb::{Database, ID};
use ttf_parser::Face;

use super::{SystemFonts, apply_axes, run_axes};
use crate::text_test_font as test_font;

/// A font set of exactly `fonts` (no installed fonts), and their face ids in that order.
fn font_set(fonts: &[&[u8]]) -> (SystemFonts, Vec<ID>) {
    let mut db = Database::new();
    let mut ids = Vec::new();
    for data in fonts {
        let before = db.len();
        db.load_font_data(data.to_vec());
        ids.extend(db.faces().skip(before).map(|f| f.id));
    }
    (SystemFonts::with_database(db), ids)
}

/// A `fontVariations` entry: `axisTag` is the packed `uint` of the four-letter tag.
fn axis(tag: &[u8; 4], value: f64) -> Val {
    Val::Obj(Obj::from([
        ("axisTag", Val::Int(i64::from(u32::from_be_bytes(*tag)))),
        ("value", Val::Float(value)),
    ]))
}

/// A `TEXT` node of a single space (the test fonts map U+0020), set in `family`.
fn text_node(family: &str, axes: Vec<Val>, features: Option<Val>) -> Val {
    let mut node = Obj::from([
        (
            "fontName",
            Val::Obj(Obj::from([
                ("family", Val::Str(family.into())),
                ("style", Val::Str("Regular".into())),
            ])),
        ),
        ("fontSize", Val::Float(20.0)),
        (
            "textData",
            Val::Obj(Obj::from([("characters", Val::Str(" ".into()))])),
        ),
    ]);
    node.insert("fontVariations", Val::Arr(axes));
    if let Some(features) = features {
        node.insert("toggledOnOTFeatures", features);
    }
    Val::Obj(node)
}

#[test]
fn an_axis_the_face_has_is_set_on_it() {
    let wght = test_font::wght_axis_font();
    let mut face = Face::parse(&wght, 0).unwrap();
    let missing = apply_axes(&mut face, &[(u32::from_be_bytes(*b"wght"), 700.0)]);
    assert_eq!(missing, 0);
    // (700 - 400) / (900 - 400) = 0.6 of the 2.14 fixed range: 0.6 * 16384 = 9830.4.
    let coordinate = face.variation_coordinates()[0].get();
    assert!((coordinate - 9830).abs() <= 1, "{coordinate}");
}

#[test]
fn an_axis_the_face_lacks_is_counted_not_panicked_on() {
    let wght = test_font::wght_axis_font();
    let mut variable = Face::parse(&wght, 0).unwrap();
    assert_eq!(
        apply_axes(&mut variable, &[(u32::from_be_bytes(*b"wdth"), 75.0)]),
        1
    );
    let mut fixed = Face::parse(HACK_REGULAR, 0).unwrap();
    assert_eq!(
        apply_axes(&mut fixed, &[(u32::from_be_bytes(*b"wght"), 700.0)]),
        1,
        "a font without fvar has no axes"
    );
}

#[test]
fn layout_counts_a_missing_axis_and_features_it_cannot_draw() {
    let wght = test_font::wght_axis_font();
    let (mut fonts, _) = font_set(&[&wght]);
    let tokens = Tokens::default();

    let paths = fonts
        .layout_placed(
            &text_node("Wght Axis", vec![axis(b"wght", 700.0)], None),
            &tokens,
            None,
        )
        .unwrap();
    assert!(!paths.axes_unsupported, "wght is on the face");
    assert!(!paths.features_unapplied);

    let paths = fonts
        .layout_placed(
            &text_node("Wght Axis", vec![axis(b"wdth", 75.0)], None),
            &tokens,
            None,
        )
        .unwrap();
    assert!(paths.axes_unsupported, "wdth is not on the face");

    let paths = fonts
        .layout_placed(
            &text_node(
                "Wght Axis",
                Vec::new(),
                Some(Val::Arr(vec![Val::Enum("LIGA")])),
            ),
            &tokens,
            None,
        )
        .unwrap();
    assert!(paths.features_unapplied);
    assert!(!paths.axes_unsupported);

    let (mut hack, _) = font_set(&[HACK_REGULAR]);
    let paths = hack
        .layout_placed(
            &text_node("Hack", vec![axis(b"wght", 700.0)], None),
            &tokens,
            None,
        )
        .unwrap();
    assert!(
        paths.axes_unsupported,
        "a face without fvar lacks every axis"
    );
}

#[test]
fn a_run_axis_replaces_the_node_value_for_the_same_tag() {
    let (wght, wdth) = (u32::from_be_bytes(*b"wght"), u32::from_be_bytes(*b"wdth"));
    let node = [(wght, 400.0_f32), (wdth, 75.0_f32)];
    let run = Val::Obj(Obj::from([(
        "fontVariations",
        Val::Arr(vec![axis(b"wght", 700.0)]),
    )]));
    assert_eq!(
        run_axes(&node, Some(&run)).as_ref(),
        &[(wdth, 75.0_f32), (wght, 700.0_f32)]
    );
    assert_eq!(run_axes(&node, None).as_ref(), &node);
}
